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
    /// Ticks loaded from chunks whose type is unknown to this server (kept verbatim).
    raw_unknown: HashMap<ChunkPos, Vec<Compound>>,
}

impl<T: TickType> Default for LevelTicks<T> {
    fn default() -> Self {
        LevelTicks { containers: HashMap::new(), raw_unknown: HashMap::new() }
    }
}

impl<T: TickType> LevelTicks<T> {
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
        self.raw_unknown.remove(&pos);
    }

    /// vanilla: LevelTicks.schedule — ignored (logged) for unloaded chunks.
    pub fn schedule(&mut self, t: ScheduledTick<T>) -> bool {
        let cp = ChunkPos::new(t.pos.x >> 4, t.pos.z >> 4);
        match self.containers.get_mut(&cp) {
            Some(c) => c.schedule(t),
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

    /// vanilla: LevelTicks.tick collect phase (`sortContainersToTick` + `drainContainers` +
    /// `drainFromCurrentContainer`) — the ticks to run this game tick, in run order.
    /// `can_tick(chunk)` is vanilla's tickCheck (entity-ticking chunk).
    pub fn collect(&mut self, current_tick: i64, max: usize, can_tick: impl Fn(ChunkPos) -> bool) -> Vec<ScheduledTick<T>> {
        // containersToTick: due containers ordered by CONTAINER_DRAIN_ORDER (INTRA_TICK order of
        // their heads; vanilla's heap breaks equal heads arbitrarily, mcrs by chunk position)
        let mut queue: BTreeSet<(TickPriority, i64, ChunkPos)> = BTreeSet::new();
        for (cp, c) in &self.containers {
            if let Some(t) = c.peek()
                && t.trigger_tick <= current_tick
                && can_tick(*cp)
            {
                queue.insert((t.priority, t.sub_tick_order, *cp));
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
        out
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
        // non-ticking chunks wait
        assert!(lt.collect(10, 10, |_| false).is_empty());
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
