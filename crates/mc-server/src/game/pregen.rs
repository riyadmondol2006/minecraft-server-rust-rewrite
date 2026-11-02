//! World pre-generation tasks (`mcrs:pregen/*` management methods), driven through the normal
//! chunk pipeline: a task is a full-status ticket (level 33) on a window of rows that moves
//! z-then-x through 32-chunk-wide bands of the square. All windows of a task share one
//! decoration-key sequence, so decoration follows the global z-then-x order inside each band
//! (= the worldgen differential oracle's order for squares up to 32 chunks wide) independently of
//! thread count and timing. Finished chunks are saved and dropped (they bypass the chunk cache).
//! Progress is broadcast as `mcrs:notification/pregen/progress`.

use std::time::Instant;

use mc_world::ChunkPos;
use serde_json::{Value, json};

use super::Game;
use crate::chunk::level;
use crate::chunk::tickets::{Owner, Ticket};
use crate::shared::RpcError;

/// Band width (chunks).
pub const BAND: i32 = 32;
/// Rows of a band ticketed at once.
const WINDOW_ROWS: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    Cancelled,
    Done,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Paused => "paused",
            State::Cancelled => "cancelled",
            State::Done => "done",
        }
    }
}

pub struct Task {
    pub id: u32,
    pub level: usize,
    pub dimension: String,
    pub center: ChunkPos,
    pub radius: i32,
    pub state: State,
    /// Decoration-key sequence of the task.
    seq: u64,
    /// Current band and first unfinished row.
    band: i32,
    row: i32,
    pub total: u64,
    pub done: u64,
    started: Instant,
    /// Time spent running (excludes pauses), for the rate.
    active_secs: f64,
    last_resume: Option<Instant>,
}

impl Task {
    fn x0(&self) -> i32 {
        self.center.x - self.radius
    }
    fn z0(&self) -> i32 {
        self.center.z - self.radius
    }
    fn x1(&self) -> i32 {
        self.center.x + self.radius
    }
    fn z1(&self) -> i32 {
        self.center.z + self.radius
    }
    fn bands(&self) -> i32 {
        (2 * self.radius + 1 + BAND - 1) / BAND
    }
    /// Columns of the current band.
    fn band_cols(&self) -> (i32, i32) {
        let a = self.x0() + self.band * BAND;
        (a, (a + BAND - 1).min(self.x1()))
    }
    /// The ticket of the current window (`None` when finished or not running).
    pub fn ticket(&self) -> Option<Ticket> {
        if self.state != State::Running || self.band >= self.bands() {
            return None;
        }
        let (bx0, bx1) = self.band_cols();
        Some(Ticket {
            owner: Owner::Pregen(self.id),
            seq: self.seq,
            band: self.band,
            level: level::FULL,
            x0: bx0,
            z0: self.row,
            x1: bx1,
            z1: (self.row + WINDOW_ROWS - 1).min(self.z1()),
        })
    }
    fn rate(&self) -> f64 {
        let secs = self.active_secs + self.last_resume.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        if secs < 0.5 { 0.0 } else { self.done as f64 / secs }
    }
    pub fn json(&self) -> Value {
        let rate = self.rate();
        let left = self.total.saturating_sub(self.done);
        let eta = if rate > 0.0 && self.state == State::Running { Some((left as f64 / rate).round() as u64) } else { None };
        json!({
            "id": self.id,
            "state": self.state.name(),
            "dimension": self.dimension,
            "center_x": self.center.x,
            "center_z": self.center.z,
            "radius_chunks": self.radius,
            "done": self.done,
            "total": self.total,
            "chunks_per_sec": (rate * 100.0).round() / 100.0,
            "eta_s": eta,
            "elapsed_s": self.started.elapsed().as_secs(),
        })
    }
}

/// Square spiral: index 0 is the centre, then ring by ring.
pub fn spiral(center: ChunkPos, i: u64) -> ChunkPos {
    if i == 0 {
        return center;
    }
    // ring k contains indices (2k-1)^2 .. (2k+1)^2 - 1
    let k = ((((i as f64).sqrt()) + 1.0) / 2.0).floor() as i64;
    let k = if (2 * k + 1).pow(2) as u64 <= i { k + 1 } else { k };
    let start = ((2 * k - 1) * (2 * k - 1)) as u64;
    let off = (i - start) as i64;
    let side = 2 * k;
    let (x, z) = match off / side {
        0 => (k, -k + 1 + off),
        1 => (k - 1 - (off - side), k),
        2 => (-k, k - 1 - (off - 2 * side)),
        _ => (-k + 1 + (off - 3 * side), -k),
    };
    ChunkPos::new(center.x + x as i32, center.z + z as i32)
}

#[derive(Default)]
pub struct PregenManager {
    pub tasks: Vec<Task>,
    next_id: u32,
}

impl PregenManager {
    /// The pre-generation tickets of level `li`.
    pub fn tickets(&self, li: usize) -> Vec<Ticket> {
        self.tasks.iter().filter(|t| t.level == li).filter_map(|t| t.ticket()).collect()
    }
}

/// Per-tick driver: count finished rows, advance windows, notify.
pub fn tick(g: &mut Game) {
    if g.pregen.tasks.is_empty() {
        return;
    }
    let mut notify = Vec::new();
    for ti in 0..g.pregen.tasks.len() {
        let li = g.pregen.tasks[ti].level;
        loop {
            let t = &g.pregen.tasks[ti];
            if t.state != State::Running || t.band >= t.bands() {
                break;
            }
            let (bx0, bx1) = t.band_cols();
            let row = t.row;
            let level = &g.levels[li];
            // a row is done when every chunk is full; chunks within 3 of an unreadable chunk can
            // never be (it is never generated or overwritten) and are skipped
            let complete = (bx0..=bx1).all(|x| {
                let p = ChunkPos::new(x, row);
                level.is_loaded(p) || level.pipeline.failed.iter().any(|f| crate::chunk::cheb(*f, p) <= 3)
            });
            if !complete {
                break;
            }
            let t = &mut g.pregen.tasks[ti];
            t.done += (bx1 - bx0 + 1) as u64;
            t.row += 1;
            if t.row > t.z1() {
                t.band += 1;
                t.row = t.z0();
            }
        }
        let t = &mut g.pregen.tasks[ti];
        if t.state == State::Running && t.band >= t.bands() {
            t.state = State::Done;
            if let Some(r) = t.last_resume.take() {
                t.active_secs += r.elapsed().as_secs_f64();
            }
            tracing::info!("pregen {} finished: {} chunks in {:.1}s", t.id, t.done, t.active_secs);
            notify.push(t.json());
        }
        if g.tick.is_multiple_of(20) && g.pregen.tasks[ti].state == State::Running {
            notify.push(g.pregen.tasks[ti].json());
        }
    }
    for n in notify {
        // one named param, sent positionally like vanilla notifications: `params: [task]`
        g.shared.notify("mcrs:notification/pregen/progress", serde_json::json!({ "task": n }));
    }
}

fn find(g: &mut Game, params: &Value) -> Result<usize, RpcError> {
    let id = params
        .get("id")
        .or_else(|| params.as_array().and_then(|a| a.first()).and_then(|v| v.get("id")))
        .and_then(|v| v.as_u64())
        .ok_or_else(|| RpcError::invalid_params("missing id"))? as u32;
    g.pregen.tasks.iter().position(|t| t.id == id).ok_or_else(|| RpcError::invalid_params(format!("no pregen task {id}")))
}

/// Accept `{...}` or `[{...}]` parameter shapes.
fn obj(params: &Value) -> Value {
    match params {
        Value::Array(a) if a.len() == 1 => a[0].clone(),
        other => other.clone(),
    }
}

/// Start a task (also used by tests and tools).
pub fn start(g: &mut Game, li: usize, center: ChunkPos, radius: i32) -> u32 {
    g.pregen.next_id += 1;
    let id = g.pregen.next_id;
    let seq = g.levels[li].pipeline.tickets.next_seq();
    let r = radius.max(0);
    let task = Task {
        id,
        level: li,
        dimension: g.levels[li].name.clone(),
        center,
        radius: r,
        state: State::Running,
        seq,
        band: 0,
        row: center.z - r,
        total: (2 * r as u64 + 1).pow(2),
        done: 0,
        started: Instant::now(),
        active_secs: 0.0,
        last_resume: Some(Instant::now()),
    };
    g.pregen.tasks.push(task);
    id
}

pub fn rpc(g: &mut Game, method: &str, params: &Value) -> Result<Value, RpcError> {
    let params = obj(params);
    match method {
        "mcrs:pregen/start" => {
            let dim = params.get("dimension").and_then(|v| v.as_str()).unwrap_or("minecraft:overworld");
            let dim = mc_registry::qualified(dim);
            let li = g
                .levels
                .iter()
                .position(|l| l.name == dim)
                .ok_or_else(|| RpcError::invalid_params(format!("dimension {dim} is not loaded")))?;
            let cx = params.get("center_x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let cz = params.get("center_z").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let r = params
                .get("radius_chunks")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| RpcError::invalid_params("missing radius_chunks"))?;
            let max = g.shared.engine.limits.max_pregen_radius;
            if !(0..=max).contains(&r) {
                return Err(RpcError::invalid_params(format!("radius_chunks must be 0..={max} (mcrs.toml limits.max-pregen-radius)")));
            }
            let id = start(g, li, ChunkPos::new(cx, cz), r as i32);
            Ok(g.pregen.tasks.iter().find(|t| t.id == id).map(|t| t.json()).unwrap_or(Value::Null))
        }
        "mcrs:pregen/status" => {
            if params.get("id").is_some() {
                let i = find(g, &params)?;
                return Ok(g.pregen.tasks[i].json());
            }
            Ok(Value::Array(g.pregen.tasks.iter().map(|t| t.json()).collect()))
        }
        "mcrs:pregen/pause" | "mcrs:pregen/resume" | "mcrs:pregen/cancel" => {
            let i = find(g, &params)?;
            let t = &mut g.pregen.tasks[i];
            match (method, t.state) {
                ("mcrs:pregen/pause", State::Running) => {
                    t.state = State::Paused;
                    if let Some(r) = t.last_resume.take() {
                        t.active_secs += r.elapsed().as_secs_f64();
                    }
                }
                ("mcrs:pregen/resume", State::Paused) => {
                    t.state = State::Running;
                    t.last_resume = Some(Instant::now());
                }
                ("mcrs:pregen/cancel", State::Running | State::Paused) => {
                    t.state = State::Cancelled;
                    if let Some(r) = t.last_resume.take() {
                        t.active_secs += r.elapsed().as_secs_f64();
                    }
                }
                (_, s) => return Err(RpcError::invalid_params(format!("task {} is {}", t.id, s.name()))),
            }
            let j = t.json();
            g.shared.notify("mcrs:notification/pregen/progress", serde_json::json!({ "task": j.clone() }));
            Ok(j)
        }
        _ => Err(RpcError::not_found(format!("Method not found: {method}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn spiral_covers_square_once() {
        let c = ChunkPos::new(3, -2);
        for r in 0..6i32 {
            let n = (2 * r as u64 + 1).pow(2);
            let set: HashSet<ChunkPos> = (0..n).map(|i| spiral(c, i)).collect();
            assert_eq!(set.len() as u64, n, "radius {r}");
            assert!(set.iter().all(|p| (p.x - c.x).abs() <= r && (p.z - c.z).abs() <= r));
        }
        assert_eq!(spiral(c, 0), c);
    }

    #[test]
    fn bands_cover_the_square() {
        let mut t = Task {
            id: 1,
            level: 0,
            dimension: String::new(),
            center: ChunkPos::new(0, 0),
            radius: 40,
            state: State::Running,
            seq: 1,
            band: 0,
            row: -40,
            total: 81 * 81,
            done: 0,
            started: Instant::now(),
            active_secs: 0.0,
            last_resume: None,
        };
        assert_eq!(t.bands(), 3);
        let mut cols = 0;
        for b in 0..t.bands() {
            t.band = b;
            let (a, z) = t.band_cols();
            cols += z - a + 1;
        }
        assert_eq!(cols, 81);
    }
}
