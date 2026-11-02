//! Server metrics exposed through `mcrs:metrics` on the management protocol.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};

/// Number of ticks kept for MSPT percentiles (1 minute at 20 TPS).
const HISTORY: usize = 1200;

#[derive(Default)]
struct TickHistory {
    /// Work time per tick (ns), newest last.
    work_ns: VecDeque<u64>,
    /// Tick start instants, newest last (for TPS).
    starts: VecDeque<Instant>,
}

/// Sliding-window rate of a monotonically increasing counter.
struct Rate {
    samples: VecDeque<(Instant, u64)>,
}

impl Rate {
    fn new() -> Self {
        Rate { samples: VecDeque::new() }
    }
    fn sample(&mut self, now: Instant, v: u64) -> f64 {
        self.samples.push_back((now, v));
        while self.samples.len() > 2 && now.duration_since(self.samples[0].0) > Duration::from_secs(10) {
            self.samples.pop_front();
        }
        let (t0, v0) = self.samples[0];
        let dt = now.duration_since(t0).as_secs_f64();
        if dt < 0.25 { 0.0 } else { (v.saturating_sub(v0)) as f64 / dt }
    }
}

/// Tick phases timed on the tick thread for `mcrs:metrics/tick_breakdown` (performance advisor).
/// Level phases are summed over all dimensions; time not covered by a phase is reported as `other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Packets and management calls handled at the start of the tick.
    Messages,
    /// Generation/loading results, promotion to full chunks.
    ChunkPipeline,
    /// Data-pack `#minecraft:tick` functions.
    Functions,
    /// Simulation-distance ticking sets.
    TickingUpdate,
    BlockTicks,
    FluidTicks,
    /// Natural spawning + random ticks (`tickChunks`).
    ChunkTicks,
    /// Block-change broadcast.
    Broadcast,
    TrackEntities,
    TrackPlayers,
    BlockEvents,
    Entities,
    BlockEntities,
    Light,
    /// Players, deferred actions and pre-generation scheduling.
    Players,
    Unload,
    SendChunks,
    Autosave,
}

pub const PHASES: [(Phase, &str, &str); 18] = [
    (Phase::Messages, "messages", "Incoming packets and management calls"),
    (Phase::ChunkPipeline, "chunk_pipeline", "Chunk generation/loading results"),
    (Phase::Functions, "functions", "Data-pack tick functions"),
    (Phase::TickingUpdate, "ticking_update", "Simulation-distance bookkeeping"),
    (Phase::BlockTicks, "block_ticks", "Scheduled block ticks (redstone, ...)"),
    (Phase::FluidTicks, "fluid_ticks", "Scheduled fluid ticks"),
    (Phase::ChunkTicks, "chunk_ticks", "Mob spawning and random ticks"),
    (Phase::Broadcast, "broadcast", "Block-change broadcast"),
    (Phase::TrackEntities, "track_entities", "Entity tracking (who sees what)"),
    (Phase::TrackPlayers, "track_players", "Player tracking"),
    (Phase::BlockEvents, "block_events", "Block events (pistons, note blocks, ...)"),
    (Phase::Entities, "entities", "Entity ticking (mobs, items, projectiles)"),
    (Phase::BlockEntities, "block_entities", "Block entities (furnaces, hoppers, ...)"),
    (Phase::Light, "light", "Light engine"),
    (Phase::Players, "players", "Player ticking and pre-generation scheduling"),
    (Phase::Unload, "unload", "Chunk unloading"),
    (Phase::SendChunks, "send_chunks", "Chunk sending (encoding)"),
    (Phase::Autosave, "autosave", "Autosave and eager chunk saving"),
];
const NPHASE: usize = PHASES.len();

/// One tick's phase times in microseconds (saturating), plus the total work time.
#[derive(Clone, Copy)]
struct PhaseSample {
    tick: u64,
    at_ms: u64,
    total_us: u32,
    us: [u32; NPHASE],
}

/// Last slow ticks (> 50 ms) kept with their breakdown.
const SLOW_KEEP: usize = 32;

#[derive(Default)]
struct PhaseHistory {
    samples: VecDeque<PhaseSample>,
    slow: VecDeque<PhaseSample>,
}

pub struct Metrics {
    pub started: Instant,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    pub chunks_generated: AtomicU64,
    pub chunks_loaded_from_disk: AtomicU64,
    pub chunk_gen_queued: AtomicU64,
    pub chunks_sent: AtomicU64,
    pub players: AtomicU64,
    pub entities: AtomicU64,
    pub tick_count: AtomicU64,
    loaded_chunks: Mutex<BTreeMap<String, u64>>,
    ticks: Mutex<TickHistory>,
    rates: Mutex<(Rate, Rate, Rate)>,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Metrics {
            started: Instant::now(),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
            chunks_generated: AtomicU64::new(0),
            chunks_loaded_from_disk: AtomicU64::new(0),
            chunk_gen_queued: AtomicU64::new(0),
            chunks_sent: AtomicU64::new(0),
            players: AtomicU64::new(0),
            entities: AtomicU64::new(0),
            tick_count: AtomicU64::new(0),
            loaded_chunks: Mutex::new(BTreeMap::new()),
            ticks: Mutex::new(TickHistory::default()),
            rates: Mutex::new((Rate::new(), Rate::new(), Rate::new())),
        }
    }

    /// Record one finished tick: when it started and how long the work took.
    pub fn record_tick(&self, start: Instant, work: Duration) {
        let mut t = self.ticks.lock();
        t.work_ns.push_back(work.as_nanos() as u64);
        t.starts.push_back(start);
        while t.work_ns.len() > HISTORY {
            t.work_ns.pop_front();
        }
        while t.starts.len() > 101 {
            t.starts.pop_front();
        }
        self.tick_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_loaded_chunks(&self, dim: &str, n: u64) {
        self.loaded_chunks.lock().insert(dim.to_owned(), n);
    }

    pub fn loaded_chunks(&self) -> BTreeMap<String, u64> {
        self.loaded_chunks.lock().clone()
    }

    /// Ticks per second over the last ≤100 ticks (vanilla-style, capped at 20 when on time).
    pub fn tps(&self) -> f64 {
        let t = self.ticks.lock();
        if t.starts.len() < 2 {
            return 20.0;
        }
        let span = t.starts.back().unwrap().duration_since(*t.starts.front().unwrap()).as_secs_f64();
        if span <= 0.0 { 20.0 } else { ((t.starts.len() - 1) as f64 / span).min(20.0) }
    }

    /// (avg, p50, p95, p99, max) in milliseconds over the last minute.
    pub fn mspt(&self) -> (f64, f64, f64, f64, f64) {
        let t = self.ticks.lock();
        if t.work_ns.is_empty() {
            return (0.0, 0.0, 0.0, 0.0, 0.0);
        }
        let mut v: Vec<u64> = t.work_ns.iter().copied().collect();
        drop(t);
        v.sort_unstable();
        let ms = |ns: u64| ns as f64 / 1e6;
        let pct = |p: f64| ms(v[((v.len() - 1) as f64 * p).round() as usize]);
        let avg = v.iter().sum::<u64>() as f64 / v.len() as f64 / 1e6;
        (avg, pct(0.5), pct(0.95), pct(0.99), ms(*v.last().unwrap()))
    }

    /// Recent MSPT values (newest last), for dashboards.
    pub fn mspt_history(&self, n: usize) -> Vec<f64> {
        let t = self.ticks.lock();
        let skip = t.work_ns.len().saturating_sub(n);
        t.work_ns.iter().skip(skip).map(|ns| *ns as f64 / 1e6).collect()
    }

    pub fn snapshot(&self) -> Value {
        let now = Instant::now();
        let (avg, p50, p95, p99, max) = self.mspt();
        let (gen_rate, in_rate, out_rate) = {
            let mut r = self.rates.lock();
            (
                r.0.sample(now, self.chunks_generated.load(Ordering::Relaxed)),
                r.1.sample(now, self.bytes_in.load(Ordering::Relaxed)),
                r.2.sample(now, self.bytes_out.load(Ordering::Relaxed)),
            )
        };
        json!({
            "tps": round2(self.tps()),
            "mspt": { "avg": round2(avg), "p50": round2(p50), "p95": round2(p95), "p99": round2(p99), "max": round2(max) },
            "players": self.players.load(Ordering::Relaxed),
            "loaded_chunks": self.loaded_chunks(),
            "entities": self.entities.load(Ordering::Relaxed),
            "memory_rss_bytes": rss_bytes(),
            "chunk_gen": {
                "queued": self.chunk_gen_queued.load(Ordering::Relaxed),
                "completed_total": self.chunks_generated.load(Ordering::Relaxed),
                "per_second": round2(gen_rate),
            },
            "net": {
                "bytes_in_per_sec": round2(in_rate),
                "bytes_out_per_sec": round2(out_rate),
                "bytes_in_total": self.bytes_in.load(Ordering::Relaxed),
                "bytes_out_total": self.bytes_out.load(Ordering::Relaxed),
            },
            "uptime_s": now.duration_since(self.started).as_secs(),
            "ticks_total": self.tick_count.load(Ordering::Relaxed),
            "chunks_loaded_from_disk_total": self.chunks_loaded_from_disk.load(Ordering::Relaxed),
            "chunks_sent_total": self.chunks_sent.load(Ordering::Relaxed),
        })
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Resident set size from `/proc/self/statm` (Linux); 0 elsewhere.
pub fn rss_bytes() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok()))
        .map(|pages| pages * 4096)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let m = Metrics::new();
        let t0 = Instant::now();
        for i in 1..=100u64 {
            m.record_tick(t0 + Duration::from_millis(50 * i), Duration::from_millis(i));
        }
        let (avg, p50, p95, p99, max) = m.mspt();
        assert!((avg - 50.5).abs() < 1e-9);
        assert_eq!(p50, 51.0);
        assert_eq!(p95, 95.0);
        assert_eq!(p99, 99.0);
        assert_eq!(max, 100.0);
        assert!((m.tps() - 20.0).abs() < 1e-6);
        let s = m.snapshot();
        assert!(s["mspt"]["p99"].as_f64().is_some());
        assert!(s["chunk_gen"]["per_second"].is_number());
    }
}
