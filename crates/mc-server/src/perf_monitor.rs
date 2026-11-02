//! Performance monitor behind `mcrs:perf/report` (panel performance advisor, docs/features/
//! D-performance-advisor.md): per-phase tick timing with rolling windows, the worst recent ticks
//! and the phase that dominated them, sampled per-entity-type / per-chunk entity tick cost.
//!
//! Recording is cheap: phase times are relaxed atomic adds on the tick thread; one short lock
//! per tick stores the sample. Per-entity timing (two `Instant::now` per entity) runs only on
//! every 20th tick, and on every tick after a slow one.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mc_world::ChunkPos;
use parking_lot::Mutex;
use serde_json::{Value, json};

/// Tick phases (the order is the order inside a tick; level phases are summed over levels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Phase {
    /// Packets, console commands and management calls handled at the start of the tick.
    Messages,
    /// Game time / clocks, time packets and weather.
    TimeWeather,
    /// Chunk loading/generation results and scheduling (`chunk_tick`).
    ChunkPipeline,
    /// Data-pack `#minecraft:tick` functions.
    Functions,
    /// Simulation-distance ticking sets.
    TickingUpdate,
    BlockTicks,
    FluidTicks,
    /// Natural spawning + random ticks (`tickChunks`).
    ChunkTicks,
    /// Block-change broadcast + entity/player tracking packets.
    Tracking,
    BlockEvents,
    Entities,
    BlockEntities,
    Light,
    /// Connection ticks (keep-alive, idle, ...) and deferred actions.
    Players,
    /// Pre-generation scheduling.
    Pregen,
    Unload,
    /// Chunk sending: packet encoding and queueing to the connections (network flush).
    SendChunks,
    /// Autosave and eager chunk saving.
    Autosave,
}

pub const NPHASE: usize = 18;

/// (phase, key, label) in tick order.
pub const PHASES: [(Phase, &str, &str); NPHASE] = [
    (Phase::Messages, "messages", "Incoming packets, commands and management calls"),
    (Phase::TimeWeather, "time_weather", "Time, clocks and weather"),
    (Phase::ChunkPipeline, "chunk_pipeline", "Chunk loading / generation scheduling and results"),
    (Phase::Functions, "functions", "Data-pack tick functions"),
    (Phase::TickingUpdate, "ticking_update", "Simulation-distance bookkeeping"),
    (Phase::BlockTicks, "block_ticks", "Scheduled block ticks (redstone, ...)"),
    (Phase::FluidTicks, "fluid_ticks", "Scheduled fluid ticks"),
    (Phase::ChunkTicks, "chunk_ticks", "Mob spawning and random ticks"),
    (Phase::Tracking, "tracking", "Block-change broadcast and entity tracking"),
    (Phase::BlockEvents, "block_events", "Block events (pistons, note blocks, ...)"),
    (Phase::Entities, "entities", "Entity ticking (mobs, items, projectiles, players)"),
    (Phase::BlockEntities, "block_entities", "Block entities (furnaces, hoppers, ...)"),
    (Phase::Light, "light", "Light engine"),
    (Phase::Players, "players", "Connection ticks and deferred actions"),
    (Phase::Pregen, "pregen", "Pre-generation scheduling"),
    (Phase::Unload, "unload", "Chunk unloading"),
    (Phase::SendChunks, "send_chunks", "Chunk sending / network flush"),
    (Phase::Autosave, "autosave", "Autosave and eager chunk saving"),
];

/// Ticks kept individually (1 minute at 20 TPS).
const TICK_WINDOW: usize = 1200;
/// Per-second aggregates kept (15 minutes).
const SECOND_WINDOW: usize = 900;
const SLOW_KEEP: usize = 32;
const WORST_KEEP: usize = 10;
/// Worst ticks older than this are dropped from the "worst" list.
const WORST_MAX_AGE_MS: u64 = 15 * 60 * 1000;
/// Entity profiles roll over into the "previous" bucket after this long.
const PROFILE_BUCKET: Duration = Duration::from_secs(60);
const TOP_N: usize = 10;

/// Stopwatch for consecutive phases: each `mark` books the time since the previous mark.
pub struct Lap(Instant);

impl Lap {
    pub fn start() -> Lap {
        Lap(Instant::now())
    }
    pub fn mark(&mut self, pm: &PerfMonitor, p: Phase) {
        let now = Instant::now();
        pm.add(p, now - self.0);
        self.0 = now;
    }
    /// Restart without booking (the time since the last mark counts as `other`).
    pub fn skip(&mut self) {
        self.0 = Instant::now();
    }
}

#[derive(Clone, Copy)]
struct Sample {
    tick: u64,
    at_ms: u64,
    total_us: u32,
    us: [u32; NPHASE],
}

#[derive(Clone, Copy, Default)]
struct SecAgg {
    ticks: u32,
    total_us: u64,
    max_us: u32,
    us: [u64; NPHASE],
}

/// (entity type, count, ns) and (level, chunk, count, ns) of one profiled tick.
type TickProfile = (Vec<(u16, u32, u64)>, Vec<(usize, ChunkPos, u32, u64)>);

#[derive(Clone)]
struct SlowTick {
    sample: Sample,
    entities: u64,
    /// Top entity types / chunks of this very tick (when it was profiled).
    profile: Option<TickProfile>,
}

/// Per-entity tick cost collected on one profiled tick of one level.
#[derive(Default)]
pub struct EntityProfile {
    /// entity type id → (entities ticked, ns)
    pub by_kind: HashMap<u16, (u32, u64)>,
    /// chunk → (entities ticked, ns)
    pub by_chunk: HashMap<ChunkPos, (u32, u64)>,
}

impl EntityProfile {
    pub fn record(&mut self, kind: u16, cp: ChunkPos, d: Duration) {
        let ns = d.as_nanos() as u64;
        let k = self.by_kind.entry(kind).or_default();
        k.0 += 1;
        k.1 += ns;
        let c = self.by_chunk.entry(cp).or_default();
        c.0 += 1;
        c.1 += ns;
    }
}

#[derive(Default)]
struct ProfileBucket {
    ticks: u32,
    by_kind: HashMap<u16, (u64, u64)>,
    by_chunk: HashMap<(usize, ChunkPos), (u64, u64)>,
}

#[derive(Default)]
struct Inner {
    samples: VecDeque<Sample>,
    seconds: VecDeque<SecAgg>,
    cur_sec: SecAgg,
    cur_sec_start: Option<Instant>,
    slow: VecDeque<SlowTick>,
    worst: Vec<SlowTick>,
    slow_total: u64,
    ticks_total: u64,
    last_total_us: u32,
    /// Profiles of the current tick (levels report separately; merged at end of tick).
    tick_profile: Vec<(usize, EntityProfile)>,
    profiled_ticks: u64,
    prof_cur: ProfileBucket,
    prof_prev: ProfileBucket,
    prof_rolled: Option<Instant>,
}

pub struct PerfMonitor {
    cur: [AtomicU64; NPHASE],
    detail: AtomicBool,
    inner: Mutex<Inner>,
}

impl Default for PerfMonitor {
    fn default() -> Self {
        PerfMonitor { cur: std::array::from_fn(|_| AtomicU64::new(0)), detail: AtomicBool::new(false), inner: Mutex::new(Inner::default()) }
    }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn us(d: Duration) -> u32 {
    d.as_micros().min(u32::MAX as u128) as u32
}

fn ms(us: f64) -> f64 {
    (us / 10.0).round() / 100.0
}

impl PerfMonitor {
    /// Call at the start of a tick: decides whether entities are profiled this tick.
    pub fn begin_tick(&self, tick: u64) {
        let last_slow = self.inner.lock().last_total_us > 50_000;
        self.detail.store(tick.is_multiple_of(20) || last_slow, Ordering::Relaxed);
        for c in &self.cur {
            c.store(0, Ordering::Relaxed);
        }
    }

    /// Whether this tick measures every entity's tick (see module docs).
    pub fn profiling_entities(&self) -> bool {
        self.detail.load(Ordering::Relaxed)
    }

    pub fn add(&self, p: Phase, d: Duration) {
        self.cur[p as usize].fetch_add(d.as_nanos() as u64, Ordering::Relaxed);
    }

    /// Entity profile of level `li` for the current tick.
    pub fn submit_entity_profile(&self, li: usize, p: EntityProfile) {
        self.inner.lock().tick_profile.push((li, p));
    }

    #[allow(clippy::needless_range_loop)] // parallel phase arrays
    /// Call after the tick with its total work time; `entities` = entities + players.
    pub fn end_tick(&self, tick: u64, work: Duration, entities: u64) {
        let now = Instant::now();
        let mut s = Sample { tick, at_ms: unix_ms(), total_us: us(work), us: [0; NPHASE] };
        for (i, c) in self.cur.iter().enumerate() {
            s.us[i] = (c.load(Ordering::Relaxed) / 1000).min(u32::MAX as u64) as u32;
        }
        let mut g = self.inner.lock();
        let g = &mut *g;
        g.ticks_total += 1;
        g.last_total_us = s.total_us;
        g.samples.push_back(s);
        while g.samples.len() > TICK_WINDOW {
            g.samples.pop_front();
        }
        // per-second aggregates
        let start = *g.cur_sec_start.get_or_insert(now);
        if now.duration_since(start) >= Duration::from_secs(1) {
            let done = std::mem::take(&mut g.cur_sec);
            g.seconds.push_back(done);
            while g.seconds.len() > SECOND_WINDOW {
                g.seconds.pop_front();
            }
            g.cur_sec_start = Some(now);
        }
        let a = &mut g.cur_sec;
        a.ticks += 1;
        a.total_us += s.total_us as u64;
        a.max_us = a.max_us.max(s.total_us);
        for i in 0..NPHASE {
            a.us[i] += s.us[i] as u64;
        }
        // entity profile of this tick
        let tick_prof = std::mem::take(&mut g.tick_profile);
        let profiled = !tick_prof.is_empty();
        let mut slow_profile = None;
        if profiled {
            g.profiled_ticks += 1;
            if g.prof_rolled.is_none_or(|t| now.duration_since(t) >= PROFILE_BUCKET) {
                g.prof_prev = std::mem::take(&mut g.prof_cur);
                g.prof_rolled = Some(now);
            }
            g.prof_cur.ticks += 1;
            let mut kinds: HashMap<u16, (u32, u64)> = HashMap::new();
            let mut chunks: Vec<(usize, ChunkPos, u32, u64)> = Vec::new();
            for (li, p) in &tick_prof {
                for (k, (n, ns)) in &p.by_kind {
                    let e = g.prof_cur.by_kind.entry(*k).or_default();
                    e.0 += *n as u64;
                    e.1 += ns;
                    let t = kinds.entry(*k).or_default();
                    t.0 += n;
                    t.1 += ns;
                }
                for (c, (n, ns)) in &p.by_chunk {
                    let e = g.prof_cur.by_chunk.entry((*li, *c)).or_default();
                    e.0 += *n as u64;
                    e.1 += ns;
                    chunks.push((*li, *c, *n, *ns));
                }
            }
            if s.total_us > 50_000 {
                let mut k: Vec<(u16, u32, u64)> = kinds.into_iter().map(|(k, (n, ns))| (k, n, ns)).collect();
                k.sort_by_key(|x| std::cmp::Reverse(x.2));
                k.truncate(5);
                chunks.sort_by_key(|x| std::cmp::Reverse(x.3));
                chunks.truncate(5);
                slow_profile = Some((k, chunks));
            }
        }
        if s.total_us > 50_000 {
            g.slow_total += 1;
            let st = SlowTick { sample: s, entities, profile: slow_profile };
            g.slow.push_back(st.clone());
            while g.slow.len() > SLOW_KEEP {
                g.slow.pop_front();
            }
            let cutoff = s.at_ms.saturating_sub(WORST_MAX_AGE_MS);
            g.worst.retain(|w| w.sample.at_ms >= cutoff);
            g.worst.push(st);
            g.worst.sort_by_key(|w| std::cmp::Reverse(w.sample.total_us));
            g.worst.truncate(WORST_KEEP);
        }
    }

    #[allow(clippy::needless_range_loop)] // parallel phase arrays
    /// Phase timing, slow ticks and entity profile as JSON (`mcrs:perf/report` → `tick`).
    pub fn tick_report(&self, kind_name: impl Fn(u16) -> String, level_name: impl Fn(usize) -> String) -> Value {
        let g = self.inner.lock();
        let window = |n: usize| -> (f64, [f64; NPHASE], f64, usize) {
            let k = g.samples.len().min(n);
            if k == 0 {
                return (0.0, [0.0; NPHASE], 0.0, 0);
            }
            let mut tot = 0f64;
            let mut ph = [0f64; NPHASE];
            let mut max = 0f64;
            for s in g.samples.iter().skip(g.samples.len() - k) {
                tot += s.total_us as f64;
                max = max.max(s.total_us as f64);
                for i in 0..NPHASE {
                    ph[i] += s.us[i] as f64;
                }
            }
            for v in &mut ph {
                *v /= k as f64;
            }
            (tot / k as f64, ph, max, k)
        };
        let (avg5, ph5, max5, n5) = window(100);
        let (avg60, ph60, max60, n60) = window(TICK_WINDOW);
        // 5 and 15 minutes from the per-second aggregates
        let secs = |n: usize| -> (f64, [f64; NPHASE], u64) {
            let mut t = 0u64;
            let mut tot = 0u64;
            let mut ph = [0u64; NPHASE];
            for a in g.seconds.iter().rev().take(n) {
                t += a.ticks as u64;
                tot += a.total_us;
                for i in 0..NPHASE {
                    ph[i] += a.us[i];
                }
            }
            if t == 0 {
                return (0.0, [0.0; NPHASE], 0);
            }
            (tot as f64 / t as f64, ph.map(|v| v as f64 / t as f64), t)
        };
        let (avg300, ph300, n300) = secs(300);
        let (avg900, ph900, n900) = secs(900);
        let mut max60_ph = [0u32; NPHASE];
        let mut p95_ph = [0f64; NPHASE];
        {
            let k = g.samples.len();
            for i in 0..NPHASE {
                let mut v: Vec<u32> = g.samples.iter().map(|s| s.us[i]).collect();
                max60_ph[i] = v.iter().copied().max().unwrap_or(0);
                if k > 0 {
                    v.sort_unstable();
                    p95_ph[i] = v[((k - 1) as f64 * 0.95).round() as usize] as f64;
                }
            }
        }
        let phase_json = |i: usize| {
            json!({
                "key": PHASES[i].1, "label": PHASES[i].2,
                "avg_ms_5s": ms(ph5[i]), "avg_ms_1m": ms(ph60[i]), "avg_ms_5m": ms(ph300[i]), "avg_ms_15m": ms(ph900[i]),
                "p95_ms_1m": ms(p95_ph[i]), "max_ms_1m": ms(max60_ph[i] as f64),
                "share_1m": if avg60 > 0.0 { ((ph60[i] / avg60) * 1000.0).round() / 1000.0 } else { 0.0 },
            })
        };
        let mut phases: Vec<Value> = (0..NPHASE).map(phase_json).collect();
        let other = |avg: f64, ph: &[f64; NPHASE]| (avg - ph.iter().sum::<f64>()).max(0.0);
        phases.push(json!({
            "key": "other", "label": "Everything not attributed to a phase",
            "avg_ms_5s": ms(other(avg5, &ph5)), "avg_ms_1m": ms(other(avg60, &ph60)),
            "avg_ms_5m": ms(other(avg300, &ph300)), "avg_ms_15m": ms(other(avg900, &ph900)),
            "p95_ms_1m": Value::Null, "max_ms_1m": Value::Null,
            "share_1m": if avg60 > 0.0 { ((other(avg60, &ph60) / avg60) * 1000.0).round() / 1000.0 } else { 0.0 },
        }));
        let slow_json = |st: &SlowTick| {
            let s = &st.sample;
            let (di, dv) = s.us.iter().enumerate().max_by_key(|(_, v)| **v).map(|(i, v)| (i, *v)).unwrap_or((0, 0));
            let mut top: Vec<(usize, u32)> = s.us.iter().copied().enumerate().filter(|(_, v)| *v >= 1000).collect();
            top.sort_by_key(|x| std::cmp::Reverse(x.1));
            let mut v = json!({
                "tick": s.tick, "at_ms": s.at_ms, "total_ms": ms(s.total_us as f64),
                "dominant": PHASES[di].1, "dominant_ms": ms(dv as f64),
                "dominant_share": if s.total_us > 0 { ((dv as f64 / s.total_us as f64) * 1000.0).round() / 1000.0 } else { 0.0 },
                "phases": top.iter().map(|(i, v)| json!({"key": PHASES[*i].1, "ms": ms(*v as f64)})).collect::<Vec<_>>(),
                "entities": st.entities,
                "profiled": st.profile.is_some(),
            });
            if let Some((kinds, chunks)) = &st.profile {
                v["top_entity_types"] =
                    kinds.iter().map(|(k, n, ns)| json!({"type": kind_name(*k), "count": n, "ms": ms(*ns as f64 / 1000.0)})).collect();
                v["top_chunks"] = chunks
                    .iter()
                    .map(|(li, c, n, ns)| json!({"dimension": level_name(*li), "chunk_x": c.x, "chunk_z": c.z, "entities": n, "ms": ms(*ns as f64 / 1000.0)}))
                    .collect();
            }
            v
        };
        // entity profile: current + previous bucket
        let ticks = (g.prof_cur.ticks + g.prof_prev.ticks).max(1) as f64;
        let mut kinds: HashMap<u16, (u64, u64)> = HashMap::new();
        let mut chunks: HashMap<(usize, ChunkPos), (u64, u64)> = HashMap::new();
        for b in [&g.prof_cur, &g.prof_prev] {
            for (k, (n, ns)) in &b.by_kind {
                let e = kinds.entry(*k).or_default();
                e.0 += n;
                e.1 += ns;
            }
            for (c, (n, ns)) in &b.by_chunk {
                let e = chunks.entry(*c).or_default();
                e.0 += n;
                e.1 += ns;
            }
        }
        let mut kinds: Vec<_> = kinds.into_iter().collect();
        kinds.sort_by_key(|x| std::cmp::Reverse(x.1.1));
        let total_entity_ns: u64 = kinds.iter().map(|k| k.1.1).sum();
        let mut chunks: Vec<_> = chunks.into_iter().collect();
        chunks.sort_by_key(|x| std::cmp::Reverse(x.1.1));
        let slow_1m = g.samples.iter().filter(|s| s.total_us > 50_000).count();
        json!({
            "mspt": {
                "avg_5s": ms(avg5), "avg_1m": ms(avg60), "avg_5m": ms(avg300), "avg_15m": ms(avg900),
                "max_5s": ms(max5), "max_1m": ms(max60),
                "samples": {"5s": n5, "1m": n60, "5m": n300, "15m": n900},
            },
            "phases": phases,
            "slow_ticks": {
                "threshold_ms": 50,
                "last_1m": slow_1m,
                "total": g.slow_total,
                "ticks_total": g.ticks_total,
                "recent": g.slow.iter().rev().take(SLOW_KEEP).map(slow_json).collect::<Vec<_>>(),
                "worst_15m": g.worst.iter().map(slow_json).collect::<Vec<_>>(),
            },
            "entity_profile": {
                "profiled_ticks": g.prof_cur.ticks + g.prof_prev.ticks,
                "profiled_ticks_total": g.profiled_ticks,
                "window_s": 60 + g.prof_rolled.map(|t| t.elapsed().as_secs().min(60)).unwrap_or(0),
                "avg_ms_per_profiled_tick": ms(total_entity_ns as f64 / 1000.0 / ticks),
                "by_type": kinds.iter().take(TOP_N * 2).map(|(k, (n, ns))| json!({
                    "type": kind_name(*k),
                    "avg_count": ((*n as f64 / ticks) * 10.0).round() / 10.0,
                    "avg_ms": ms(*ns as f64 / 1000.0 / ticks),
                    "us_per_entity": if *n > 0 { ((*ns as f64 / *n as f64 / 1000.0) * 100.0).round() / 100.0 } else { 0.0 },
                    "share": if total_entity_ns > 0 { ((*ns as f64 / total_entity_ns as f64) * 1000.0).round() / 1000.0 } else { 0.0 },
                })).collect::<Vec<_>>(),
                "by_chunk": chunks.iter().take(TOP_N).map(|((li, c), (n, ns))| json!({
                    "dimension": level_name(*li), "chunk_x": c.x, "chunk_z": c.z,
                    "block_x": c.x * 16 + 8, "block_z": c.z * 16 + 8,
                    "avg_entities": ((*n as f64 / ticks) * 10.0).round() / 10.0,
                    "avg_ms": ms(*ns as f64 / 1000.0 / ticks),
                })).collect::<Vec<_>>(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_table_matches_enum() {
        for (i, (p, _, _)) in PHASES.iter().enumerate() {
            assert_eq!(*p as usize, i);
        }
    }

    #[test]
    fn windows_slow_ticks_and_dominant_phase() {
        let pm = PerfMonitor::default();
        for t in 1..=200u64 {
            pm.begin_tick(t);
            pm.add(Phase::Entities, Duration::from_millis(if t == 150 { 80 } else { 10 }));
            pm.add(Phase::Light, Duration::from_millis(2));
            if pm.profiling_entities() {
                let mut p = EntityProfile::default();
                p.record(5, ChunkPos::new(3, -2), Duration::from_millis(9));
                pm.submit_entity_profile(0, p);
            }
            let total = if t == 150 { 90 } else { 15 };
            pm.end_tick(t, Duration::from_millis(total), 42);
        }
        let r = pm.tick_report(|k| format!("kind{k}"), |l| format!("dim{l}"));
        assert_eq!(r["slow_ticks"]["total"], 1);
        let w = &r["slow_ticks"]["worst_15m"][0];
        assert_eq!(w["tick"], 150);
        assert_eq!(w["dominant"], "entities");
        assert_eq!(w["total_ms"], 90.0);
        assert_eq!(w["entities"], 42);
        // tick 150 is a multiple of 10 but not of 20, and tick 149 was fast → not profiled
        assert_eq!(w["profiled"], false);
        let ph = r["phases"].as_array().unwrap();
        let ent = ph.iter().find(|p| p["key"] == "entities").unwrap();
        assert_eq!(ent["avg_ms_5s"], 10.7); // tick 150 (80 ms) is inside the last 100 ticks
        assert_eq!(ent["max_ms_1m"], 80.0);
        let other = ph.iter().find(|p| p["key"] == "other").unwrap();
        assert!((other["avg_ms_5s"].as_f64().unwrap() - 3.05).abs() < 0.01); // (99×3 + 8) / 100
        assert_eq!(r["entity_profile"]["by_type"][0]["type"], "kind5");
        assert_eq!(r["entity_profile"]["by_chunk"][0]["chunk_x"], 3);
        assert_eq!(r["entity_profile"]["by_chunk"][0]["block_z"], -24);
    }

    #[test]
    fn tick_after_slow_tick_is_profiled() {
        let pm = PerfMonitor::default();
        pm.begin_tick(1);
        pm.end_tick(1, Duration::from_millis(70), 0);
        pm.begin_tick(2);
        assert!(pm.profiling_entities());
        let mut p = EntityProfile::default();
        p.record(7, ChunkPos::new(0, 0), Duration::from_millis(60));
        pm.submit_entity_profile(1, p);
        pm.end_tick(2, Duration::from_millis(65), 9);
        pm.begin_tick(3);
        let r = pm.tick_report(|k| format!("k{k}"), |l| format!("d{l}"));
        let recent = &r["slow_ticks"]["recent"][0];
        assert_eq!(recent["tick"], 2);
        assert_eq!(recent["profiled"], true);
        assert_eq!(recent["top_entity_types"][0]["type"], "k7");
        assert_eq!(recent["top_chunks"][0]["dimension"], "d1");
    }
}
