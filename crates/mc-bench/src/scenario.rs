//! Scenario files (`bench/*.toml`): what to run, how often, and under which conditions.

use serde::Deserialize;

use crate::results::Impl;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Short id used in result file names.
    pub name: String,
    /// Shown prominently in reports (e.g. "preliminary — shared, loaded machine").
    pub label: String,
    #[serde(default = "d_seed")]
    pub seed: String,
    #[serde(default = "d_repeats")]
    pub repeats: usize,
    /// taskset CPU list for servers and kernel processes (None = no pinning).
    pub server_cpus: Option<String>,
    /// Informational: CPU list the bench process itself was pinned to by the wrapper script.
    pub bench_cpus: Option<String>,
    /// systemd scope MemoryMax for each server process (both implementations).
    pub memory_max: Option<String>,
    #[serde(default = "d_java_args")]
    pub java_args: Vec<String>,
    /// mcrs `--threads` (None = mcrs default = available CPUs).
    pub mcrs_threads: Option<usize>,
    #[serde(default = "d_impls")]
    pub implementations: Vec<Impl>,
    #[serde(default = "d_view")]
    pub view_distance: u32,
    #[serde(default = "d_sim")]
    pub simulation_distance: u32,
    #[serde(default = "d_port")]
    pub port: u16,
    #[serde(default = "d_mgmt_port")]
    pub mgmt_port: u16,
    #[serde(default = "d_startup_timeout")]
    pub startup_timeout_s: u64,
    /// Background busy cores above which a measurement is flagged as noisy.
    #[serde(default = "d_noise")]
    pub noisy_background_cores: f64,
    pub lifecycle: Option<Lifecycle>,
    pub join: Option<Join>,
    pub players: Option<Players>,
    pub explore: Option<Explore>,
    pub pregen: Option<Pregen>,
    pub kernel: Option<Kernel>,
    pub correctness: Option<Correctness>,
    pub realistic: Option<Realistic>,
}

/// Persona-driven survival workload (docs/benchmarks.md "Realistic"): N bots with a weighted
/// persona mix per run, fresh world, warm-up, measurement window.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Realistic {
    pub counts: Vec<usize>,
    /// Server view distance = simulation distance = bots' requested view distance.
    pub view_distances: Vec<u32>,
    #[serde(default = "d_real_warm")]
    pub warmup_s: u64,
    #[serde(default = "d_real_window")]
    pub window_s: u64,
    #[serde(default = "d_real_stagger")]
    pub stagger_ms: u64,
    #[serde(default = "d_sample5")]
    pub sample_every_s: u64,
    /// Persona weights (explorer, miner, builder, fighter, redstoner, chatter, afk, churn).
    pub weights: std::collections::BTreeMap<String, f64>,
    /// A side stops at the next larger count once every repetition of a count had a mean TPS
    /// below this (or lost more than half of its bots).
    #[serde(default = "d_degrade")]
    pub degrade_tps: f64,
    /// Features removed from both sides for comparability (e.g. a persona mcrs cannot play).
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Extra single configurations run after the grid (e.g. one view-32 run).
    #[serde(default)]
    pub extra_runs: Vec<ExtraRun>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtraRun {
    pub view_distance: u32,
    pub count: usize,
    #[serde(default = "d_one")]
    pub repeats: usize,
}

/// Startup (fresh + existing world), idle tick metrics, save-all flush and stop timing.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    #[serde(default = "d_settle")]
    pub settle_s: u64,
    #[serde(default = "d_window")]
    pub idle_window_s: u64,
}

/// One bot joins a fresh world per view distance (cold), then a second bot joins (warm).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Join {
    pub view_distances: Vec<u32>,
    #[serde(default = "d_join_timeout")]
    pub timeout_s: u64,
    #[serde(default = "d_settle")]
    pub settle_s: u64,
}

/// N walking bots; tick and resource metrics over a fixed window.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Players {
    pub counts: Vec<usize>,
    #[serde(default = "d_window")]
    pub window_s: u64,
    #[serde(default = "d_warm")]
    pub warmup_s: u64,
    #[serde(default = "d_players_view")]
    pub view_distance: u32,
    /// Blocks per tick (0.5 = 10 blocks/s, roughly creative flight).
    #[serde(default = "d_speed")]
    pub speed: f64,
    #[serde(default = "d_stagger")]
    pub stagger_ms: u64,
    #[serde(default = "d_fly_y")]
    pub fly_y: f64,
    /// Send one position every N client ticks (see docs/benchmarks.md: mcrs kicks clients that
    /// land two positions in one server tick, so 1 is not usable against mcrs yet).
    #[serde(default = "d_move_every")]
    pub move_interval_ticks: u32,
}

/// A bot visits a fixed spiral of waypoints; every chunk of each view must arrive.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Explore {
    pub targets: Vec<usize>,
    #[serde(default = "d_players_view")]
    pub view_distance: u32,
    #[serde(default = "d_step")]
    pub step: f64,
    #[serde(default = "d_fly_y")]
    pub fly_y: f64,
    #[serde(default = "d_wp_timeout")]
    pub waypoint_timeout_s: u64,
    #[serde(default = "d_move_every")]
    pub move_interval_ticks: u32,
    /// Spiral centre in chunk coordinates, far from spawn so neither server has pre-generated it.
    #[serde(default = "d_origin")]
    pub origin: [i32; 2],
}

/// mcrs `mcrs:pregen/start` (no vanilla equivalent).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pregen {
    pub targets: Vec<usize>,
    pub threads: Vec<usize>,
    #[serde(default = "d_pregen_timeout")]
    pub timeout_s: u64,
}

/// Stage-equivalent generation kernel (vanilla GenBench vs mc-worldgen).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kernel {
    pub chunks: Vec<usize>,
    pub threads: Vec<usize>,
    #[serde(default = "d_one")]
    pub warmups: usize,
    /// Skip (chunks, threads) combinations whose chunk count exceeds this at 1 thread.
    pub max_single_thread_chunks: Option<usize>,
}

/// mcrs pregen output vs vanilla kernel dump, compared with mc-worldgen-diff.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Correctness {
    pub radius: i32,
}

fn d_seed() -> String {
    "12345".into()
}
fn d_repeats() -> usize {
    3
}
fn d_java_args() -> Vec<String> {
    vec!["-Xmx4G".into()]
}
fn d_impls() -> Vec<Impl> {
    vec![Impl::Java, Impl::Rust]
}
fn d_view() -> u32 {
    10
}
fn d_sim() -> u32 {
    10
}
fn d_port() -> u16 {
    25680
}
fn d_mgmt_port() -> u16 {
    25681
}
fn d_startup_timeout() -> u64 {
    600
}
fn d_noise() -> f64 {
    2.0
}
fn d_settle() -> u64 {
    10
}
fn d_window() -> u64 {
    60
}
fn d_join_timeout() -> u64 {
    600
}
fn d_warm() -> u64 {
    10
}
fn d_players_view() -> u32 {
    8
}
fn d_speed() -> f64 {
    0.5
}
fn d_stagger() -> u64 {
    200
}
fn d_fly_y() -> f64 {
    300.0
}
fn d_step() -> f64 {
    // ≤ 5 blocks per packet keeps even 3 packets bunched into one server tick under vanilla's
    // "moved too quickly" limit (squared distance from the tick start > 100 per packet).
    5.0
}
fn d_move_every() -> u32 {
    // 2 Hz: mcrs kicks a client when two positions land in one server tick (vanilla resets that
    // guard on client_tick_end), which a tick longer than the move interval triggers.
    10
}
fn d_wp_timeout() -> u64 {
    300
}
fn d_pregen_timeout() -> u64 {
    3600
}
fn d_origin() -> [i32; 2] {
    [500, 500]
}
fn d_real_warm() -> u64 {
    45
}
fn d_real_window() -> u64 {
    90
}
fn d_real_stagger() -> u64 {
    250
}
fn d_sample5() -> u64 {
    5
}
fn d_degrade() -> f64 {
    15.0
}
fn d_one() -> usize {
    1
}

pub fn load(path: &std::path::Path) -> anyhow::Result<Scenario> {
    let s = std::fs::read_to_string(path)?;
    let sc: Scenario = toml::from_str(&s).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    if sc.repeats == 0 {
        anyhow::bail!("repeats must be ≥ 1");
    }
    Ok(sc)
}

/// Square spiral of waypoints spaced `step_chunks` apart around (0,0), cut at the shortest prefix
/// whose union of views (radius `r`) holds at least `target` chunks. Returns (waypoints, union size).
pub fn explore_waypoints(target: usize, r: i32, step_chunks: i32) -> (Vec<(i32, i32)>, usize) {
    let mut seen = std::collections::HashSet::new();
    let mut pts = Vec::new();
    let mut i: u64 = 0;
    while seen.len() < target {
        let (x, z) = spiral(i);
        let p = (x * step_chunks, z * step_chunks);
        pts.push(p);
        for c in crate::bot::view_chunks(p.0, p.1, r, true) {
            seen.insert(c);
        }
        i += 1;
    }
    (pts, seen.len())
}

/// Square spiral index → offset (0 = centre, then ring by ring).
pub fn spiral(i: u64) -> (i32, i32) {
    if i == 0 {
        return (0, 0);
    }
    let mut k = ((((i as f64).sqrt()) + 1.0) / 2.0).floor() as i64;
    if ((2 * k + 1) * (2 * k + 1)) as u64 <= i {
        k += 1;
    }
    let start = ((2 * k - 1) * (2 * k - 1)) as u64;
    let off = (i - start) as i64;
    let side = 2 * k;
    let (x, z) = match off / side {
        0 => (k, -k + 1 + off),
        1 => (k - 1 - (off - side), k),
        2 => (-k, k - 1 - (off - 2 * side)),
        _ => (-k + 1 + (off - 3 * side), -k),
    };
    (x as i32, z as i32)
}

/// Smallest pregen radius whose square (2r+1)² holds at least `target` chunks.
pub fn pregen_radius(target: usize) -> i64 {
    let mut r = 0i64;
    while ((2 * r + 1) * (2 * r + 1)) < target as i64 {
        r += 1;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spiral_is_a_bijection_on_rings() {
        let mut seen = std::collections::HashSet::new();
        for i in 0..81 {
            let p = spiral(i);
            assert!(p.0.abs() <= 4 && p.1.abs() <= 4);
            assert!(seen.insert(p));
        }
    }

    #[test]
    fn radius_for_targets() {
        assert_eq!(pregen_radius(1000), 16); // 33² = 1089
        assert_eq!(pregen_radius(10_000), 50); // 101² = 10201
        assert_eq!(pregen_radius(100_000), 158); // 317² = 100489
    }

    #[test]
    fn waypoints_reach_target() {
        let (pts, n) = explore_waypoints(1000, 8, 8);
        assert!(n >= 1000);
        assert!(pts.len() > 1);
        assert_eq!(pts[0], (0, 0));
    }

    #[test]
    fn example_scenarios_parse() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench");
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().and_then(|x| x.to_str()) == Some("toml") {
                load(&p).unwrap();
            }
        }
    }
}
