//! The per-tick driver of the chunk pipeline (an `impl Level` block; see the `chunk` module
//! docs for the rules). Runs on the game thread; heavy work goes to the worker pool.

use mc_light::LightChunkGetter;
use mc_nbt::Compound;
use mc_world::{ChunkPos, ChunkStatus};

use super::jobs::{self, JobResult, Loaded};
use super::{Busy, Entry, Key, PieceKey, PosSet, Status, Ticket, cheb, level};
use crate::game::level::{ChunkLight, Level};
use crate::light::LightView;

/// Ticks an unneeded pipeline chunk stays in memory (player oscillating at the view border).
const ENTRY_GRACE: u64 = 100;
/// Unneeded pipeline entries dropped per tick at most (oldest first).
const EVICT_PER_TICK: usize = 48;
/// Proto chunks (≈ 200 KB each in the overworld) kept in memory before new terrain waits.
const PROTO_BUDGET: usize = 1024;
/// Terrain requests always allowed per tick for the earliest decorations (progress guarantee).
const PROTO_FORCED: usize = 16;
/// Structure-start positions per window job.
const STARTS_BATCH: usize = 64;
/// Chunks lit per `light_chunks` call, and the game-thread time spent on lighting per tick
/// (mc-light: ≈ 0.25 ms per new overworld chunk).
const LIGHT_BATCH: usize = 16;
const LIGHT_BUDGET: std::time::Duration = std::time::Duration::from_millis(8);
/// Light budget per tick while no player is online (pre-generation): the tick has slack.
const LIGHT_BUDGET_NO_PLAYERS: std::time::Duration = std::time::Duration::from_millis(30);
/// Game-thread time spent on `initialize_light` per tick (a burst of finished conversions
/// otherwise lit hundreds at once: 130 ms ticks at view distance 64).
const INIT_LIGHT_BUDGET: std::time::Duration = std::time::Duration::from_millis(6);

fn ring(c: ChunkPos, r: i32) -> impl Iterator<Item = ChunkPos> {
    (c.z - r..=c.z + r).flat_map(move |z| (c.x - r..=c.x + r).map(move |x| ChunkPos::new(x, z)))
}

impl Level {
    /// Advance the pipeline one tick. `tickets` are this level's tickets from players and
    /// pre-generation (forced areas are added here). Returns chunks that became full, with
    /// their entity records, for `Game::on_chunk_loaded`.
    pub fn pipeline_tick(&mut self, tick: u64, game_time: i64, mut tickets: Vec<Ticket>) -> Vec<(ChunkPos, Vec<Compound>)> {
        tickets.extend(self.forced.iter().copied());
        let changed = self.pipeline.tickets.set(tickets);
        let mut out = Vec::new();
        let t = std::time::Instant::now();
        let mut marks = [std::time::Duration::ZERO; 9];
        self.collect_jobs(tick, &mut out);
        marks[0] = t.elapsed();
        if changed {
            self.refresh_needs(tick);
        }
        marks[1] = t.elapsed();
        self.schedule_loads();
        marks[2] = t.elapsed();
        // conversions first: they are what makes chunks sendable; scheduled after generation
        // they starved behind terrain/decoration jobs until a joining player's whole view was
        // decorated (first chunk after 11 s at view distance 32). Order-independent per chunk.
        self.schedule_conversions();
        marks[3] = t.elapsed();
        self.schedule_generation();
        marks[4] = t.elapsed();
        self.light_step();
        // scans every pipeline entry: once a second is enough (chunks wait there for minutes)
        if tick.is_multiple_of(20) {
            self.compact_waiting_protos();
        }
        marks[5] = t.elapsed();
        self.promote(tick, &mut out);
        marks[6] = t.elapsed();
        self.evict_entries(tick, game_time);
        marks[7] = t.elapsed();
        if tick.is_multiple_of(200) {
            self.prune_starts();
        }
        marks[8] = t.elapsed();
        if marks[8] > std::time::Duration::from_millis(25) {
            let d: Vec<String> = (0..9)
                .map(|i| {
                    format!("{:.1}", (marks[i] - if i == 0 { std::time::Duration::ZERO } else { marks[i - 1] }).as_secs_f64() * 1000.0)
                })
                .collect();
            tracing::debug!(
                "pipeline tick {tick} {}: {:.1} ms [results, needs, loads, conversions, generation, light, promote, evict, prune] = {:?}; {} entries",
                self.name,
                marks[8].as_secs_f64() * 1000.0,
                d,
                self.pipeline.entries.len()
            );
        }
        out
    }

    /// The part of [`Level::pipeline_tick`] that may run between ticks: collect finished jobs,
    /// schedule loads, generation and conversions. Returns chunks read from disk as full.
    pub fn pipeline_pump(&mut self, tick: u64) -> Vec<(ChunkPos, Vec<Compound>)> {
        let mut out = Vec::new();
        if self.pipeline.io_jobs == 0 && self.pipeline.cpu_jobs == 0 {
            return out;
        }
        let before = (self.pipeline.io_jobs, self.pipeline.cpu_jobs);
        self.collect_jobs(tick, &mut out);
        if (self.pipeline.io_jobs, self.pipeline.cpu_jobs) != before {
            self.schedule_loads();
            self.schedule_conversions();
            self.schedule_generation();
        }
        out
    }

    /// The level vanilla's distance manager gives `pos` (None = no ticket reaches it).
    pub fn chunk_level(&self, pos: ChunkPos) -> Option<u8> {
        self.pipeline.tickets.level(pos)
    }

    // ---- results ---------------------------------------------------------------------------

    fn collect_jobs(&mut self, tick: u64, out: &mut Vec<(ChunkPos, Vec<Compound>)>) {
        while let Ok(r) = self.pipeline.results_rx.try_recv() {
            match r {
                JobResult::Loaded(pos, l) => {
                    self.pipeline.io_jobs -= 1;
                    self.on_loaded(pos, l, tick, out);
                }
                JobResult::StartsChecked(v) => {
                    self.pipeline.io_jobs -= 1;
                    for p in v {
                        self.pipeline.starts_pending.remove(&p);
                        self.pipeline.starts_checked.insert(p);
                    }
                }
                JobResult::Terrain(pos, g, pieces) => {
                    self.pipeline.cpu_jobs -= 1;
                    self.pipeline.stats.terrain += 1;
                    self.metrics.chunks_generated.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(e) = self.pipeline.entries.get_mut(&pos) {
                        e.status = Status::Terrain;
                        e.proto = Some(g);
                        e.busy = Busy::No;
                        e.dirty = true;
                        if pieces.is_some() {
                            e.pieces = pieces;
                        }
                    }
                }
                JobResult::Direct(pos, d) => {
                    self.pipeline.cpu_jobs -= 1;
                    self.pipeline.stats.terrain += 1;
                    self.metrics.chunks_generated.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(e) = self.pipeline.entries.get_mut(&pos) {
                        e.status = Status::Features;
                        e.lit = Some(d);
                        e.busy = Busy::No;
                        e.dirty = true;
                    }
                }
                JobResult::Decorated { center, chunks, unimplemented } => {
                    self.pipeline.cpu_jobs -= 1;
                    self.pipeline.stats.decorated += 1;
                    self.pipeline.stats.unimplemented_feature_attempts += unimplemented;
                    for (p, g) in chunks {
                        if let Some(e) = self.pipeline.entries.get_mut(&p) {
                            if p == center {
                                e.status = Status::Features;
                            }
                            e.proto = Some(g);
                            e.busy = Busy::No;
                            e.dirty = true;
                        }
                    }
                }
                JobResult::Converted { pos, data, entities } => {
                    self.pipeline.cpu_jobs -= 1;
                    let Some(e) = self.pipeline.entries.get_mut(&pos) else { continue };
                    e.busy = Busy::No;
                    match entities {
                        Ok((records, upgraded)) => {
                            // proto `entities` stay in the record until `full` (saved with it at
                            // initialize_light/light); the entity chunk's records are kept apart
                            e.entities = records;
                            e.entities_upgraded = upgraded;
                            e.lit = Some(data);
                            self.pipeline.to_init_light.insert(pos);
                        }
                        Err(err) => {
                            tracing::error!(
                                "chunk {pos} in {}: its entity chunk is unreadable ({err}); the chunk is not promoted and nothing is written",
                                self.name
                            );
                            e.status = Status::Failed;
                            self.pipeline.failed.insert(pos);
                        }
                    }
                }
            }
        }
    }

    fn on_loaded(&mut self, pos: ChunkPos, l: Loaded, tick: u64, out: &mut Vec<(ChunkPos, Vec<Compound>)>) {
        self.pipeline.starts_checked.insert(pos);
        self.pipeline.starts_pending.remove(&pos);
        self.pipeline.stats.loaded_records += 1;
        let upgraded = match &l {
            Loaded::Missing { upgraded }
            | Loaded::Proto { upgraded, .. }
            | Loaded::Lit { upgraded, .. }
            | Loaded::Full { upgraded, .. } => *upgraded,
            Loaded::Failed(_) => false,
        };
        if upgraded {
            self.pipeline.stats.upgraded += 1;
            self.replace.lock().insert(pos);
        }
        if !self.pipeline.entries.contains_key(&pos) {
            return; // evicted while loading (not needed any more)
        }
        let l = match l {
            Loaded::Full { mut data, entities, entities_upgraded, .. } => {
                self.pipeline.entries.remove(&pos);
                if entities_upgraded {
                    self.replace_entities.lock().insert(pos);
                }
                for s in &mut data.chunk.sections {
                    s.recount();
                }
                let lighted = data.chunk.status >= ChunkStatus::Light && data.chunk.is_light_on;
                self.metrics.chunks_loaded_from_disk.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.insert_full(pos, *data, upgraded, ChunkLight::None, tick);
                self.pipeline.full_light_pending.push((pos, lighted));
                let needed = self.pipeline.tickets.level(pos).is_some_and(|l| l <= level::MAX);
                let cacheable = self.pipeline.tickets.level(pos).is_some_and(|l| l <= level::TICKING);
                if let Some(c) = self.chunks.get_mut(&pos) {
                    c.unneeded_since = if needed { None } else { Some(tick) };
                    c.cacheable = cacheable;
                }
                out.push((pos, entities));
                return;
            }
            other => other,
        };
        let name = self.name.clone();
        let noise = self.wg.noise.clone();
        let biomes = self.wg.clone();
        let e = self.pipeline.entries.get_mut(&pos).expect("checked");
        e.busy = Busy::No;
        e.upgraded = upgraded;
        e.dirty = upgraded;
        match l {
            Loaded::Missing { .. } => e.status = Status::Missing,
            Loaded::Proto { wg, .. } => {
                e.status = if wg.status >= ChunkStatus::Features { Status::Features } else { Status::Terrain };
                e.proto = Some(wg);
            }
            Loaded::Lit { data, lighted, .. } => {
                // vanilla chunks at initialize_light/light may still receive neighbour
                // decorations; mcrs keeps them writable and relights them from their blocks
                match (&noise, &biomes.biomes) {
                    (Some(noise), Some(map)) => match super::proto_io::data_to_gen(*data, noise, map) {
                        Ok(mut g) => {
                            g.status = ChunkStatus::Features;
                            e.status = Status::Features;
                            e.proto = Some(Box::new(g));
                        }
                        Err(err) => {
                            tracing::error!("chunk {pos} in {name}: {err}; it will not be generated or overwritten");
                            e.status = Status::Failed;
                            self.pipeline.failed.insert(pos);
                        }
                    },
                    _ => {
                        e.status = Status::Features;
                        e.lighted = lighted;
                        e.lit = Some(data);
                    }
                }
            }
            Loaded::Full { .. } => unreachable!("handled above"),
            Loaded::Failed(err) => {
                tracing::error!("chunk {pos} in {name} could not be loaded and will not be generated, sent or overwritten: {err}");
                e.status = Status::Failed;
                self.pipeline.failed.insert(pos);
            }
        }
    }

    // ---- needs -----------------------------------------------------------------------------

    /// Tickets changed: create entries for chunks that must reach `features` or later, assign
    /// decoration keys, mark unneeded chunks.
    fn refresh_needs(&mut self, tick: u64) {
        let new: Vec<ChunkPos> = self
            .pipeline
            .tickets
            .levels()
            .iter()
            .filter(|(p, l)| **l <= level::FEATURES && !self.chunks.contains_key(p) && !self.pipeline.entries.contains_key(p))
            .map(|(p, _)| *p)
            .collect();
        for p in new {
            self.pipeline.entries.insert(p, Entry::new());
        }
        let tickets = &self.pipeline.tickets;
        for (p, e) in self.pipeline.entries.iter_mut() {
            let l = tickets.level(*p);
            if l.is_some_and(|l| l <= level::TERRAIN) {
                e.unneeded_since = None;
            } else if e.unneeded_since.is_none() {
                e.unneeded_since = Some(tick);
            }
            if e.key.is_none() && e.status < Status::Features && l.is_some_and(|l| l <= level::FEATURES) {
                e.key = tickets.key_for(*p);
            }
        }
        for (p, c) in self.chunks.iter_mut() {
            match tickets.level(*p) {
                Some(l) if l <= level::MAX => {
                    c.unneeded_since = None;
                    if l <= level::TICKING {
                        c.cacheable = true;
                    }
                }
                _ => {
                    if c.unneeded_since.is_none() {
                        c.unneeded_since = Some(tick);
                    }
                }
            }
        }
    }

    // ---- scheduling ------------------------------------------------------------------------

    fn io_budget(&self) -> usize {
        64usize.saturating_sub(self.pipeline.io_jobs)
    }
    fn cpu_budget(&self) -> usize {
        (self.pool.current_num_threads() * 3 + 4).saturating_sub(self.pipeline.cpu_jobs)
    }

    fn schedule_loads(&mut self) {
        let mut budget = self.io_budget();
        if budget == 0 {
            return;
        }
        let tickets = &self.pipeline.tickets;
        let mut todo: Vec<(u8, u32, i32, i32)> = self
            .pipeline
            .entries
            .iter()
            .filter(|(_, e)| e.status == Status::Unknown && e.busy == Busy::No)
            .map(|(p, _)| (tickets.level(*p).unwrap_or(u8::MAX), tickets.player_distance(*p), p.z, p.x))
            .collect();
        todo.sort_unstable();
        for (_, _, z, x) in todo {
            if budget == 0 {
                break;
            }
            let pos = ChunkPos::new(x, z);
            if let Some(e) = self.pipeline.entries.get_mut(&pos) {
                e.busy = Busy::Load;
            }
            budget -= 1;
            self.pipeline.io_jobs += 1;
            let ctx = self.job_ctx();
            let tx = self.pipeline.results_tx.clone();
            self.pool.spawn(move || {
                let _ = tx.send(JobResult::Loaded(pos, jobs::load(&ctx, pos)));
            });
        }
    }

    /// Is the structure-start window of `x` (radius 9: the starts the references of its 3x3
    /// read) known? Requests the missing positions while `want` holds fewer than `cap`.
    fn starts_window_ready(&mut self, x: ChunkPos, want: &mut Vec<ChunkPos>, cap: usize) -> bool {
        if self.wg.structures.is_none() {
            return true;
        }
        if self.pipeline.entries.get(&x).is_some_and(|e| e.starts_ready) {
            return true;
        }
        let mut ready = true;
        for q in ring(x, 9) {
            if self.pipeline.starts_checked.contains(&q) {
                continue;
            }
            ready = false;
            // no further window job fits in this pass: the answer is known, stop scanning
            // (a full scan of every unready window cost ≈ 0.7 s per pass at view distance 64)
            if want.len() >= cap {
                break;
            }
            if self.pipeline.starts_pending.contains(&q) {
                continue;
            }
            // a pending load restores the starts itself
            if self.pipeline.entries.get(&q).is_some_and(|e| e.busy == Busy::Load || e.status == Status::Unknown) {
                continue;
            }
            self.pipeline.starts_pending.insert(q);
            want.push(q);
        }
        if ready && let Some(e) = self.pipeline.entries.get_mut(&x) {
            e.starts_ready = true;
        }
        ready
    }

    /// The structure pieces chunk `x`'s decoration places (empty without structures). Only
    /// valid once its starts window is known ([`Self::starts_window_ready`]); memoized.
    fn decoration_pieces(&mut self, x: ChunkPos) -> Box<[PieceKey]> {
        if self.wg.structures.is_none() {
            return Box::default();
        }
        if let Some(p) = self.pipeline.entries.get(&x).and_then(|e| e.pieces.clone()) {
            return p;
        }
        // chunks read from disk at terrain/features (generated ones bring them from the terrain job)
        let v = super::decoration_pieces(&self.wg, x);
        if let Some(e) = self.pipeline.entries.get_mut(&x) {
            e.pieces = Some(v.clone());
        }
        v
    }

    /// Decoration walk in key order: terrain for the 3x3 of planned chunks, then decorations
    /// whose neighbourhood is ready and that no earlier planned chunk blocks (within distance
    /// 2, or sharing a structure piece — see the module docs).
    fn schedule_generation(&mut self) {
        let mut planned: Vec<(Key, ChunkPos)> = self
            .pipeline
            .entries
            .iter()
            .filter(|(_, e)| e.status < Status::Features && e.key.is_some())
            .map(|(p, e)| (e.key.expect("key"), *p))
            .collect();
        if planned.is_empty() {
            return;
        }
        planned.sort_unstable();
        let direct = self.wg.noise.is_none();
        let mut cpu = self.cpu_budget();
        let mut protos = self
            .pipeline
            .entries
            .values()
            .filter(|e| e.proto.is_some() || matches!(e.busy, Busy::Terrain | Busy::Decorate | Busy::Held))
            .count();
        let mut forced = PROTO_FORCED;
        let mut blockers = PosSet::default();
        let mut want_starts: Vec<ChunkPos> = Vec::new();
        let mut terrain_requested = PosSet::default();
        let mut decorations: Vec<ChunkPos> = Vec::new();
        let mut terrain: Vec<ChunkPos> = Vec::new();
        let starts_cap = self.io_budget() * STARTS_BATCH;
        // structure pieces: claimed by earlier planned chunks / placed by running decorations;
        // `unknown_pieces` = earlier planned chunks whose pieces are not known yet
        let structures = !direct && self.wg.structures.is_some();
        let mut claimed: std::collections::HashSet<PieceKey> = Default::default();
        let mut unknown_pieces = PosSet::default();
        let running: std::collections::HashSet<PieceKey> = if structures {
            self.pipeline
                .entries
                .values()
                .filter(|e| e.busy == Busy::Decorate)
                .flat_map(|e| e.pieces.iter().flat_map(|p| p.iter().copied()))
                .collect()
        } else {
            Default::default()
        };
        let walk_started = std::time::Instant::now();
        for (_, x) in planned {
            let blocked = !direct && ring(x, 2).any(|y| y != x && blockers.contains(&y));
            blockers.insert(x);
            let Some(st) = self.pipeline.entries.get(&x).map(|e| e.status) else { continue };
            if st == Status::Unknown {
                if structures {
                    unknown_pieces.insert(x);
                }
                continue;
            }
            if direct {
                if st == Status::Missing && self.pipeline.entries.get(&x).is_some_and(|e| e.busy == Busy::No) && terrain_requested.insert(x)
                {
                    terrain.push(x);
                }
                continue;
            }
            if !self.starts_window_ready(x, &mut want_starts, starts_cap) {
                if structures {
                    unknown_pieces.insert(x);
                }
                continue;
            }
            let mut ready = true;
            let mut full_neighbour = false;
            let mut failed_neighbour = false;
            for n in ring(x, 1) {
                if self.chunks.contains_key(&n) {
                    full_neighbour = true;
                    continue;
                }
                let Some(e) = self.pipeline.entries.get(&n) else {
                    self.pipeline.entries.insert(n, Entry::new());
                    ready = false;
                    continue;
                };
                match e.status {
                    Status::Unknown => ready = false,
                    Status::Missing => {
                        ready = false;
                        if e.busy == Busy::No && terrain_requested.insert(n) {
                            terrain.push(n);
                        }
                    }
                    Status::Terrain | Status::Features => {
                        if e.busy != Busy::No {
                            ready = false;
                        }
                    }
                    Status::InitLight | Status::Light => full_neighbour = true,
                    Status::Failed => failed_neighbour = true,
                }
            }
            if failed_neighbour {
                // never decorable: stop blocking others (the chunk stays at terrain)
                tracing::warn!("chunk {x} in {} is next to an unreadable chunk and is not decorated", self.name);
                if let Some(e) = self.pipeline.entries.get_mut(&x) {
                    e.key = None;
                }
                blockers.remove(&x);
                continue;
            }
            let mut piece_blocked = false;
            if structures && st == Status::Missing {
                // no terrain yet (it cannot decorate before it has): its pieces are computed once
                // the terrain job memoized its references, not here on the tick thread
                unknown_pieces.insert(x);
            } else if structures {
                let pieces = self.decoration_pieces(x);
                piece_blocked = pieces.iter().any(|k| claimed.contains(k) || running.contains(k))
                    || (!unknown_pieces.is_empty()
                        && pieces.iter().enumerate().any(|(i, k)| {
                            // each start once; an unknown chunk can share it only within 8 of it
                            (i == 0 || (pieces[i - 1].1, pieces[i - 1].2) != (k.1, k.2))
                                && ring(ChunkPos::new(k.1, k.2), 8).any(|y| unknown_pieces.contains(&y))
                        }));
                claimed.extend(pieces.iter().copied());
            }
            if !ready || blocked || piece_blocked {
                continue;
            }
            if full_neighbour {
                // a stored world where a neighbour is already past `features` (vanilla cannot
                // produce this): writes into it are impossible, so the chunk is not decorated
                if !self.pipeline.warned_full_neighbour {
                    tracing::warn!(
                        "unimplemented: decorating chunk {x} in {} next to an already-full chunk; left undecorated (logged once)",
                        self.name
                    );
                    self.pipeline.warned_full_neighbour = true;
                }
                if let Some(e) = self.pipeline.entries.get_mut(&x) {
                    e.status = Status::Features;
                    if let Some(g) = e.proto.as_mut() {
                        g.status = ChunkStatus::Features;
                    }
                    e.dirty = true;
                }
                blockers.remove(&x);
                continue;
            }
            if ring(x, 2).any(|y| self.pipeline.entries.get(&y).is_some_and(|e| e.busy == Busy::Decorate)) {
                continue;
            }
            decorations.push(x);
        }
        if walk_started.elapsed() > std::time::Duration::from_millis(20) {
            tracing::debug!(
                "generation walk {}: {:.1} ms, {} decorations, {} terrain, {} start jobs",
                self.name,
                walk_started.elapsed().as_secs_f64() * 1000.0,
                decorations.len(),
                terrain.len(),
                want_starts.len()
            );
        }
        // decorations first (they release memory and unblock light), then terrain
        for x in decorations {
            if cpu == 0 {
                break;
            }
            let mut nine = Vec::with_capacity(9);
            for n in ring(x, 1) {
                let e = self.pipeline.entries.get_mut(&n).expect("checked above");
                e.busy = if n == x { Busy::Decorate } else { Busy::Held };
                let mut g = e.proto.take().expect("proto present");
                g.proto.expand();
                nine.push((n, g));
            }
            cpu -= 1;
            self.pipeline.cpu_jobs += 1;
            let wg = self.wg.clone();
            let tx = self.pipeline.results_tx.clone();
            self.pool.spawn(move || {
                let _ = tx.send(jobs::decorate(&wg, x, nine));
            });
        }
        for n in terrain {
            if cpu == 0 {
                break;
            }
            if protos >= PROTO_BUDGET {
                if forced == 0 {
                    break;
                }
                forced -= 1;
            }
            let Some(e) = self.pipeline.entries.get_mut(&n) else { continue };
            if e.status != Status::Missing || e.busy != Busy::No {
                continue;
            }
            e.busy = Busy::Terrain;
            cpu -= 1;
            protos += 1;
            self.pipeline.cpu_jobs += 1;
            let wg = self.wg.clone();
            let tx = self.pipeline.results_tx.clone();
            self.pool.spawn(move || {
                let _ = tx.send(jobs::terrain(&wg, n));
            });
        }
        let mut io = self.io_budget();
        for batch in want_starts.chunks(STARTS_BATCH) {
            if io == 0 {
                for p in batch {
                    self.pipeline.starts_pending.remove(p);
                }
                continue;
            }
            io -= 1;
            self.pipeline.io_jobs += 1;
            let batch = batch.to_vec();
            let ctx = self.job_ctx();
            let tx = self.pipeline.results_tx.clone();
            self.pool.spawn(move || {
                jobs::check_starts(&ctx, &batch);
                let _ = tx.send(JobResult::StartsChecked(batch));
            });
        }
    }

    /// `features` chunks whose 8 neighbours are decorated become `initialize_light` chunks.
    fn schedule_conversions(&mut self) {
        let mut cpu = self.cpu_budget();
        let tickets = &self.pipeline.tickets;
        let mut todo: Vec<(u32, i32, i32)> = self
            .pipeline
            .entries
            .iter()
            .filter(|(p, e)| {
                e.status == Status::Features
                    && e.busy == Busy::No
                    && (e.proto.is_some() || e.lit.is_some())
                    && !self.pipeline.to_init_light.contains(p)
                    && tickets.level(**p).is_some_and(|l| l <= level::INIT_LIGHT)
            })
            .map(|(p, _)| (tickets.player_distance(*p), p.z, p.x))
            .collect();
        todo.sort_unstable();
        for (_, z, x) in todo {
            let pos = ChunkPos::new(x, z);
            let ok = ring(pos, 1).all(|n| {
                n == pos
                    || self.chunks.contains_key(&n)
                    || self
                        .pipeline
                        .entries
                        .get(&n)
                        .is_some_and(|e| matches!(e.status, Status::Features | Status::InitLight | Status::Light))
            });
            if !ok {
                continue;
            }
            let e = self.pipeline.entries.get_mut(&pos).expect("candidate");
            if e.lit.is_some() {
                self.pipeline.to_init_light.insert(pos);
                continue;
            }
            if cpu == 0 {
                continue;
            }
            cpu -= 1;
            let mut g = e.proto.take().expect("proto");
            g.proto.expand();
            e.busy = Busy::Convert;
            self.pipeline.cpu_jobs += 1;
            let ctx = self.job_ctx();
            let tx = self.pipeline.results_tx.clone();
            self.pool.spawn(move || {
                let _ = tx.send(jobs::convert(&ctx, pos, g));
            });
        }
    }

    /// Pack the blocks of proto chunks waiting in the outer rings (decorated `features` chunks
    /// and the terrain-only neighbours around them; they wait as long as the player stays):
    /// ≈ 196 KB → ≈ 20 KB each, ≈ 100 MB at view distance 32. Unpacked when a decoration, conversion or save takes them. Bounded per tick.
    fn compact_waiting_protos(&mut self) {
        const PER_PASS: usize = 48;
        let tickets = &self.pipeline.tickets;
        let mut n = 0;
        for (p, e) in self.pipeline.entries.iter_mut() {
            if n == PER_PASS {
                break;
            }
            // decorated chunks of the `features` ring, and terrain chunks that are only a neighbour
            // there (no decoration planned for them)
            let waiting = match e.status {
                Status::Features => true,
                Status::Terrain => e.key.is_none(),
                _ => false,
            };
            if !waiting || e.busy != Busy::No || tickets.level(*p).is_some_and(|l| l <= level::INIT_LIGHT) {
                continue;
            }
            if let Some(g) = e.proto.as_mut()
                && !g.proto.is_compact()
            {
                g.proto.compact();
                n += 1;
            }
        }
    }

    // ---- light (game thread) ---------------------------------------------------------------

    fn light_step(&mut self) {
        // initialize_light: converted pipeline chunks + full chunks read from disk, in
        // sub-batches until the time budget is used (the rest waits for the next tick; the
        // neighbour rule keeps the values independent of the batching)
        let mut ents: Vec<ChunkPos> = std::mem::take(&mut self.pipeline.to_init_light)
            .into_iter()
            .filter(|p| self.pipeline.entries.get(p).is_some_and(|e| e.lit.is_some() && e.status == Status::Features))
            .collect();
        let tickets = &self.pipeline.tickets;
        ents.sort_unstable_by_key(|p| (tickets.player_distance(*p), p.z, p.x));
        let fulls: Vec<(ChunkPos, bool)> =
            std::mem::take(&mut self.pipeline.full_light_pending).into_iter().filter(|(p, _)| self.chunks.contains_key(p)).collect();
        let started = std::time::Instant::now();
        let step_started = started;
        let (mut ei, mut fi) = (0, 0);
        while (ei < ents.len() || fi < fulls.len()) && (ei + fi == 0 || started.elapsed() < INIT_LIGHT_BUDGET) {
            let f_end = (fi + LIGHT_BATCH).min(fulls.len());
            let e_end = (ei + LIGHT_BATCH - (f_end - fi)).min(ents.len());
            self.initialize_batch(&ents[ei..e_end], &fulls[fi..f_end]);
            (ei, fi) = (e_end, f_end);
        }
        let (init_n, init_t) = (ei + fi, started.elapsed());
        self.pipeline.to_init_light.extend(ents[ei..].iter().copied());
        self.pipeline.full_light_pending.splice(0..0, fulls[fi..].iter().copied());
        // light: chunks whose 8 neighbours are initialized
        let initialized = |l: &Level, n: ChunkPos| {
            l.chunks.get(&n).is_some_and(|c| c.light >= ChunkLight::Initialized)
                || l.pipeline.entries.get(&n).is_some_and(|e| matches!(e.status, Status::InitLight | Status::Light))
        };
        let tickets = &self.pipeline.tickets;
        // full chunks at `initialized` (loaded unlit from disk): scanned only while some may exist
        let fulls_initialized: Vec<ChunkPos> = if self.full_initialized_hint {
            let v: Vec<ChunkPos> = self.chunks.iter().filter(|(_, c)| c.light == ChunkLight::Initialized).map(|(p, _)| *p).collect();
            if v.is_empty() {
                self.full_initialized_hint = false;
            }
            v
        } else {
            Vec::new()
        };
        let mut batch: Vec<ChunkPos> = self
            .pipeline
            .entries
            .iter()
            .filter(|(p, e)| e.status == Status::InitLight && tickets.level(**p).is_some_and(|l| l <= level::FULL))
            .map(|(p, _)| *p)
            .chain(fulls_initialized)
            .filter(|p| ring(*p, 1).all(|n| initialized(self, n)))
            .collect();
        if batch.is_empty() {
            return;
        }
        batch.sort_unstable_by_key(|p| (tickets.player_distance(*p), p.z, p.x));
        // bounded work per tick: sub-batches sized from the measured cost per chunk so the step
        // ends within its budget (a 16-chunk batch is ≈ 100k queue entries ≈ 15 ms in the
        // overworld); the rest waits for the next tick. Light values do not depend on how chunks
        // are batched. At least one chunk per tick (progress).
        let players = self.pipeline.tickets.tickets().iter().any(|t| matches!(t.owner, super::tickets::Owner::Player(_)));
        let budget = if players { LIGHT_BUDGET } else { LIGHT_BUDGET_NO_PLAYERS };
        let started = std::time::Instant::now();
        let (mut lit_n, mut entries_n, mut worst) = (0usize, 0usize, std::time::Duration::ZERO);
        let mut next = 0;
        while next < batch.len() {
            let left = budget.saturating_sub(started.elapsed()).as_nanos() as u64;
            let per = self.pipeline.light_ns_per_chunk.max(1);
            if lit_n > 0 && left < per {
                break;
            }
            // smaller sub-batches while players are online: the cost per chunk varies 2-3x
            let cap = if players { LIGHT_BATCH / 4 } else { LIGHT_BATCH };
            let n = ((left / per) as usize).clamp(1, cap).min(batch.len() - next);
            let part = &batch[next..next + n];
            next += n;
            let list: Vec<(ChunkPos, bool)> = part.iter().map(|p| (*p, false)).collect();
            let b = std::time::Instant::now();
            {
                let view = LightView { full: &self.chunks, entries: &self.pipeline.entries };
                entries_n += self.light.light_chunks(&list, &view);
            }
            let took = b.elapsed();
            worst = worst.max(took);
            let measured = took.as_nanos() as u64 / n as u64;
            self.pipeline.light_ns_per_chunk = (self.pipeline.light_ns_per_chunk * 3 + measured) / 4;
            lit_n += part.len();
            self.pipeline.stats.lit += part.len() as u64;
            for p in part {
                if let Some(c) = self.chunks.get_mut(p) {
                    c.light = ChunkLight::Lit;
                    c.packet = None;
                } else if let Some(e) = self.pipeline.entries.get_mut(p) {
                    e.status = Status::Light;
                }
            }
        }
        if step_started.elapsed() > std::time::Duration::from_millis(15) {
            tracing::debug!(
                "light step {}: {:.1} ms: init {init_n} chunks {:.1} ms; lit {lit_n}/{} chunks {:.1} ms (worst batch {:.1} ms, {entries_n} queue entries)",
                self.name,
                step_started.elapsed().as_secs_f64() * 1000.0,
                init_t.as_secs_f64() * 1000.0,
                batch.len(),
                started.elapsed().as_secs_f64() * 1000.0,
                worst.as_secs_f64() * 1000.0
            );
        }
    }

    /// vanilla `ChunkStatusTasks.initializeLight` for a batch (saved light first).
    fn initialize_batch(&mut self, ents: &[ChunkPos], fulls: &[(ChunkPos, bool)]) {
        for (p, lighted) in fulls {
            if *lighted && let Some(c) = self.chunks.get(p) {
                self.light.load_chunk_light(*p, crate::light::stored_light(&c.data));
            }
        }
        for p in ents {
            if let Some(e) = self.pipeline.entries.get(p)
                && e.lighted
                && let Some(d) = &e.lit
            {
                self.light.load_chunk_light(*p, crate::light::stored_light(d));
            }
        }
        {
            let view = LightView { full: &self.chunks, entries: &self.pipeline.entries };
            let mut list: Vec<(&mc_world::Chunk, bool)> = Vec::with_capacity(ents.len() + fulls.len());
            for p in ents {
                let e = &self.pipeline.entries[p];
                list.push((&e.lit.as_deref().expect("lit").chunk, e.lighted));
            }
            for (p, lighted) in fulls {
                list.push((&self.chunks[p].data.chunk, *lighted));
            }
            self.light.initialize_light(&list, &view);
        }
        for p in ents {
            if let Some(e) = self.pipeline.entries.get_mut(p) {
                e.status = if e.lighted { Status::Light } else { Status::InitLight };
                if let Some(d) = e.lit.as_mut() {
                    crate::light::strip_section_light(&mut d.chunk);
                }
            }
        }
        for (p, lighted) in fulls {
            if let Some(c) = self.chunks.get_mut(p) {
                c.light = if *lighted { ChunkLight::Lit } else { ChunkLight::Initialized };
                if !*lighted {
                    self.full_initialized_hint = true;
                }
                crate::light::strip_section_light(&mut c.data.chunk);
            }
        }
    }

    // ---- full ------------------------------------------------------------------------------

    /// vanilla `ChunkStatusTasks.full`: `light` chunks with a full ticket become level chunks.
    /// (`spawn`, vanilla `spawnOriginalMobs`, is not implemented: no mobs exist yet.)
    fn promote(&mut self, tick: u64, out: &mut Vec<(ChunkPos, Vec<Compound>)>) {
        let tickets = &self.pipeline.tickets;
        let mut todo: Vec<(i32, i32)> = self
            .pipeline
            .entries
            .iter()
            .filter(|(p, e)| e.status == Status::Light && e.busy == Busy::No && tickets.level(**p).is_some_and(|l| l <= level::FULL))
            .map(|(p, _)| (p.z, p.x))
            .collect();
        todo.sort_unstable();
        for (z, x) in todo {
            let pos = ChunkPos::new(x, z);
            let Some(e) = self.pipeline.entries.remove(&pos) else { continue };
            let Some(mut data) = e.lit else { continue };
            data.chunk.status = ChunkStatus::Full;
            data.chunk.is_light_on = true;
            super::proto_io::keep_final_heightmaps(&mut data.chunk);
            // vanilla postLoadProtoChunk: the proto `entities` join the level (a full chunk has
            // no `entities` key), then the entity chunk's records
            let mut entities: Vec<Compound> =
                data.raw_extra.shift_remove("entities").and_then(|t| t.as_list().map(|l| l.as_compounds().to_vec())).unwrap_or_default();
            entities.extend(e.entities);
            if e.entities_upgraded {
                self.replace_entities.lock().insert(pos);
            }
            let cacheable = self.pipeline.tickets.level(pos).is_some_and(|l| l <= level::TICKING);
            self.insert_full(pos, *data, true, ChunkLight::Lit, tick);
            if let Some(c) = self.chunks.get_mut(&pos) {
                c.cacheable = cacheable;
            }
            self.pipeline.stats.promoted += 1;
            out.push((pos, entities));
        }
    }

    /// Full chunks that may become ticking-ready (vanilla `prepareTickingChunk`: level ≤ 32,
    /// the 3x3 neighbourhood full), in a stable order.
    pub fn ready_candidates(&self) -> Vec<ChunkPos> {
        let mut v: Vec<ChunkPos> = self
            .not_ready
            .iter()
            .copied()
            .filter(|p| {
                self.chunks.get(p).is_some_and(|c| c.light == ChunkLight::Lit)
                    && self.pipeline.tickets.level(*p).is_some_and(|l| l <= level::TICKING)
                    && ring(*p, 1).all(|n| self.chunks.get(&n).is_some_and(|c| c.light == ChunkLight::Lit))
            })
            .collect();
        let tickets = &self.pipeline.tickets;
        v.sort_unstable_by_key(|p| (tickets.player_distance(*p), p.z, p.x));
        v
    }

    // ---- eviction --------------------------------------------------------------------------

    fn evict_entries(&mut self, tick: u64, game_time: i64) {
        // every tick, at most EVICT_PER_TICK (oldest first): a burst of hundreds of snapshots and
        // light unloads (whose queued updates the next light step processes) cost 190 ms ticks
        let mut victims: Vec<(u64, ChunkPos)> = self
            .pipeline
            .entries
            .iter()
            .filter(|(_, e)| e.busy == Busy::No && e.status != Status::Failed)
            .filter_map(|(p, e)| {
                let t = e.unneeded_since?;
                (tick >= t + ENTRY_GRACE || matches!(e.status, Status::Missing | Status::Unknown)).then_some((t, *p))
            })
            .collect();
        if victims.is_empty() {
            return;
        }
        if victims.len() > EVICT_PER_TICK {
            victims.select_nth_unstable(EVICT_PER_TICK);
            victims.truncate(EVICT_PER_TICK);
        }
        // saved light is read before any of them is unloaded from the engine (as before)
        let mut saves = Vec::new();
        let mut unload = Vec::new();
        for (_, p) in victims {
            let Some(e) = self.pipeline.entries.remove(&p) else { continue };
            if e.status >= Status::InitLight && e.status != Status::Failed {
                unload.push(p);
            }
            if e.dirty
                && let Some(s) = self.entry_into_save(p, e, game_time)
            {
                saves.push((p, s));
                self.pipeline.stats.saved_proto += 1;
            }
        }
        for p in unload {
            self.light.unload_chunk(p);
        }
        self.write_async(saves);
    }

    /// Forget structure starts no ticket and no loaded chunk needs (bounded memory).
    fn prune_starts(&mut self) {
        let Some(m) = self.wg.structures.clone() else { return };
        let pending = self.pending_saves.lock();
        let stale: Vec<ChunkPos> = self
            .pipeline
            .starts_checked
            .iter()
            .copied()
            .filter(|p| {
                self.pipeline.tickets.level(*p).is_none()
                    && !self.chunks.contains_key(p)
                    && !self.pipeline.entries.contains_key(p)
                    && !self.pipeline.starts_pending.contains(p)
                    && !pending.contains_key(p)
            })
            .collect();
        drop(pending);
        for p in stale {
            m.forget(p);
            self.pipeline.starts_checked.remove(&p);
        }
    }

    /// Chunk for the light engine (tests).
    pub fn light_chunk(&self, pos: ChunkPos) -> bool {
        LightView { full: &self.chunks, entries: &self.pipeline.entries }.chunk_for_lighting(pos.x, pos.z).is_some()
    }

    /// Positions currently in the pipeline at `status` (tests).
    pub fn pipeline_positions(&self, status: Status) -> Vec<ChunkPos> {
        let mut v: Vec<ChunkPos> = self.pipeline.entries.iter().filter(|(_, e)| e.status == status).map(|(p, _)| *p).collect();
        v.sort_unstable_by_key(|p| (p.z, p.x));
        v
    }

    /// Chebyshev distance helper for callers.
    pub fn distance(a: ChunkPos, b: ChunkPos) -> i32 {
        cheb(a, b)
    }
}
