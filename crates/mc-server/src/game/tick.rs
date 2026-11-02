//! The world tick in vanilla order.
//!
//! OWNERSHIP: architect (core). Agents plug into the hooks (behaviours, entity logic, block
//! entity tickers), not into this file.
//!
//! `MinecraftServer.tickChildren`: levels in order (overworld, nether, end) → connections
//! (`ServerGamePacketListenerImpl.tick` → `ServerPlayer.doTick`) → player list → chunk sending.
//! `ServerLevel.tick`: world border → weather → time → scheduled block ticks → fluid ticks →
//! chunk source (random ticks, changed-chunk broadcast, entity tracking) → block events →
//! entities (players' `ServerPlayer.tick` first, then the entity tick list in insertion order;
//! vanilla interleaves players in that list by join order) → block entities.

use mc_data::{Block, BlockState};
use mc_protocol::packets::play;
use mc_protocol::types::{BlockPos, Vec3};
use mc_world::ChunkPos;

use super::Game;
use super::ctx::Ctx;
use crate::block::behaviour;

impl Game {
    /// A [`Ctx`] over level `li`.
    pub fn ctx(&mut self, li: usize) -> Ctx<'_> {
        Ctx {
            li,
            level: &mut self.levels[li],
            players: &mut self.players,
            world: &mut self.world,
            shared: &self.shared,
            ids: &mut self.ids,
            tick: self.tick,
            deferred: &mut self.deferred,
        }
    }

    /// vanilla tickChildren "levels": every level's `ServerLevel.tick`.
    pub(super) fn tick_levels(&mut self) {
        let sim = self.simulation_distance;
        let spectators_generate = self.world.rules.bool("minecraft:spectators_generate_chunks");
        for li in 0..self.levels.len() {
            // vanilla PLAYER_SIMULATION tickets (spectators only if the rule allows)
            let chunks: Vec<ChunkPos> = self
                .players
                .iter()
                .filter(|p| p.level == li && !p.removed && (spectators_generate || !p.is_spectator()))
                .map(|p| p.chunk_pos())
                .collect();
            let t0 = std::time::Instant::now();
            self.levels[li].update_ticking(&chunks, sim);
            let ticking = t0.elapsed();
            self.shared.perf.add(crate::perf_monitor::Phase::TickingUpdate, ticking); // feature D
            {
                let mut ctx = self.ctx(li);
                tick_level(&mut ctx);
            }
            let td = std::time::Instant::now();
            self.apply_deferred();
            self.shared.perf.add(crate::perf_monitor::Phase::Players, td.elapsed()); // feature D
            if t0.elapsed() > std::time::Duration::from_millis(30) {
                tracing::debug!(
                    "slow level tick {} {}: {:.1} ms (update_ticking {:.1} ms)",
                    self.tick,
                    self.levels[li].name,
                    t0.elapsed().as_secs_f64() * 1000.0,
                    ticking.as_secs_f64() * 1000.0
                );
            }
        }
    }
}

/// vanilla `ServerLevel.tick`.
pub fn tick_level(ctx: &mut Ctx) {
    // vanilla TickRateManager.runsNormally (/tick freeze): frozen levels skip weather, block /
    // fluid ticks, random ticks, block events and block entities (agent B hook)
    let runs = ctx.world.tick_rate.runs_normally();
    let t = std::time::Instant::now();
    let mut marks = [std::time::Duration::ZERO; 9];
    // feature D (perf report): phase timing summed over levels
    use crate::perf_monitor::Phase as P;
    let shared = ctx.shared;
    let mut lap = crate::perf_monitor::Lap::start();
    crate::ticks::set_handling_tick(true); // vanilla ServerLevel.handlingTick (agent B hook)
    // world border: static extent (lerping borders are not implemented)
    if runs {
        tick_weather(ctx);
    }
    lap.mark(&shared.perf, P::TimeWeather);
    // time: the overworld's tickTime runs in Game::tick_server (shared by all levels)
    let now = ctx.game_time();
    if runs {
        run_block_ticks(ctx, now);
        lap.mark(&shared.perf, P::BlockTicks);
        marks[0] = t.elapsed();
        run_fluid_ticks(ctx, now);
        lap.mark(&shared.perf, P::FluidTicks);
        marks[1] = t.elapsed();
        // chunk source: tickChunks (random ticks) → broadcastChangedChunks → chunkMap.tick
        tick_chunks(ctx);
        lap.mark(&shared.perf, P::ChunkTicks);
    }
    marks[2] = t.elapsed();
    ctx.broadcast_changed_chunks();
    marks[3] = t.elapsed();
    ctx.track_entities();
    marks[4] = t.elapsed();
    ctx.track_players();
    lap.mark(&shared.perf, P::Tracking);
    marks[5] = t.elapsed();
    if runs {
        run_block_events(ctx);
    }
    crate::ticks::set_handling_tick(false);
    lap.mark(&shared.perf, P::BlockEvents);
    marks[6] = t.elapsed();
    tick_entities(ctx);
    lap.mark(&shared.perf, P::Entities);
    marks[7] = t.elapsed();
    if runs {
        crate::block_entity::tick_block_entities(ctx);
    }
    lap.mark(&shared.perf, P::BlockEntities);
    marks[8] = t.elapsed();
    // changes made by entities/block entities go out with the next broadcast (vanilla: same)
    if marks[8] > std::time::Duration::from_millis(25) {
        let d: Vec<String> = (0..9)
            .map(|i| {
                format!(
                    "{:.1}",
                    (marks[i].saturating_sub(if i == 0 { std::time::Duration::ZERO } else { marks[i - 1] })).as_secs_f64() * 1000.0
                )
            })
            .collect();
        tracing::debug!(
            "level tick {}: {:.1} ms [block ticks, fluid ticks, chunks (spawn + random), broadcast, track entities, track players, block events, entities, block entities] = {:?}; {} entities",
            ctx.level.name,
            marks[8].as_secs_f64() * 1000.0,
            d,
            ctx.level.entities.len()
        );
    }
}

// ---- weather -------------------------------------------------------------------------------

/// vanilla `ServerLevel.advanceWeatherCycle` (the weather data is shared by all levels).
fn tick_weather(ctx: &mut Ctx) {
    let was_raining = ctx.level.is_raining();
    if ctx.level.can_have_weather() {
        if ctx.rule_bool("minecraft:advance_weather") {
            let w = &mut ctx.world.weather;
            let (mut clear, thunder_time, rain_time) = (w.clear_weather_time, w.thunder_time, w.rain_time);
            let (mut thundering, mut raining) = (w.thundering, w.raining);
            let (new_thunder, new_rain);
            let r = &mut ctx.level.random;
            // vanilla UniformInt.sample = nextInt(max - min + 1) + min
            let uniform = |r: &mut mc_worldgen::random::LegacyRandom, min: i32, max: i32| r.next_int_bound(max - min + 1) + min;
            if clear > 0 {
                clear -= 1;
                new_thunder = if thundering { 0 } else { 1 };
                new_rain = if raining { 0 } else { 1 };
                thundering = false;
                raining = false;
            } else {
                if thunder_time > 0 {
                    new_thunder = thunder_time - 1;
                    if new_thunder == 0 {
                        thundering = !thundering;
                    }
                } else {
                    new_thunder = if thundering { uniform(r, 3600, 15600) } else { uniform(r, 12000, 180000) };
                }
                if rain_time > 0 {
                    new_rain = rain_time - 1;
                    if new_rain == 0 {
                        raining = !raining;
                    }
                } else {
                    new_rain = if raining { uniform(r, 12000, 24000) } else { uniform(r, 12000, 180000) };
                }
            }
            let w = &mut ctx.world.weather;
            w.thunder_time = new_thunder;
            w.rain_time = new_rain;
            w.clear_weather_time = clear;
            w.thundering = thundering;
            w.raining = raining;
        }
        let (raining, thundering) = (ctx.world.weather.raining, ctx.world.weather.thundering);
        let l = &mut *ctx.level;
        l.o_thunder_level = l.thunder_level;
        l.thunder_level = (l.thunder_level + if thundering { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
        l.o_rain_level = l.rain_level;
        l.rain_level = (l.rain_level + if raining { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
    }
    let li = ctx.li;
    let (rain, thunder) = (ctx.level.rain_level, ctx.level.thunder_level);
    let in_level = |ctx: &Ctx, payload: Vec<u8>| {
        for pl in ctx.players.iter().filter(|pl| pl.level == li) {
            pl.out.send_payload(payload.clone());
        }
    };
    if ctx.level.o_rain_level != rain {
        in_level(ctx, mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::RAIN_LEVEL_CHANGE, param: rain }));
    }
    if ctx.level.o_thunder_level != thunder {
        in_level(ctx, mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::THUNDER_LEVEL_CHANGE, param: thunder }));
    }
    if was_raining != ctx.level.is_raining() {
        // vanilla broadcastAll: every player, any dimension
        let ev = if was_raining { play::game_event::STOP_RAINING } else { play::game_event::START_RAINING };
        let pkts = [
            mc_protocol::encode_packet(&play::GameEvent { event: ev, param: 0.0 }),
            mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::RAIN_LEVEL_CHANGE, param: rain }),
            mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::THUNDER_LEVEL_CHANGE, param: thunder }),
        ];
        for pl in ctx.players.iter() {
            for p in &pkts {
                pl.out.send_payload(p.clone());
            }
        }
    }
}

// ---- scheduled ticks ------------------------------------------------------------------------

/// vanilla `blockTicks.tick(gameTime, 65536, this::tickBlock)` (agent B: `ticks.rs`)
fn run_block_ticks(ctx: &mut Ctx, now: i64) {
    crate::ticks::run_block_ticks(ctx, now);
}

/// vanilla `fluidTicks.tick(gameTime, 65536, this::tickFluid)` (agent B: `ticks.rs` → `fluid`)
fn run_fluid_ticks(ctx: &mut Ctx, now: i64) {
    crate::ticks::run_fluid_ticks(ctx, now);
}

// ---- chunk ticking (random ticks) ------------------------------------------------------------

/// vanilla `ServerChunkCache.tickChunks` → `ServerLevel.tickChunk` for entity-ticking chunks.
/// Mob spawning (`tickSpawningChunk`) and lightning are agent A's hooks.
fn tick_chunks(ctx: &mut Ctx) {
    let speed = ctx.rule_int("minecraft:random_tick_speed");
    let t = std::time::Instant::now();
    let (mut random, mut n) = (std::time::Duration::ZERO, 0usize);
    let mut first: Option<std::time::Duration> = None;
    // agent A: natural spawning (spawn state, shuffled spawning chunks) before the random ticks
    crate::entity::spawn::tick_chunks(ctx, |ctx, cp| {
        first.get_or_insert_with(|| t.elapsed());
        let r = std::time::Instant::now();
        tick_chunk(ctx, cp, speed);
        random += r.elapsed();
        n += 1;
    });
    if t.elapsed() > std::time::Duration::from_millis(20) {
        tracing::debug!(
            "tick_chunks {}: {:.1} ms = spawning part {:.1} ms (until the first random tick) + random ticks {:.1} ms in {n} chunks",
            ctx.level.name,
            t.elapsed().as_secs_f64() * 1000.0,
            first.unwrap_or_default().as_secs_f64() * 1000.0,
            random.as_secs_f64() * 1000.0
        );
    }
}

/// vanilla `ServerLevel.tickChunk(chunk, tickSpeed)` (agent B: `ticks.rs` — precipitation,
/// random block and fluid ticks)
fn tick_chunk(ctx: &mut Ctx, cp: ChunkPos, speed: i32) {
    crate::ticks::tick_chunk(ctx, cp, speed);
}

/// vanilla `Level.getBlockRandomPos` (LCG on `randValue`).
pub fn block_random_pos(ctx: &mut Ctx, x: i32, y: i32, z: i32, y_mask: i32) -> BlockPos {
    let l = &mut *ctx.level;
    l.rand_value = l.rand_value.wrapping_mul(3).wrapping_add(1013904223);
    let val = l.rand_value >> 2;
    BlockPos::new(x + (val & 15), y + ((val >> 16) & y_mask), z + ((val >> 8) & 15))
}

// ---- block events -----------------------------------------------------------------------------

/// vanilla `ServerLevel.runBlockEvents`: events in block-ticking chunks run (queued again if
/// they add more); a successful `triggerEvent` is broadcast within 64 blocks.
fn run_block_events(ctx: &mut Ctx) {
    let mut kept = std::collections::VecDeque::new();
    while let Some(e) = ctx.level.block_events.pop_front() {
        let cp = ChunkPos::new(e.pos.x >> 4, e.pos.z >> 4);
        if !ctx.level.is_block_ticking(cp) {
            kept.push_back(e);
            continue;
        }
        let state = ctx.block_state(e.pos);
        if state.block() == e.block && behaviour(state.block()).trigger_event(state, ctx, e.pos, e.b0, e.b1) {
            let center = Vec3::new(e.pos.x as f64, e.pos.y as f64, e.pos.z as f64);
            let pkt = play::BlockEvent { pos: e.pos, b0: e.b0 as u8, b1: e.b1 as u8, block: e.block.0 as i32 };
            ctx.broadcast_near(None, center, 64.0, &pkt);
        }
    }
    ctx.level.block_events = kept;
}

// ---- entities -------------------------------------------------------------------------------------

/// The entity phase: players (`ServerPlayer.tick`), then stored entities in tick order.
fn tick_entities(ctx: &mut Ctx) {
    let players: Vec<usize> = ctx.level_players().collect();
    for i in players {
        server_player_tick(ctx, i);
    }
    // feature D: per-type / per-chunk entity cost on profiled ticks (perf_monitor)
    let mut prof = ctx.shared.perf.profiling_entities().then(crate::perf_monitor::EntityProfile::default);
    for h in ctx.level.entities.tick_snapshot() {
        let Some(e) = ctx.level.entities.get(h) else { continue };
        if e.base.removed.is_some() || !e.logic.ticks() {
            continue;
        }
        // agent A2: passengers tick with their vehicle (vanilla tickPassenger)
        if crate::entity::riding::ticks_as_passenger(ctx, &e.base) {
            continue;
        }
        // vanilla TickRateManager.isEntityFrozen (/tick freeze; player passengers are not
        // modelled yet) — agent B hook
        if ctx.world.tick_rate.is_entity_frozen() {
            continue;
        }
        let Some(mut e) = ctx.level.entities.take(h) else { continue };
        // agent A: vanilla entity.checkDespawn() runs for every entity of the tick list
        e.logic.check_despawn(&mut e.base, ctx);
        // vanilla: non-players tick only inside entity-ticking chunks
        if e.base.removed.is_some() || !ctx.level.is_entity_ticking(e.base.chunk_pos()) {
            let removed = e.base.removed.is_some();
            ctx.level.entities.put_back(h, e);
            if removed {
                ctx.remove_entity(h);
            }
            continue;
        }
        let t0 = prof.as_ref().map(|_| (std::time::Instant::now(), e.base.kind.0, e.base.chunk_pos()));
        e.tick(ctx);
        if let (Some(p), Some((t0, kind, cp))) = (prof.as_mut(), t0) {
            p.record(kind, cp, t0.elapsed());
        }
        let removed = e.base.removed.is_some();
        let vehicle = !e.base.passengers.is_empty();
        ctx.level.entities.put_back(h, e);
        // agent A2: vanilla tickNonPassenger → tickPassenger for each passenger
        if vehicle {
            crate::entity::riding::tick_passengers(ctx, h);
        }
        if removed {
            ctx.remove_entity(h);
        }
    }
    if let Some(p) = prof {
        ctx.shared.perf.submit_entity_profile(ctx.li, p);
    }
}

/// vanilla ServerGamePacketListenerImpl.restartClientLoadTimerAfterRespawn (60 ticks).
pub const CLIENT_LOAD_TIMEOUT_TICKS: u32 = 60;

/// vanilla `ServerPlayer.tick` (the level-phase part): menu sync and validity.
fn server_player_tick(ctx: &mut Ctx, i: usize) {
    // vanilla ServerGamePacketListenerImpl.tickClientLoadTimeout: 60 ticks after joining or
    // respawning the client counts as loaded even without `player_loaded` (QA-2)
    {
        let p = &mut ctx.players[i];
        if p.client_loaded {
            p.client_load_ticks = 0;
        } else {
            p.client_load_ticks += 1;
            if p.client_load_ticks >= CLIENT_LOAD_TIMEOUT_TICKS {
                p.client_loaded = true;
            }
        }
    }
    super::gamemode::tick(ctx, i);
    crate::combat::player::server_tick(ctx, i); // agent A: damage cooldown, creative ranges
    let mut m = ctx.players[i].take_menu();
    m.broadcast_changes(ctx, i);
    let valid = m.still_valid(ctx, i);
    ctx.players[i].put_menu(m);
    if !valid {
        crate::menu::chest::close_container(ctx, i);
    }
}

/// vanilla `ServerPlayer.doTick` → `Player.tick`/`aiStep` parts mcrs models: xp pickup delay,
/// swing state, item/xp touching, menu validity, experience sync.
pub fn player_do_tick(ctx: &mut Ctx, i: usize) {
    {
        let p = &mut ctx.players[i];
        if p.take_xp_delay > 0 {
            p.take_xp_delay -= 1;
        }
        p.swing.tick();
    }
    // agent A: LivingEntity/Player tick state (fire, air, effects, death, regeneration, ...)
    crate::combat::player::living_tick(ctx, i);
    if i >= ctx.players.len() {
        return;
    }
    // vanilla Player.aiStep: touch entities in bb.inflate(1, 0.5, 1) (not spectators / dead)
    if ctx.players[i].health > 0.0 && !ctx.players[i].is_spectator() {
        let area = ctx.players[i].bounding_box().inflate(1.0, 0.5, 1.0);
        let orb_kind = crate::entity::types::kind("minecraft:experience_orb");
        let mut touched = Vec::new();
        let mut orbs = Vec::new();
        ctx.level.entities.query(&area, |h, e| {
            if e.base.bb().intersects(&area) {
                if e.base.kind == orb_kind {
                    orbs.push(h);
                } else if e.base.removed.is_none() {
                    touched.push(h);
                }
            }
            true
        });
        for h in touched {
            touch(ctx, i, h);
        }
        if !orbs.is_empty() {
            // vanilla Util.getRandom(orbs, player random)
            let k = ctx.players[i].random.next_int_bound(orbs.len() as i32) as usize;
            touch(ctx, i, orbs[k]);
        }
        // vanilla ServerPlayer.take → containerMenu.broadcastChanges()
        let mut m = ctx.players[i].take_menu();
        m.broadcast_changes(ctx, i);
        ctx.players[i].put_menu(m);
    }
    // vanilla doTick: stillValid → closeContainer
    let valid = {
        let m = ctx.players[i].take_menu();
        let v = m.still_valid(ctx, i);
        ctx.players[i].put_menu(m);
        v
    };
    if !valid {
        crate::menu::chest::close_container(ctx, i);
    }
    detect_equipment_updates(ctx, i);
    // agent A: FoodData.tick + SetHealth sync (vanilla Player.tick / ServerPlayer.doTick)
    crate::combat::player::do_tick_end(ctx, i);
    // vanilla doTick: experience sync
    let p = &mut ctx.players[i];
    if p.total_experience != p.last_sent_exp {
        p.last_sent_exp = p.total_experience;
        p.send(&play::SetExperience { progress: p.experience_progress, level: p.experience_level, total: p.total_experience });
    }
    // agent C hook: location trigger (every 20 ticks) + PlayerAdvancements.flushDirty
    crate::advancement::progress::flush(ctx, i);
}

/// vanilla `LivingEntity.detectEquipmentUpdates`: changed equipment goes to the trackers
/// (EquipmentSlot order: mainhand, offhand, feet, legs, chest, head).
fn detect_equipment_updates(ctx: &mut Ctx, i: usize) {
    use super::player::OFFHAND_SLOT;
    let p = &ctx.players[i];
    let cur = [
        p.held_item().clone(),
        p.inventory[OFFHAND_SLOT].clone(),
        p.inventory[8].clone(),
        p.inventory[7].clone(),
        p.inventory[6].clone(),
        p.inventory[5].clone(),
    ];
    let mut changed = Vec::new();
    let p = &mut ctx.players[i];
    if p.last_equipment.len() != cur.len() {
        p.last_equipment = vec![crate::item::ItemStack::EMPTY; cur.len()];
    }
    for (slot, s) in cur.into_iter().enumerate() {
        if p.last_equipment[slot] != s {
            p.last_equipment[slot] = s.clone();
            changed.push((slot as u8, s));
        }
    }
    if changed.is_empty() {
        return;
    }
    let reg: &crate::data::GameData = &ctx.shared.data;
    let id = ctx.players[i].entity_id;
    let pkt = play::SetEquipment { id, slots: changed.into_iter().map(|(k, s)| (k, s.to_network(reg))).collect() };
    let payload = mc_protocol::encode_packet(&pkt);
    for (j, o) in ctx.players.iter().enumerate() {
        if j != i && o.tracking.contains(&id) {
            o.out.send_payload(payload.clone());
        }
    }
}

/// vanilla `Player.touch(entity)` → `entity.playerTouch(player)`.
fn touch(ctx: &mut Ctx, i: usize, h: crate::entity::Handle) {
    let Some(mut e) = ctx.level.entities.take(h) else { return };
    if e.base.removed.is_none() {
        e.logic.player_touch(&mut e.base, ctx, i);
    }
    let removed = e.base.removed.is_some();
    ctx.level.entities.put_back(h, e);
    if removed {
        ctx.remove_entity(h);
    }
}

/// A block as seen by scheduled-tick code (helper for tests).
pub fn scheduled_block_at(ctx: &Ctx, pos: BlockPos) -> (Block, BlockState) {
    let s = ctx.block_state(pos);
    (s.block(), s)
}

#[cfg(test)]
mod bench {
    //! MSPT with ~2,000 item entities: the real `Game` (vanilla data from the repository's
    //! `server.jar`), a 9×9 chunk flat area in entity-ticking range, 2,000 full stacks (no
    //! merging), `tick_level` timed in-process (no players → no network I/O). Ignored by default:
    //! `cargo test -p mc-server --lib -- --ignored mspt_2000_items --nocapture`.
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use mc_protocol::types::Vec3;
    use mc_world::ChunkPos;

    use crate::game::Game;
    use crate::item::ItemStack;

    #[test]
    #[ignore]
    fn mspt_2000_items() {
        let jar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
        if !jar.is_file() {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("server.properties"),
            "level-type=minecraft\\:flat\nlevel-seed=1\nview-distance=4\nsimulation-distance=4\n",
        )
        .unwrap();
        let props = crate::config::properties::ServerProperties::load(&dir.path().join("server.properties")).unwrap();
        let lists = crate::config::lists::UserLists::load(dir.path()).unwrap();
        let engine = crate::config::engine::EngineConfig::load(dir.path()).unwrap();
        let (data, source) = crate::data::GameData::load(&jar).unwrap();
        let keypair = mc_protocol::crypto::ServerKeyPair::generate().unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let metrics = Arc::new(crate::metrics::Metrics::new());
        let shared =
            Arc::new(crate::shared::Shared::new(dir.path().to_path_buf(), props, lists, data, keypair, None, None, tx, metrics, engine));
        let mut g = Game::new(shared, rx, 4, Arc::from(source)).unwrap();
        // load the area (a forced full ticket through the chunk pipeline)
        let area: Vec<ChunkPos> = (-4..=4).flat_map(|x| (-4..=4).map(move |z| ChunkPos::new(x, z))).collect();
        g.levels[0].force_area(1, -5, -5, 5, 5);
        let end = Instant::now() + Duration::from_secs(60);
        while area.iter().any(|c| !g.levels[0].chunks.get(c).is_some_and(|l| l.entities_loaded && l.ready)) {
            assert!(Instant::now() < end, "chunks did not load");
            g.tick += 1;
            g.chunk_tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        g.levels[0].update_ticking(&[ChunkPos::new(0, 0)], 4);
        let stone = mc_data::registries::ITEM.id_of("minecraft:stone").unwrap() as i32;
        {
            let mut ctx = g.ctx(0);
            for i in 0..2000 {
                let (x, z) = ((i % 45) as f64 * 3.1 - 68.0, (i / 45) as f64 * 3.1 - 68.0);
                let e = crate::entity::types::item::new_item_entity(&mut ctx, Vec3::new(x, -59.0, z), ItemStack::new(stone, 64));
                ctx.add_fresh_entity(e).expect("spawned");
            }
        }
        assert_eq!(g.levels[0].entities.len(), 2000);
        let mut times = Vec::new();
        for _ in 0..400 {
            g.world.game_time += 1;
            let t0 = Instant::now();
            {
                let mut ctx = g.ctx(0);
                super::tick_level(&mut ctx);
            }
            times.push(t0.elapsed());
        }
        assert_eq!(g.levels[0].entities.len(), 2000, "full stacks never merge or despawn this fast");
        let ms = |d: &Duration| d.as_secs_f64() * 1000.0;
        let settled: Vec<f64> = times[100..].iter().map(ms).collect();
        let mut sorted = settled.clone();
        sorted.sort_by(f64::total_cmp);
        let mean = settled.iter().sum::<f64>() / settled.len() as f64;
        let p50 = sorted[sorted.len() / 2];
        let p99 = sorted[sorted.len() * 99 / 100];
        let first: f64 = times[..20].iter().map(ms).sum::<f64>() / 20.0;
        println!(
            "MSPT (2000 item entities, 81 entity-ticking chunks, level tick only): first 20 ticks mean {first:.3} ms; settled mean {mean:.3} ms, p50 {p50:.3} ms, p99 {p99:.3} ms"
        );
        assert!(p50 < 50.0, "a level tick with 2000 items should fit in a 50 ms tick");
    }
}
