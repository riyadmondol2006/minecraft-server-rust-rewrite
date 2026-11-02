//! Scheduled block and fluid ticks (vanilla `LevelTicks`, `LevelChunkTicks`, `ScheduledTick`,
//! `SavedTick`, `TickPriority`).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids).
//!
//! Semantics reproduced: one container per loaded chunk; a tick is unique per (type, pos)
//! (`UNIQUE_TICK_HASH`); per-container order = (trigger tick, priority, sub-tick order); the
//! level drains containers whose next tick is due in INTRA_TICK_DRAIN_ORDER (priority, sub-tick)
//! across chunks, up to `max` ticks per game tick (vanilla 65536); due containers in
//! non-ticking chunks wait. Persistence uses the chunk NBT `block_ticks`/`fluid_ticks` lists
//! (`{i, x, y, z, t, p}` with `t` = delay relative to the saving game time); unpacking assigns
//! sub-tick orders `-n..0` in list order like `LevelChunkTicks.unpack`.

use std::collections::{BTreeSet, HashMap, HashSet};

use mc_nbt::{Compound, List, Tag};
use mc_protocol::types::BlockPos;
use mc_world::ChunkPos;

/// vanilla: TickPriority (value order; lower runs first)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum TickPriority {
    ExtremelyHigh = -3,
    VeryHigh = -2,
    High = -1,
    #[default]
    Normal = 0,
    Low = 1,
    VeryLow = 2,
    ExtremelyLow = 3,
}

impl TickPriority {
    /// vanilla: TickPriority.byValue (out-of-range values clamp to the extremes)
    pub fn by_value(v: i32) -> TickPriority {
        match v {
            i32::MIN..=-3 => TickPriority::ExtremelyHigh,
            -2 => TickPriority::VeryHigh,
            -1 => TickPriority::High,
            0 => TickPriority::Normal,
            1 => TickPriority::Low,
            2 => TickPriority::VeryLow,
            _ => TickPriority::ExtremelyLow,
        }
    }
    pub fn value(self) -> i32 {
        self as i32
    }
}

/// A tick type: block or fluid registry id (`T` in vanilla's `LevelTicks<T>`).
pub trait TickType: Copy + Eq + std::hash::Hash + std::fmt::Debug {
    /// Registry name for persistence (`i` field).
    fn name(self) -> Option<&'static str>;
    fn from_name(n: &str) -> Option<Self>;
}

impl TickType for mc_data::Block {
    fn name(self) -> Option<&'static str> {
        Some(mc_data::Block::name(self))
    }
    fn from_name(n: &str) -> Option<Self> {
        mc_data::Block::from_name(n)
    }
}

/// Fluid type id in the `minecraft:fluid` registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FluidType(pub u16);

impl FluidType {
    pub fn by_name(n: &str) -> Option<FluidType> {
        mc_data::registries::FLUID.id_of(n).map(|i| FluidType(i as u16))
    }
}

impl TickType for FluidType {
    fn name(self) -> Option<&'static str> {
        mc_data::registries::FLUID.name_of(self.0 as u32)
    }
    fn from_name(n: &str) -> Option<Self> {
        FluidType::by_name(n)
    }
}

/// vanilla: ScheduledTick
#[derive(Clone, Copy, Debug)]
pub struct ScheduledTick<T> {
    pub kind: T,
    pub pos: BlockPos,
    pub trigger_tick: i64,
    pub priority: TickPriority,
    pub sub_tick_order: i64,
}

/// DRAIN_ORDER key (trigger tick, priority, sub tick); the position only disambiguates ticks
/// unpacked in different sessions (vanilla breaks such ties arbitrarily in its heap).
type DrainKey = (i64, TickPriority, i64, i32, i32, i32);

fn key<T>(t: &ScheduledTick<T>) -> DrainKey {
    (t.trigger_tick, t.priority, t.sub_tick_order, t.pos.x, t.pos.y, t.pos.z)
}

/// vanilla: LevelChunkTicks — the ticks of one chunk.
#[derive(Debug)]
pub struct ChunkTicks<T: TickType> {
    queue: BTreeSet<DrainKey>,
    by_key: HashMap<DrainKey, T>,
    per_pos: HashSet<(T, BlockPos)>,
}

impl<T: TickType> Default for ChunkTicks<T> {
    fn default() -> Self {
        ChunkTicks { queue: BTreeSet::new(), by_key: HashMap::new(), per_pos: HashSet::new() }
    }
}

impl<T: TickType> ChunkTicks<T> {
    fn peek(&self) -> Option<ScheduledTick<T>> {
        let k = *self.queue.first()?;
        let kind = self.by_key[&k];
        Some(ScheduledTick { kind, pos: BlockPos::new(k.3, k.4, k.5), trigger_tick: k.0, priority: k.1, sub_tick_order: k.2 })
    }
    fn poll(&mut self) -> Option<ScheduledTick<T>> {
        let t = self.peek()?;
        let k = key(&t);
        self.queue.remove(&k);
        self.by_key.remove(&k);
        self.per_pos.remove(&(t.kind, t.pos));
        Some(t)
    }
    /// Returns true if added (vanilla: ignored when the same (type, pos) is already scheduled).
    fn schedule(&mut self, t: ScheduledTick<T>) -> bool {
        if !self.per_pos.insert((t.kind, t.pos)) {
            return false;
        }
        self.schedule_unchecked(t);
        true
    }
    /// vanilla scheduleUnchecked (used by `unpack`: saved duplicates are all queued)
    fn schedule_unchecked(&mut self, t: ScheduledTick<T>) {
        self.per_pos.insert((t.kind, t.pos));
        let k = key(&t);
        self.queue.insert(k);
        self.by_key.insert(k, t.kind);
    }
    pub fn count(&self) -> usize {
        self.queue.len()
    }
    /// vanilla: LevelChunkTicks.pack — saved ticks sorted by sub-tick order.
    fn pack(&self, current_tick: i64) -> Vec<(T, BlockPos, i32, TickPriority)> {
        let mut v: Vec<&DrainKey> = self.queue.iter().collect();
        v.sort_by_key(|k| k.2);
        v.into_iter()
            .map(|k| {
                // vanilla: (int)(triggerTick - currentTick)
                (self.by_key[k], BlockPos::new(k.3, k.4, k.5), (k.0 - current_tick) as i32, k.1)
            })
            .collect()
    }
}

/// vanilla: LevelTicks<T>
#[derive(Debug)]
pub struct LevelTicks<T: TickType> {
    containers: HashMap<ChunkPos, ChunkTicks<T>>,
    /// Earliest trigger tick of every non-empty container, sorted (vanilla
    /// `nextTickForContainer`): `collect` visits only due containers instead of peeking all of
    /// them (1.2–2.3 ms per tick with nothing due at view distance 32).
    heads: BTreeSet<(i64, i32, i32)>,
    head_of: HashMap<ChunkPos, i64>,
    /// Due containers whose chunk could not tick (outside the simulation distance): left out of
    /// `heads` until [`Self::unpark_all`] (the ticking chunks changed) or their head changes.
    parked: HashSet<ChunkPos>,
    /// Ticks loaded from chunks whose type is unknown to this server (kept verbatim).
    raw_unknown: HashMap<ChunkPos, Vec<Compound>>,
    /// vanilla `toRunThisTickSet` (UNIQUE_TICK_HASH: type + position) while ticks run
    to_run_this_tick: HashSet<(T, BlockPos)>,
}

impl<T: TickType> Default for LevelTicks<T> {
    fn default() -> Self {
        LevelTicks {
            containers: HashMap::new(),
            heads: BTreeSet::new(),
            head_of: HashMap::new(),
            parked: HashSet::new(),
            raw_unknown: HashMap::new(),
            to_run_this_tick: HashSet::new(),
        }
    }
}

impl<T: TickType> LevelTicks<T> {
    /// The set of chunks that can tick changed: re-check every parked container.
    pub fn unpark_all(&mut self) {
        for cp in std::mem::take(&mut self.parked) {
            if let Some(&h) = self.head_of.get(&cp) {
                self.heads.insert((h, cp.x, cp.z));
            }
        }
    }

    /// Re-index `cp` after its container changed.
    fn update_head(&mut self, cp: ChunkPos) {
        let new = self.containers.get(&cp).and_then(|c| c.queue.first().map(|k| k.0));
        let old = self.head_of.get(&cp).copied();
        if old == new {
            return;
        }
        if let Some(o) = old {
            self.heads.remove(&(o, cp.x, cp.z));
            self.head_of.remove(&cp);
        }
        self.parked.remove(&cp);
        if let Some(n) = new {
            self.heads.insert((n, cp.x, cp.z));
            self.head_of.insert(cp, n);
        }
    }

    /// vanilla: addContainer + LevelChunkTicks(pendingTicks).unpack(gameTime) — sub-tick orders
    /// of loaded ticks are `-n .. -1` in list order (before anything scheduled live).
    pub fn load_chunk(&mut self, pos: ChunkPos, saved: &List, game_time: i64) {
        let mut c = ChunkTicks::default();
        let mut unknown = Vec::new();
        let list = saved.as_compounds();
        let n = list.len() as i64;
        for (i, t) in list.iter().enumerate() {
            let kind = t.get("i").and_then(|v| v.as_str()).and_then(T::from_name);
            let (Some(x), Some(y), Some(z), Some(delay)) = (
                t.get("x").and_then(|v| v.as_i32()),
                t.get("y").and_then(|v| v.as_i32()),
                t.get("z").and_then(|v| v.as_i32()),
                t.get("t").and_then(|v| v.as_i32()),
            ) else {
                unknown.push(t.clone());
                continue;
            };
            let Some(kind) = kind else {
                unknown.push(t.clone());
                continue;
            };
            let p = t.get("p").and_then(|v| v.as_i32()).map(TickPriority::by_value).unwrap_or_default();
            c.schedule_unchecked(ScheduledTick {
                kind,
                pos: BlockPos::new(x, y, z),
                trigger_tick: game_time + delay as i64,
                priority: p,
                sub_tick_order: i as i64 - n,
            });
        }
        self.containers.insert(pos, c);
        self.update_head(pos);
        if !unknown.is_empty() {
            tracing::warn!("unimplemented: {} scheduled ticks of unknown type in chunk {pos} kept verbatim", unknown.len());
            self.raw_unknown.insert(pos, unknown);
        }
    }

    /// Serialized ticks of a chunk (vanilla `pack`), for saving.
    pub fn save_chunk(&self, pos: ChunkPos, game_time: i64) -> List {
        let mut out: Vec<Compound> = Vec::new();
        if let Some(c) = self.containers.get(&pos) {
            for (kind, p, delay, prio) in c.pack(game_time) {
                let Some(name) = kind.name() else { continue };
                let mut t = Compound::new();
                t.insert("i".into(), Tag::String(name.into()));
                t.insert("x".into(), Tag::Int(p.x));
                t.insert("y".into(), Tag::Int(p.y));
                t.insert("z".into(), Tag::Int(p.z));
                t.insert("t".into(), Tag::Int(delay));
                t.insert("p".into(), Tag::Int(prio.value()));
                out.push(t);
            }
        }
        if let Some(raw) = self.raw_unknown.get(&pos) {
            out.extend(raw.iter().cloned());
        }
        if out.is_empty() { List::Empty } else { List::Compound(out) }
    }

    pub fn unload_chunk(&mut self, pos: ChunkPos) {
        self.containers.remove(&pos);
        self.update_head(pos);
        self.parked.remove(&pos);
        self.raw_unknown.remove(&pos);
    }

    /// vanilla: LevelTicks.schedule — ignored (logged) for unloaded chunks.
    pub fn schedule(&mut self, t: ScheduledTick<T>) -> bool {
        let cp = ChunkPos::new(t.pos.x >> 4, t.pos.z >> 4);
        match self.containers.get_mut(&cp) {
            Some(c) => {
                let added = c.schedule(t);
                if added {
                    self.update_head(cp);
                }
                added
            }
            None => {
                tracing::debug!("Trying to schedule tick in not loaded position {:?}", t.pos);
                false
            }
        }
    }

    pub fn has_scheduled_tick(&self, pos: BlockPos, kind: T) -> bool {
        self.containers.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)).is_some_and(|c| c.per_pos.contains(&(kind, pos)))
    }

    pub fn count(&self) -> usize {
        self.containers.values().map(|c| c.count()).sum()
    }

    /// vanilla `LevelTicks.willTickThisTick(pos, type)`: the tick was collected for the current
    /// run and has not run yet.
    pub fn will_tick_this_tick(&self, pos: BlockPos, kind: T) -> bool {
        self.to_run_this_tick.contains(&(kind, pos))
    }

    /// vanilla: LevelTicks.tick collect phase (`sortContainersToTick` + `drainContainers` +
    /// `drainFromCurrentContainer`) — the ticks to run this game tick, in run order.
    /// `can_tick(chunk)` is vanilla's tickCheck (entity-ticking chunk).
    pub fn collect(&mut self, current_tick: i64, max: usize, can_tick: impl Fn(ChunkPos) -> bool) -> Vec<ScheduledTick<T>> {
        // containersToTick: due containers ordered by CONTAINER_DRAIN_ORDER (INTRA_TICK order of
        // their heads; vanilla's heap breaks equal heads arbitrarily, mcrs by chunk position)
        let mut queue: BTreeSet<(TickPriority, i64, ChunkPos)> = BTreeSet::new();
        let due: Vec<ChunkPos> = self.heads.range(..=(current_tick, i32::MAX, i32::MAX)).map(|&(_, x, z)| ChunkPos::new(x, z)).collect();
        let mut polled: Vec<ChunkPos> = Vec::with_capacity(due.len());
        for cp in due {
            if !can_tick(cp) {
                if let Some(&h) = self.head_of.get(&cp) {
                    self.heads.remove(&(h, cp.x, cp.z));
                }
                self.parked.insert(cp);
                continue;
            }
            if let Some(t) = self.containers.get(&cp).and_then(|c| c.peek()) {
                queue.insert((t.priority, t.sub_tick_order, cp));
                polled.push(cp);
            }
        }
        let intra = |t: &ScheduledTick<T>| (t.priority, t.sub_tick_order);
        let mut out = Vec::new();
        while out.len() < max {
            let Some((_, _, cp)) = queue.pop_first() else { break };
            let c = self.containers.get_mut(&cp).expect("container");
            let Some(t) = c.poll() else { continue };
            out.push(t);
            // drainFromCurrentContainer: keep draining while not worse than the next best head
            let next_best = queue.first().map(|(p, s, _)| (*p, *s));
            while out.len() < max {
                let Some(n) = c.peek() else { break };
                if n.trigger_tick > current_tick || next_best.is_some_and(|b| intra(&n) > b) {
                    break;
                }
                c.poll();
                out.push(n);
            }
            if let Some(n) = c.peek()
                && n.trigger_tick <= current_tick
                && out.len() < max
            {
                queue.insert((n.priority, n.sub_tick_order, cp));
            }
        }
        for cp in polled {
            self.update_head(cp);
        }
        out
    }
}

/// vanilla `LevelTicks.tick(gameTime, 65536, ServerLevel::tickBlock)`: collect (drain order),
/// then run in order; `willTickThisTick` sees the not-yet-run rest of the batch.
pub fn run_block_ticks(ctx: &mut crate::game::ctx::Ctx, now: i64) {
    let ticks = {
        let l = &mut *ctx.level;
        let ticking = l.entity_ticking_set().clone();
        l.block_ticks.collect(now, MAX_TICKS, |cp| ticking.contains(&cp))
    };
    if ticks.is_empty() {
        return;
    }
    ctx.level.block_ticks.to_run_this_tick = ticks.iter().map(|t| (t.kind, t.pos)).collect();
    for t in ticks {
        ctx.level.block_ticks.to_run_this_tick.remove(&(t.kind, t.pos));
        // vanilla ServerLevel.tickBlock: only if the block is still the scheduled one
        let state = ctx.block_state(t.pos);
        if state.block() == t.kind {
            crate::block::behaviour(state.block()).tick(state, ctx, t.pos);
        }
    }
    ctx.level.block_ticks.to_run_this_tick.clear();
}

/// vanilla `LevelTicks.tick(gameTime, 65536, ServerLevel::tickFluid)`.
pub fn run_fluid_ticks(ctx: &mut crate::game::ctx::Ctx, now: i64) {
    let ticks = {
        let l = &mut *ctx.level;
        let ticking = l.entity_ticking_set().clone();
        l.fluid_ticks.collect(now, MAX_TICKS, |cp| ticking.contains(&cp))
    };
    if ticks.is_empty() {
        return;
    }
    ctx.level.fluid_ticks.to_run_this_tick = ticks.iter().map(|t| (t.kind, t.pos)).collect();
    for t in ticks {
        ctx.level.fluid_ticks.to_run_this_tick.remove(&(t.kind, t.pos));
        crate::fluid::tick_fluid(ctx, t.pos, t.kind);
    }
    ctx.level.fluid_ticks.to_run_this_tick.clear();
}

/// vanilla LevelTicks max ticks per run
pub const MAX_TICKS: usize = 65536;

/// vanilla `ServerLevel.handlingTick`: true from the start of `ServerLevel.tick` until block
/// events ran (pistons decide instant retraction with it).
pub fn set_handling_tick(v: bool) {
    crate::redstone::piston::set_handling_tick(v);
}

/// vanilla `ServerLevel.tickChunk(chunk, tickSpeed)`: precipitation (`tickPrecipitation` at a
/// random column, 1/48 per speed step) and random block / fluid ticks in randomly ticking
/// sections (`getBlockRandomPos` LCG).
pub fn tick_chunk(ctx: &mut crate::game::ctx::Ctx, cp: ChunkPos, speed: i32) {
    let (min_x, min_z) = (cp.x * 16, cp.z * 16);
    for _ in 0..speed.max(0) {
        if ctx.level.random.next_int_bound(48) == 0 {
            let pos = crate::game::tick::block_random_pos(ctx, min_x, 0, min_z, 15);
            crate::block::weather::tick_precipitation(ctx, pos);
        }
    }
    if speed <= 0 {
        return;
    }
    let sections = ctx.level.randomly_ticking_sections(cp);
    let min_section = ctx.level.dim.min_y >> 4;
    for (si, ticking) in sections.into_iter().enumerate() {
        if !ticking {
            continue;
        }
        let min_y = (min_section + si as i32) * 16;
        for _ in 0..speed {
            let pos = crate::game::tick::block_random_pos(ctx, min_x, min_y, min_z, 15);
            let state = ctx.block_state(pos);
            let b = crate::block::behaviour(state.block());
            if b.is_randomly_ticking(state) {
                // every WeatheringCopper class's randomTick is ChangeOverTimeBlock.changeOverTime
                if crate::block::behaviours::copper::is_weathering(state.block()) {
                    crate::block::behaviours::copper::random_tick(ctx, state, pos);
                } else {
                    b.random_tick(state, ctx, pos);
                }
            }
            crate::block::fluid_random_tick(ctx, pos, state);
        }
    }
}

/// vanilla `TickRateManager` + `ServerTickRateManager` (`/tick`): tick rate, freezing,
/// stepping and sprinting. Clients are told through `ticking_state` / `ticking_step`.
#[derive(Clone, Debug)]
pub struct TickRateManager {
    pub tickrate: f32,
    pub nanoseconds_per_tick: i64,
    pub frozen_ticks_to_run: i32,
    pub run_game_elements: bool,
    pub is_frozen: bool,
    pub remaining_sprint_ticks: i64,
    pub sprint_tick_start_time: Option<std::time::Instant>,
    pub sprint_time_spend: i64,
    pub scheduled_current_sprint_ticks: i64,
    pub previous_is_frozen: bool,
}

impl Default for TickRateManager {
    fn default() -> Self {
        TickRateManager {
            tickrate: 20.0,
            nanoseconds_per_tick: 1_000_000_000 / 20,
            frozen_ticks_to_run: 0,
            run_game_elements: true,
            is_frozen: false,
            remaining_sprint_ticks: 0,
            sprint_tick_start_time: None,
            sprint_time_spend: 0,
            scheduled_current_sprint_ticks: 0,
            previous_is_frozen: false,
        }
    }
}

impl TickRateManager {
    /// vanilla `setTickRate` (min 1)
    pub fn set_tick_rate(&mut self, rate: f32) {
        self.tickrate = rate.max(1.0);
        self.nanoseconds_per_tick = (1_000_000_000f64 / self.tickrate as f64) as i64;
    }
    pub fn milliseconds_per_tick(&self) -> f32 {
        self.nanoseconds_per_tick as f32 / 1_000_000.0
    }
    /// vanilla `runsNormally`
    #[inline]
    pub fn runs_normally(&self) -> bool {
        self.run_game_elements
    }
    pub fn is_stepping_forward(&self) -> bool {
        self.frozen_ticks_to_run > 0
    }
    pub fn is_sprinting(&self) -> bool {
        self.scheduled_current_sprint_ticks > 0
    }
    /// vanilla `TickRateManager.tick` (start of every server tick)
    pub fn tick(&mut self) {
        self.run_game_elements = !self.is_frozen || self.frozen_ticks_to_run > 0;
        if self.frozen_ticks_to_run > 0 {
            self.frozen_ticks_to_run -= 1;
        }
    }
    /// vanilla `isEntityFrozen` for non-player entities without player passengers.
    pub fn is_entity_frozen(&self) -> bool {
        !self.runs_normally()
    }
    /// vanilla `stepGameIfPaused`
    pub fn step_game_if_paused(&mut self, ticks: i32) -> bool {
        if !self.is_frozen {
            return false;
        }
        self.frozen_ticks_to_run = ticks;
        true
    }
    /// vanilla `stopStepping`
    pub fn stop_stepping(&mut self) -> bool {
        if self.frozen_ticks_to_run > 0 {
            self.frozen_ticks_to_run = 0;
            return true;
        }
        false
    }
    /// vanilla `requestGameToSprint` (returns whether a sprint was interrupted)
    pub fn request_game_to_sprint(&mut self, time: i32) -> bool {
        let interrupted = self.remaining_sprint_ticks > 0;
        self.sprint_time_spend = 0;
        self.scheduled_current_sprint_ticks = time as i64;
        self.remaining_sprint_ticks = time as i64;
        self.previous_is_frozen = self.is_frozen;
        self.is_frozen = false;
        interrupted
    }
    /// vanilla `finishTickSprint`: (ticks per second, ms per tick) for the report, then restores
    /// the frozen state.
    pub fn finish_tick_sprint(&mut self) -> (i32, String) {
        let completed = self.scheduled_current_sprint_ticks - self.remaining_sprint_ticks;
        let ms_to_complete = (self.sprint_time_spend as f64).max(1.0) / 1_000_000.0;
        let tps = ((1000.0 * completed as f64) / ms_to_complete) as i32;
        let mspt = if completed == 0 { self.milliseconds_per_tick() as f64 } else { ms_to_complete / completed as f64 };
        self.scheduled_current_sprint_ticks = 0;
        self.sprint_time_spend = 0;
        self.remaining_sprint_ticks = 0;
        self.is_frozen = self.previous_is_frozen;
        (tps, format!("{mspt:.2}"))
    }
    /// vanilla `checkShouldSprintThisTick` (`None` = keep sprinting, `Some(report)` = finished)
    pub fn check_should_sprint_this_tick(&mut self) -> Result<bool, (i32, String)> {
        if !self.run_game_elements {
            return Ok(false);
        }
        if self.remaining_sprint_ticks > 0 {
            self.sprint_tick_start_time = Some(std::time::Instant::now());
            self.remaining_sprint_ticks -= 1;
            return Ok(true);
        }
        Err(self.finish_tick_sprint())
    }
    /// vanilla `endTickWork`
    pub fn end_tick_work(&mut self) {
        if let Some(t) = self.sprint_tick_start_time {
            self.sprint_time_spend += t.elapsed().as_nanos() as i64;
        }
    }
    /// `ClientboundTickingStatePacket.from(manager)`
    pub fn state_packet(&self) -> mc_protocol::packets::play::TickingState {
        mc_protocol::packets::play::TickingState { tick_rate: self.tickrate, frozen: self.is_frozen }
    }
    /// `ClientboundTickingStepPacket.from(manager)`
    pub fn step_packet(&self) -> mc_protocol::packets::play::TickingStep {
        mc_protocol::packets::play::TickingStep { steps: self.frozen_ticks_to_run }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_data::Block;

    fn sand() -> Block {
        Block::from_name("sand").unwrap()
    }

    fn tick(b: Block, x: i32, z: i32, at: i64, p: TickPriority, sub: i64) -> ScheduledTick<Block> {
        ScheduledTick { kind: b, pos: BlockPos::new(x, 64, z), trigger_tick: at, priority: p, sub_tick_order: sub }
    }

    #[test]
    fn drain_order_and_uniqueness() {
        let mut lt: LevelTicks<Block> = LevelTicks::default();
        lt.load_chunk(ChunkPos::new(0, 0), &List::Empty, 0);
        lt.load_chunk(ChunkPos::new(1, 0), &List::Empty, 0);
        let s = sand();
        let g = Block::from_name("gravel").unwrap();
        assert!(lt.schedule(tick(s, 1, 1, 5, TickPriority::Normal, 0)));
        // same (type, pos) is ignored even with another time
        assert!(!lt.schedule(tick(s, 1, 1, 3, TickPriority::Normal, 1)));
        assert!(lt.schedule(tick(g, 1, 1, 5, TickPriority::Normal, 2)));
        assert!(lt.schedule(tick(s, 17, 1, 5, TickPriority::High, 3)));
        assert!(lt.schedule(tick(s, 2, 1, 4, TickPriority::Low, 4)));
        assert!(lt.schedule(tick(s, 3, 1, 9, TickPriority::Normal, 5)));
        let run = lt.collect(5, 65536, |_| true);
        // containers are merged by the INTRA_TICK order of their heads (chunk 1's High tick
        // first); inside a chunk ticks drain in DRAIN_ORDER (trigger tick first: the overdue
        // Low tick at t=4 before the Normal ones at t=5) — vanilla drainContainers
        let order: Vec<(i32, i64)> = run.iter().map(|t| (t.pos.x, t.sub_tick_order)).collect();
        assert_eq!(order, vec![(17, 3), (2, 4), (1, 0), (1, 2)]);
        assert_eq!(lt.count(), 1);
        // limit
        lt.schedule(tick(s, 4, 1, 6, TickPriority::Normal, 6));
        lt.schedule(tick(s, 5, 1, 6, TickPriority::Normal, 7));
        assert_eq!(lt.collect(6, 1, |_| true).len(), 1);
        // non-ticking chunks wait (parked) until the ticking chunks change
        let pending = lt.count();
        assert!(pending > 0);
        assert!(lt.collect(10, 10, |_| false).is_empty());
        assert!(lt.collect(10, 10, |_| true).is_empty(), "parked until unpark_all");
        lt.unpark_all();
        assert_eq!(lt.collect(10, 10, |_| true).len(), pending, "every parked tick runs once its chunk ticks");
        assert_eq!(lt.count(), 0);
    }

    #[test]
    fn persistence_round_trip() {
        let mut lt: LevelTicks<Block> = LevelTicks::default();
        let cp = ChunkPos::new(0, 0);
        lt.load_chunk(cp, &List::Empty, 100);
        lt.schedule(tick(sand(), 1, 2, 110, TickPriority::VeryHigh, 50));
        lt.schedule(tick(sand(), 3, 2, 104, TickPriority::Normal, 51));
        let saved = lt.save_chunk(cp, 100);
        let first = &saved.as_compounds()[0];
        assert_eq!(first.get("i").and_then(|v| v.as_str()), Some("minecraft:sand"));
        assert_eq!(first.get("t").and_then(|v| v.as_i32()), Some(10));
        assert_eq!(first.get("p").and_then(|v| v.as_i32()), Some(-2));
        let mut lt2: LevelTicks<Block> = LevelTicks::default();
        lt2.load_chunk(cp, &saved, 200);
        assert!(lt2.has_scheduled_tick(BlockPos::new(1, 64, 2), sand()));
        let run = lt2.collect(210, 10, |_| true);
        assert_eq!(run.len(), 2);
        // saved list order = sub-tick order → unpacked sub ticks -2 (x=1), -1 (x=3); the x=3
        // tick triggers earlier (204) so it drains first
        assert_eq!((run[0].pos.x, run[0].sub_tick_order), (3, -1));
        assert_eq!((run[1].pos.x, run[1].sub_tick_order, run[1].priority), (1, -2, TickPriority::VeryHigh));
    }
}
