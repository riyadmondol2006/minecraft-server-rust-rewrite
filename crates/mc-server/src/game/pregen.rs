//! World pre-generation tasks (`mcrs:pregen/*` management methods). Chunks are generated on the
//! worker pool nearest-first (square spiral), saved, and dropped from memory unless a player views
//! them. Progress is broadcast as `mcrs:notification/pregen/progress`.

use std::collections::HashSet;
use std::time::Instant;

use mc_world::ChunkPos;
use serde_json::{Value, json};

use super::Game;
use crate::shared::RpcError;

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
    /// Next spiral index to request.
    next: u64,
    pub total: u64,
    pub done: u64,
    in_flight: HashSet<ChunkPos>,
    started: Instant,
    /// Time spent running (excludes pauses), for the rate.
    active_secs: f64,
    last_resume: Option<Instant>,
}

impl Task {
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
    /// Chunks that must not be unloaded by the regular unloader yet.
    pub fn keep_positions(&self, level: usize) -> Vec<ChunkPos> {
        self.tasks.iter().filter(|t| t.level == level).flat_map(|t| t.in_flight.iter().copied()).collect()
    }
}

/// Per-tick driver: request chunks, collect finished ones, save and drop them.
pub fn tick(g: &mut Game) {
    if g.pregen.tasks.is_empty() {
        return;
    }
    let budget_per_task = 512usize;
    let mut notify = Vec::new();
    for ti in 0..g.pregen.tasks.len() {
        let li = g.pregen.tasks[ti].level;
        // collect completions
        let finished: Vec<ChunkPos> =
            g.pregen.tasks[ti].in_flight.iter().copied().filter(|p| g.levels[li].is_loaded(*p)).collect();
        for p in &finished {
            g.pregen.tasks[ti].in_flight.remove(p);
            g.pregen.tasks[ti].done += 1;
        }
        // persist and drop finished chunks nobody is looking at (they bypass the chunk cache)
        if !finished.is_empty() {
            let game_time = g.world.game_time;
            g.levels[li].drop_unviewed(&finished, game_time);
        }
        let t = &mut g.pregen.tasks[ti];
        if t.state == State::Running {
            let side = (2 * t.radius as u64 + 1).pow(2);
            while t.in_flight.len() < budget_per_task && t.next < side && g.levels[li].in_flight() < 1024 {
                let pos = spiral(t.center, t.next);
                t.next += 1;
                if g.levels[li].is_loaded(pos) {
                    t.done += 1;
                    continue;
                }
                g.levels[li].request(pos);
                t.in_flight.insert(pos);
            }
            if t.next >= side && t.in_flight.is_empty() {
                t.state = State::Done;
                if let Some(r) = t.last_resume.take() {
                    t.active_secs += r.elapsed().as_secs_f64();
                }
                tracing::info!("pregen {} finished: {} chunks in {:.1}s", t.id, t.done, t.active_secs);
                notify.push(t.json());
            }
        }
        if g.tick.is_multiple_of(20) && g.pregen.tasks[ti].state == State::Running {
            notify.push(g.pregen.tasks[ti].json());
        }
    }
    for n in notify {
        g.shared.notify("mcrs:notification/pregen/progress", n);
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
            g.pregen.next_id += 1;
            let id = g.pregen.next_id;
            let task = Task {
                id,
                level: li,
                dimension: dim,
                center: ChunkPos::new(cx, cz),
                radius: r as i32,
                state: State::Running,
                next: 0,
                total: (2 * r as u64 + 1).pow(2),
                done: 0,
                in_flight: HashSet::new(),
                started: Instant::now(),
                active_secs: 0.0,
                last_resume: Some(Instant::now()),
            };
            let j = task.json();
            g.pregen.tasks.push(task);
            Ok(j)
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
            g.shared.notify("mcrs:notification/pregen/progress", j.clone());
            Ok(j)
        }
        _ => Err(RpcError::not_found(format!("Method not found: {method}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
