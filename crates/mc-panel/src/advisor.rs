//! Performance advisor (feature D, docs/features/D-performance-advisor.md): rule-based
//! bottleneck detection and recommendations from what the panel can measure honestly —
//! `/proc` (process + host CPU incl. steal, memory, disk), the stored metric history, and on
//! mcrs instances `mcrs:perf/report` (tick phases, slow ticks, entity/chunk hotspots, generation
//! pipeline). Read-only: it explains and recommends; it never changes settings.
//!
//! `analyze` is a pure function of [`Inputs`] (unit-tested below); `collect` gathers them.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::app::App;
use crate::instance::{Instance, Kind, Status};

/// Everything the rules look at.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub kind: Option<Kind>,
    pub running: bool,
    /// `mcrs:perf/report` (mcrs only); `None` on Java or when the call failed.
    pub perf: Option<Value>,
    /// Why `perf` is missing (shown to the user).
    pub perf_error: Option<String>,
    /// Latest panel sample of the instance (`cpu_pct`, `rss_bytes`, `disk_free_bytes`, `tps`, ...).
    pub sample: Value,
    /// Raw samples of the last ~15 minutes: (unix seconds, sample).
    pub history: Vec<(i64, Value)>,
    pub host: HostCpu,
    pub mem_total_bytes: u64,
    pub mem_available_bytes: u64,
    pub disk_total_bytes: Option<u64>,
    pub cores: usize,
    /// Memory limit of the instance (cgroup limit, else Java -Xmx), bytes.
    pub mem_limit_bytes: Option<u64>,
    pub mem_limit_source: &'static str,
    /// Java: last `tick query` result (tps, mspt avg, p95).
    pub java_tick: Option<(Option<f64>, Option<f64>, Option<f64>)>,
    /// World spawn (x, z) from level.dat, for pre-generation proposals.
    pub spawn: Option<(i32, i32)>,
}

/// Host CPU split over a short window (percent of all cores).
#[derive(Clone, Copy, Debug, Default)]
pub struct HostCpu {
    pub measured: bool,
    pub busy_pct: f64,
    pub steal_pct: f64,
    pub iowait_pct: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Sev {
    Info,
    Warning,
    Critical,
}

impl Sev {
    fn s(self) -> &'static str {
        match self {
            Sev::Info => "info",
            Sev::Warning => "warning",
            Sev::Critical => "critical",
        }
    }
}

struct Out {
    bottlenecks: Vec<(Sev, Value)>,
    recs: Vec<(Sev, Value)>,
}

impl Out {
    fn bottleneck(&mut self, sev: Sev, area: &str, title: String, evidence: Vec<String>) {
        self.bottlenecks.push((sev, json!({"severity": sev.s(), "area": area, "title": title, "evidence": evidence})));
    }
    #[allow(clippy::too_many_arguments)]
    fn rec(&mut self, sev: Sev, id: &str, area: &str, title: String, why: String, effect: String, change: Option<Value>) {
        self.recs.push((
            sev,
            json!({"severity": sev.s(), "id": id, "area": area, "title": title, "explanation": why, "expected_effect": effect, "change": change}),
        ));
    }
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}
fn mib(b: f64) -> String {
    if b >= 1024.0 * 1024.0 * 1024.0 { format!("{:.1} GiB", b / 1073741824.0) } else { format!("{:.0} MiB", b / 1048576.0) }
}

/// Largest distance d' ≤ d whose square area ((2d'+1)²) is at most `frac` of today's.
pub fn distance_for_fraction(d: i64, frac: f64, min: i64) -> i64 {
    let area = ((2 * d + 1) as f64).powi(2) * frac.clamp(0.0, 1.0);
    let nd = ((area.sqrt() - 1.0) / 2.0).floor() as i64;
    nd.clamp(min, d)
}

fn area_ratio(from: i64, to: i64) -> f64 {
    ((2 * to + 1) as f64 / (2 * from + 1) as f64).powi(2)
}

/// Least-squares slope (units per second) of (t, y) points.
pub fn slope(points: &[(f64, f64)]) -> Option<f64> {
    if points.len() < 6 {
        return None;
    }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if sxx <= 0.0 {
        return None;
    }
    Some(points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx)
}

/// Phase key → ms (1-minute average) from a perf report.
fn phase_ms(perf: &Value, key: &str) -> f64 {
    perf["tick"]["phases"].as_array().and_then(|a| a.iter().find(|p| p["key"] == key)).and_then(|p| p["avg_ms_1m"].as_f64()).unwrap_or(0.0)
}

const TICK_BUDGET_MS: f64 = 50.0;

pub fn analyze(inp: &Inputs) -> Value {
    let mut o = Out { bottlenecks: Vec::new(), recs: Vec::new() };
    let mut unavailable: Vec<String> = Vec::new();
    let s = &inp.sample;
    let is_java = inp.kind == Some(Kind::Java);
    let perf = inp.perf.as_ref();

    if !inp.running {
        return json!({
            "status": "stopped", "bottlenecks": [], "recommendations": [],
            "unavailable": ["the server is not running: live measurements need a running instance"],
            "summary": "The server is not running.",
        });
    }

    // ---------------- tick health ----------------
    let (mspt, tps, mspt_p95) = match perf {
        Some(p) => (f(&p["tick"]["mspt"]["avg_1m"]), f(&p["tps"]), f(&p["mspt"]["p95"])),
        None => match inp.java_tick {
            Some((t, m, p95)) => (m, t, p95),
            None => (f(&s["mspt_avg"]), f(&s["tps"]), f(&s["mspt_p95"])),
        },
    };
    if let Some(m) = mspt {
        let mut ev = vec![format!("average tick time {m:.1} ms (budget {TICK_BUDGET_MS:.0} ms)")];
        if let Some(t) = tps {
            ev.push(format!("TPS {t:.2}"));
        }
        if let Some(p) = mspt_p95 {
            ev.push(format!("95th percentile {p:.1} ms"));
        }
        if m > TICK_BUDGET_MS {
            o.bottleneck(Sev::Critical, "tick", "The server cannot keep up: ticks take longer than 50 ms".into(), ev);
        } else if m > 0.8 * TICK_BUDGET_MS || mspt_p95.is_some_and(|p| p > TICK_BUDGET_MS) {
            o.bottleneck(Sev::Warning, "tick", "Tick time is close to the 50 ms budget (lag spikes likely)".into(), ev);
        }
    } else {
        unavailable.push("tick timing (no mcrs:perf/report and no tick query result yet)".into());
    }

    // ---------------- CPU ----------------
    let proc_cpu = f(&s["cpu_pct"]);
    if inp.host.measured {
        let h = inp.host;
        if h.steal_pct >= 10.0 {
            o.bottleneck(
                if h.steal_pct >= 25.0 { Sev::Critical } else { Sev::Warning },
                "cpu",
                format!("CPU steal time {:.0} %: the hypervisor gives this VPS less CPU than it asks for", h.steal_pct),
                vec![format!("steal {:.1} % of all cores, host busy {:.1} %", h.steal_pct, h.busy_pct)],
            );
            o.rec(
                Sev::Warning,
                "cpu-steal",
                "cpu",
                "Move to a host / plan with dedicated CPU".into(),
                "Steal time is CPU time other tenants of the physical machine take away from this VM. No server setting can recover it."
                    .into(),
                format!("Up to {:.0} % more CPU time for the tick thread.", h.steal_pct),
                None,
            );
        }
        if h.busy_pct >= 90.0 {
            o.bottleneck(
                Sev::Critical,
                "cpu",
                format!("Host CPU saturated ({:.0} % busy)", h.busy_pct),
                vec![format!("{} cores, busy {:.1} %", inp.cores, h.busy_pct)],
            );
        }
        if h.iowait_pct >= 20.0 {
            o.bottleneck(
                Sev::Warning,
                "disk",
                format!("Host spends {:.0} % of CPU time waiting for disk I/O", h.iowait_pct),
                vec![format!("iowait {:.1} %", h.iowait_pct)],
            );
        }
    } else {
        unavailable.push("host CPU split (steal/iowait): /proc/stat not readable".into());
    }
    // a single tick thread at ~100 % of one core while ticks are slow = tick-thread bound
    if let (Some(c), Some(m)) = (proc_cpu, mspt)
        && m > 0.8 * TICK_BUDGET_MS
    {
        let per_core = 100.0;
        if c >= 0.85 * per_core && c < 1.5 * per_core {
            o.bottleneck(
                Sev::Warning,
                "cpu",
                "The tick thread is CPU-bound (one core fully used)".into(),
                vec![format!("process CPU {c:.0} % (100 % = one core) with {m:.1} ms ticks")],
            );
        }
    }

    // ---------------- memory ----------------
    let rss = f(&s["rss_bytes"]);
    if let (Some(r), Some(lim)) = (rss, inp.mem_limit_bytes) {
        let frac = r / lim as f64;
        if frac >= 0.7 {
            o.bottleneck(
                if frac >= 0.9 { Sev::Critical } else { Sev::Warning },
                "memory",
                format!("Memory use is at {:.0} % of the limit", frac * 100.0),
                vec![format!("RSS {} of {} ({})", mib(r), mib(lim as f64), inp.mem_limit_source)],
            );
        }
    }
    if inp.mem_total_bytes > 0 && (inp.mem_available_bytes as f64) < 0.1 * inp.mem_total_bytes as f64 {
        o.bottleneck(
            Sev::Critical,
            "memory",
            "Host is almost out of memory".into(),
            vec![format!("{} available of {}", mib(inp.mem_available_bytes as f64), mib(inp.mem_total_bytes as f64))],
        );
    }
    let rss_pts: Vec<(f64, f64)> = inp.history.iter().filter_map(|(t, v)| Some((*t as f64, v["rss_bytes"].as_f64()?))).collect();
    if let (Some(k), Some(first), Some(last)) = (slope(&rss_pts), rss_pts.first(), rss_pts.last()) {
        let per_min = k * 60.0;
        let span_min = (last.0 - first.0) / 60.0;
        if span_min >= 5.0 && per_min > 8.0 * 1048576.0 && last.1 > first.1 * 1.1 {
            let mut ev = vec![format!("RSS {} → {} over {span_min:.0} min ({}/min)", mib(first.1), mib(last.1), mib(per_min))];
            if let Some(lim) = inp.mem_limit_bytes {
                let left = lim as f64 - last.1;
                if left > 0.0 {
                    ev.push(format!("at this rate the limit is reached in ~{:.0} min", left / per_min));
                }
            }
            o.bottleneck(Sev::Warning, "memory", "Memory use keeps growing".into(), ev);
        }
    }

    // ---------------- disk ----------------
    if let Some(free) = f(&s["disk_free_bytes"]) {
        let total = inp.disk_total_bytes.unwrap_or(0) as f64;
        if free < 2.0 * 1073741824.0 || (total > 0.0 && free < 0.05 * total) {
            o.bottleneck(
                Sev::Critical,
                "disk",
                format!("Only {} free on the instance's disk", mib(free)),
                vec!["saves and backups fail when the disk is full".into()],
            );
        } else if free < 10.0 * 1073741824.0 || (total > 0.0 && free < 0.1 * total) {
            o.bottleneck(Sev::Warning, "disk", format!("Low free disk space ({})", mib(free)), vec![]);
        }
    }

    // ---------------- mcrs-only rules ----------------
    if let Some(p) = perf {
        mcrs_rules(inp, p, mspt.unwrap_or(0.0), &mut o);
    } else if is_java {
        unavailable.extend(
            [
                "tick phase breakdown (the official server does not expose it; use /debug start or a profiler such as spark)",
                "entity / block-entity counts and hotspots",
                "loaded chunks per player and chunk-generation queue",
                "server-side network traffic (host-wide rates only)",
                "slow-tick analysis",
            ]
            .map(String::from),
        );
    } else {
        unavailable.push(format!("mcrs:perf/report: {}", inp.perf_error.clone().unwrap_or_else(|| "not available".into())));
    }

    o.bottlenecks.sort_by_key(|a| std::cmp::Reverse(a.0));
    o.recs.sort_by_key(|a| std::cmp::Reverse(a.0));
    let worst = o.bottlenecks.first().map(|b| b.0);
    let summary = match (worst, o.bottlenecks.first()) {
        (Some(Sev::Critical), Some(b)) => format!("Critical: {}", b.1["title"].as_str().unwrap_or("")),
        (Some(Sev::Warning), Some(b)) => format!("Warning: {}", b.1["title"].as_str().unwrap_or("")),
        _ => "No bottleneck detected with the available measurements.".into(),
    };
    json!({
        "status": if worst == Some(Sev::Critical) { "critical" } else if worst == Some(Sev::Warning) { "warning" } else { "ok" },
        "summary": summary,
        "bottlenecks": o.bottlenecks.into_iter().map(|b| b.1).collect::<Vec<_>>(),
        "recommendations": o.recs.into_iter().map(|r| r.1).collect::<Vec<_>>(),
        "unavailable": unavailable,
    })
}

fn mcrs_rules(inp: &Inputs, p: &Value, mspt: f64, o: &mut Out) {
    let cfg = &p["config"];
    let view = cfg["view_distance"].as_i64().unwrap_or(10);
    let sim = cfg["simulation_distance"].as_i64().unwrap_or(10);
    let players = p["players_online"].as_u64().unwrap_or(0);
    let overloaded = mspt > 0.8 * TICK_BUDGET_MS;
    let excess = (mspt - 0.7 * TICK_BUDGET_MS).max(0.0); // target: 35 ms, leaves headroom

    // dominant phase over the last minute
    let mut phases: Vec<(String, String, f64)> = p["tick"]["phases"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| {
                    (
                        x["key"].as_str().unwrap_or("").to_string(),
                        x["label"].as_str().unwrap_or("").to_string(),
                        x["avg_ms_1m"].as_f64().unwrap_or(0.0),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    phases.sort_by(|a, b| b.2.total_cmp(&a.2));
    if overloaded && let Some((k, label, v)) = phases.first() {
        o.bottleneck(
            Sev::Warning,
            "tick",
            format!("Most tick time goes to: {label}"),
            phases
                .iter()
                .take(4)
                .filter(|x| x.2 > 0.0)
                .map(|x| format!("{}: {:.1} ms", x.0, x.2))
                .chain([format!("dominant phase `{k}` = {v:.1} ms of {mspt:.1} ms")])
                .collect(),
        );
    }

    // ---- slow-tick analysis: what dominated the worst recent ticks ----
    let worst = p["tick"]["slow_ticks"]["worst_15m"].as_array().cloned().unwrap_or_default();
    if !worst.is_empty() {
        // weight by the time each phase cost in those ticks (a count would make ties arbitrary)
        let mut by: std::collections::BTreeMap<String, f64> = Default::default();
        for w in &worst {
            *by.entry(w["dominant"].as_str().unwrap_or("?").to_string()).or_default() += w["dominant_ms"].as_f64().unwrap_or(0.0);
        }
        let total = p["tick"]["slow_ticks"]["total"].as_u64().unwrap_or(0);
        let ev: Vec<String> = worst
            .iter()
            .take(3)
            .map(|w| {
                format!(
                    "tick {}: {:.0} ms, {:.0} % in {}",
                    w["tick"],
                    w["total_ms"].as_f64().unwrap_or(0.0),
                    w["dominant_share"].as_f64().unwrap_or(0.0) * 100.0,
                    w["dominant"].as_str().unwrap_or("?")
                )
            })
            .collect();
        let main = by.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|x| x.0.clone()).unwrap_or_default();
        o.bottleneck(
            if p["tick"]["slow_ticks"]["last_1m"].as_u64().unwrap_or(0) > 20 { Sev::Warning } else { Sev::Info },
            "tick",
            format!("{total} slow ticks (> 50 ms) since start; the worst were mostly in `{main}`"),
            ev,
        );
        if main == "autosave" {
            o.rec(
                Sev::Info,
                "autosave-spikes",
                "disk",
                "Autosave causes the worst lag spikes".into(),
                "The slowest recent ticks were dominated by saving. Saves are serialized on worker threads, but the tick still collects every dirty chunk.".into(),
                "Faster storage (SSD/NVMe) or more io-threads (mcrs.toml [threads] io-threads) shortens these spikes.".into(),
                Some(json!({"file": "mcrs.toml", "key": "threads.io-threads", "current": cfg["threads"]["io_threads"], "proposed": (cfg["threads"]["io_threads"].as_i64().unwrap_or(2) * 2).min(8)})),
            );
        }
    }

    // ---- entities ----
    let ent_ms = phase_ms(p, "entities");
    let hot = p["entities"]["hotspots"].as_array().cloned().unwrap_or_default();
    let total_entities = p["entities"]["total"].as_u64().unwrap_or(0);
    if let Some(h) = hot.first() {
        let n = h["count"].as_u64().unwrap_or(0);
        let top = h["top_types"][0]["type"].as_str().unwrap_or("?").trim_start_matches("minecraft:").to_string();
        let top_n = h["top_types"][0]["count"].as_u64().unwrap_or(0);
        if n >= 100 || (n >= 40 && ent_ms > 10.0) {
            let profiled = p["tick"]["entity_profile"]["by_chunk"]
                .as_array()
                .and_then(|a| a.iter().find(|c| c["chunk_x"] == h["chunk_x"] && c["chunk_z"] == h["chunk_z"]))
                .and_then(|c| c["avg_ms"].as_f64());
            let mut ev = vec![format!(
                "{n} entities in chunk ({}, {}) of {} — {top_n} × {top}",
                h["chunk_x"],
                h["chunk_z"],
                h["dimension"].as_str().unwrap_or("")
            )];
            if let Some(ms) = profiled {
                ev.push(format!("they cost {ms:.1} ms per tick (measured)"));
            }
            ev.push(format!("{total_entities} entities in total; entity ticking {ent_ms:.1} ms per tick"));
            o.bottleneck(
                if ent_ms > 20.0 { Sev::Critical } else { Sev::Warning },
                "entities",
                format!("Entity hotspot at x={} z={} ({n} entities)", h["block_x"], h["block_z"]),
                ev,
            );
            o.rec(
                Sev::Warning,
                "entity-hotspot",
                "entities",
                format!("Check the {top} farm / mob pile at x={} z={} ({})", h["block_x"], h["block_z"], h["dimension"].as_str().unwrap_or("")),
                format!("{n} entities in one chunk usually means an animal/mob farm or an item pile. Each entity ticks every tick (AI, collisions with every neighbour)."),
                match profiled {
                    Some(ms) => format!("Reducing it to ~20 entities saves about {:.1} ms per tick.", ms * (1.0 - 20.0 / n.max(1) as f64)),
                    None => "Fewer entities in the chunk reduce entity tick time roughly in proportion (collisions grow faster than linearly).".into(),
                },
                Some(json!({"action": "inspect", "dimension": h["dimension"], "x": h["block_x"], "z": h["block_z"]})),
            );
        }
    }
    if let Some(t) = p["tick"]["entity_profile"]["by_type"].as_array().and_then(|a| a.first())
        && ent_ms > 15.0
    {
        o.bottleneck(
            Sev::Info,
            "entities",
            format!("Most expensive entity type: {}", t["type"].as_str().unwrap_or("?")),
            vec![format!(
                "{:.0} % of entity tick time, ~{} entities, {:.1} µs each",
                t["share"].as_f64().unwrap_or(0.0) * 100.0,
                t["avg_count"],
                t["us_per_entity"].as_f64().unwrap_or(0.0)
            )],
        );
    }

    // ---- simulation distance (entities, random ticks, spawning scale with the ticking area) ----
    let sim_cost =
        ent_ms + phase_ms(p, "chunk_ticks") + phase_ms(p, "block_ticks") + phase_ms(p, "fluid_ticks") + phase_ms(p, "block_entities");
    if overloaded && sim > 4 && sim_cost > 0.3 * mspt {
        let frac = (1.0 - excess / sim_cost).clamp(0.25, 0.95);
        let to = distance_for_fraction(sim, frac, 4).min(sim - 1);
        let r = area_ratio(sim, to);
        o.rec(
            Sev::Warning,
            "simulation-distance",
            "tick",
            format!("Lower simulation-distance from {sim} to {to}"),
            format!("{sim_cost:.1} ms of the {mspt:.1} ms tick is world simulation (entities, random ticks, spawning, block/fluid ticks, block entities) for {players} player(s); it scales with the ticked area around each player."),
            format!("Ticked area −{:.0} % → about −{:.1} ms per tick (players still see the full view distance).", (1.0 - r) * 100.0, sim_cost * (1.0 - r)),
            Some(json!({"file": "server.properties", "key": "simulation-distance", "current": sim, "proposed": to, "live": true})),
        );
    }

    // ---- view distance (chunk loading/sending/tracking/light scale with the view area) ----
    let view_cost =
        phase_ms(p, "send_chunks") + phase_ms(p, "tracking") + phase_ms(p, "chunk_pipeline") + phase_ms(p, "light") + phase_ms(p, "unload");
    let loaded: u64 = p["chunks"]["loaded"].as_object().map(|m| m.values().filter_map(Value::as_u64).sum()).unwrap_or(0);
    if overloaded && view > 6 && view_cost > 0.3 * mspt {
        let frac = (1.0 - excess / view_cost).clamp(0.25, 0.95);
        let to = distance_for_fraction(view, frac, 6).min(view - 1);
        let r = area_ratio(view, to);
        o.rec(
            Sev::Warning,
            "view-distance",
            "chunks",
            format!("Lower view-distance from {view} to {to} for {players} player(s)"),
            format!("{view_cost:.1} ms per tick goes to chunk loading, light, sending and tracking; {loaded} chunks are loaded. The work scales with each player's view area."),
            format!("Loaded/sent chunks per player −{:.0} % (≈ {} fewer loaded chunks) → about −{:.1} ms per tick and less RAM and bandwidth.", (1.0 - r) * 100.0, (loaded as f64 * (1.0 - r)) as u64, view_cost * (1.0 - r)),
            Some(json!({"file": "server.properties", "key": "view-distance", "current": view, "proposed": to, "live": true})),
        );
    }

    // ---- chunk generation ----
    let in_flight: u64 = p["chunk_gen"]["in_flight"].as_object().map(|m| m.values().filter_map(Value::as_u64).sum()).unwrap_or(0);
    let rate = p["chunk_gen"]["per_second"].as_f64().unwrap_or(0.0);
    let waiting: u64 =
        p["chunks"]["per_player"].as_array().map(|a| a.iter().filter_map(|x| x["chunks_waiting_to_send"].as_u64()).sum()).unwrap_or(0);
    let pregen_running = p["chunk_gen"]["pregen_tasks"].as_array().is_some_and(|a| a.iter().any(|t| t["state"] == "running"));
    let gen_hist: Vec<f64> = inp.history.iter().filter_map(|(_, v)| v["chunk_gen_per_sec"].as_f64()).collect();
    let gen_busy_samples = gen_hist.iter().filter(|r| **r > 1.0).count();
    // `in_flight` alone is not activity: the ring of partly generated chunks around the loaded
    // area stays in the pipeline permanently, so generation must actually be running
    if !pregen_running && players > 0 && rate > 5.0 && (in_flight >= 200 || gen_busy_samples * 2 > gen_hist.len().max(1)) {
        let gen_threads = cfg["threads"]["chunk_gen_threads_effective"].as_u64().unwrap_or(1);
        let mut ev = vec![format!("{in_flight} chunks queued in the generation/loading pipeline, {rate:.0} chunks/s")];
        if waiting > 0 {
            ev.push(format!("{waiting} chunks waiting to be sent to players"));
        }
        ev.push(format!("{gen_threads} generation worker thread(s) on {} cores", inp.cores));
        o.bottleneck(
            if in_flight > 1000 { Sev::Warning } else { Sev::Info },
            "chunk_generation",
            "Players are exploring new terrain faster than it is generated".into(),
            ev,
        );
        // radius: the farthest player from spawn + their view distance, rounded up
        let (sx, sz) = inp.spawn.unwrap_or((0, 0));
        let far = p["chunks"]["per_player"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|x| x["dimension"] == "minecraft:overworld")
                    .filter_map(|x| {
                        Some(((x["chunk_x"].as_i64()? - (sx as i64 >> 4)).abs()).max((x["chunk_z"].as_i64()? - (sz as i64 >> 4)).abs()))
                    })
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let max_r = cfg["max_pregen_radius"].as_i64().unwrap_or(4000);
        let radius = ((far + view + 16 + 15) / 16 * 16).clamp(32, max_r);
        let chunks = (2 * radius + 1).pow(2);
        let eta = if rate > 1.0 {
            format!(" (≈ {:.0} min at the current {rate:.0} chunks/s)", chunks as f64 / rate / 60.0)
        } else {
            String::new()
        };
        // the pregen centre is in chunk coordinates (mcrs:pregen/start)
        o.rec(
            Sev::Warning,
            "pregen",
            "chunk_generation",
            format!("Pre-generate a radius of {radius} chunks around spawn"),
            "Generating terrain while players explore competes with the game for CPU and makes chunks arrive late. Pre-generation does it ahead of time (best while nobody is online).".into(),
            format!("{chunks} chunks generated once{eta}; afterwards exploring inside the radius only loads chunks from disk (much cheaper than generating)."),
            Some(json!({"action": "pregen", "dimension": "minecraft:overworld", "center_x": sx >> 4, "center_z": sz >> 4, "radius_chunks": radius})),
        );
        let cores = inp.cores as u64;
        if gen_threads + 1 < cores && (inp.host.busy_pct < 70.0 || !inp.host.measured) {
            let to = (cores - 1).max(gen_threads + 1);
            o.rec(
                Sev::Info,
                "gen-threads",
                "chunk_generation",
                format!("Raise chunk-gen-threads from {gen_threads} to {to}"),
                format!("Generation runs on {gen_threads} worker thread(s) while the host has {cores} cores and spare CPU."),
                format!("Up to ×{:.1} generation throughput (scales with physical cores; needs a restart).", to as f64 / gen_threads.max(1) as f64),
                Some(json!({"file": "mcrs.toml", "key": "threads.chunk-gen-threads", "current": cfg["threads"]["chunk_gen_threads"], "proposed": to, "live": false})),
            );
        }
    }

    // ---- slow clients / network ----
    for pl in p["chunks"]["per_player"].as_array().into_iter().flatten() {
        let q = pl["outbound_queued_bytes"].as_u64().unwrap_or(0);
        if q > 4 << 20 {
            o.bottleneck(
                Sev::Warning,
                "network",
                format!("{} cannot download fast enough", pl["name"].as_str().unwrap_or("?")),
                vec![format!("{} queued for this client (kicked at 64 MiB), ping {} ms", mib(q as f64), pl["ping_ms"])],
            );
        }
    }
    let threshold = cfg["network_compression_threshold"].as_i64().unwrap_or(256);
    let out_bps = p["network"]["bytes_out_per_sec"].as_f64().unwrap_or(0.0);
    if threshold < 0 && out_bps > 1.0e6 {
        o.rec(
            Sev::Info,
            "compression",
            "network",
            "Enable network compression (network-compression-threshold=256)".into(),
            format!("Compression is off and the server sends {}/s.", mib(out_bps)),
            "Chunk data compresses ~3-5×: much less bandwidth for a little CPU on the network threads (not the tick thread). Needs a restart.".into(),
            Some(json!({"file": "server.properties", "key": "network-compression-threshold", "current": threshold, "proposed": 256, "live": false})),
        );
    } else if (0..64).contains(&threshold) && inp.host.busy_pct > 80.0 {
        o.rec(
            Sev::Info,
            "compression",
            "network",
            format!("Raise network-compression-threshold from {threshold} to 256"),
            "Packets smaller than the threshold are sent uncompressed; a very low threshold compresses many tiny packets for almost no gain while the CPU is busy.".into(),
            "Less CPU on the network threads, slightly more bandwidth. Needs a restart.".into(),
            Some(json!({"file": "server.properties", "key": "network-compression-threshold", "current": threshold, "proposed": 256, "live": false})),
        );
    }

    // ---- idle server ----
    let pause = cfg["pause_when_empty_seconds"].as_i64().unwrap_or(60);
    if players == 0 && pause <= 0 && f(&inp.sample["cpu_pct"]).is_some_and(|c| c > 3.0) {
        o.rec(
            Sev::Info,
            "pause-when-empty",
            "cpu",
            "Enable pause-when-empty (pause-when-empty-seconds=60)".into(),
            format!("Nobody is online but the server keeps ticking ({:.0} % CPU).", f(&inp.sample["cpu_pct"]).unwrap_or(0.0)),
            "The world stops ticking 60 s after the last player leaves: ~0 % CPU while empty (vanilla behaviour, applied live).".into(),
            Some(json!({"file": "server.properties", "key": "pause-when-empty-seconds", "current": pause, "proposed": 60, "live": true})),
        );
    }

    // ---- disk backlog ----
    let pending = p["io"]["pending_chunk_saves"].as_u64().unwrap_or(0) + p["io"]["pending_entity_saves"].as_u64().unwrap_or(0);
    if pending > 2000 {
        o.bottleneck(
            Sev::Warning,
            "disk",
            format!("{pending} chunk saves are waiting to be written"),
            vec![format!("io-threads = {}", cfg["threads"]["io_threads"])],
        );
    }

    // ---- block entities ----
    if let Some(h) = p["block_entities"]["hotspots"].as_array().and_then(|a| a.first())
        && phase_ms(p, "block_entities") > 5.0
    {
        o.bottleneck(
            Sev::Info,
            "block_entities",
            format!("Block-entity hotspot at x={} z={} ({} block entities)", h["block_x"], h["block_z"], h["count"]),
            vec![format!(
                "block entities {:.1} ms per tick; most common there: {}",
                phase_ms(p, "block_entities"),
                h["top_types"][0]["type"].as_str().unwrap_or("?")
            )],
        );
    }
}

/// Markdown version of a full advisor result (downloadable report).
pub fn markdown(name: &str, at: &str, a: &Value, perf: Option<&Value>, sample: &Value) -> String {
    let mut m = format!(
        "# Performance report — {name}\n\nGenerated {at} by mcrs-panel.\n\n**Status:** {} — {}\n\n",
        a["status"].as_str().unwrap_or("?"),
        a["summary"].as_str().unwrap_or("")
    );
    m += "## Bottlenecks\n\n";
    let b = a["bottlenecks"].as_array().cloned().unwrap_or_default();
    if b.is_empty() {
        m += "None detected.\n\n";
    }
    for x in &b {
        m += &format!(
            "- **[{}] {}** ({})\n",
            x["severity"].as_str().unwrap_or(""),
            x["title"].as_str().unwrap_or(""),
            x["area"].as_str().unwrap_or("")
        );
        for e in x["evidence"].as_array().into_iter().flatten() {
            m += &format!("  - {}\n", e.as_str().unwrap_or(""));
        }
    }
    m += "\n## Recommendations\n\n";
    let r = a["recommendations"].as_array().cloned().unwrap_or_default();
    if r.is_empty() {
        m += "None.\n\n";
    }
    for (i, x) in r.iter().enumerate() {
        m += &format!(
            "{}. **{}**\n   - Why: {}\n   - Expected effect: {}\n",
            i + 1,
            x["title"].as_str().unwrap_or(""),
            x["explanation"].as_str().unwrap_or(""),
            x["expected_effect"].as_str().unwrap_or("")
        );
        if let Some(c) = x["change"].as_object()
            && let (Some(f), Some(k)) = (c.get("file").and_then(Value::as_str), c.get("key").and_then(Value::as_str))
        {
            m += &format!(
                "   - Change: `{k}` in {f}: {} → {}\n",
                c.get("current").cloned().unwrap_or(Value::Null),
                c.get("proposed").cloned().unwrap_or(Value::Null)
            );
        }
    }
    if let Some(p) = perf {
        m += "\n## Tick phases (last minute)\n\n| Phase | avg ms | p95 ms | max ms | share |\n|---|---:|---:|---:|---:|\n";
        for ph in p["tick"]["phases"].as_array().into_iter().flatten() {
            if ph["avg_ms_1m"].as_f64().unwrap_or(0.0) < 0.01 && ph["max_ms_1m"].as_f64().unwrap_or(0.0) < 0.01 {
                continue;
            }
            m += &format!(
                "| {} | {} | {} | {} | {:.0} % |\n",
                ph["key"].as_str().unwrap_or(""),
                ph["avg_ms_1m"],
                ph["p95_ms_1m"],
                ph["max_ms_1m"],
                ph["share_1m"].as_f64().unwrap_or(0.0) * 100.0
            );
        }
        m += "\n## Worst ticks (15 min)\n\n| Tick | ms | dominant | entities |\n|---|---:|---|---:|\n";
        for w in p["tick"]["slow_ticks"]["worst_15m"].as_array().into_iter().flatten() {
            m += &format!(
                "| {} | {} | {} ({:.0} %) | {} |\n",
                w["tick"],
                w["total_ms"],
                w["dominant"].as_str().unwrap_or(""),
                w["dominant_share"].as_f64().unwrap_or(0.0) * 100.0,
                w["entities"]
            );
        }
        m += "\n## Entity hotspots\n\n| Dimension | x | z | entities | top types |\n|---|---:|---:|---:|---|\n";
        for h in p["entities"]["hotspots"].as_array().into_iter().flatten() {
            let tops: Vec<String> = h["top_types"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| format!("{} × {}", t["count"], t["type"].as_str().unwrap_or("")))
                .collect();
            m += &format!(
                "| {} | {} | {} | {} | {} |\n",
                h["dimension"].as_str().unwrap_or(""),
                h["block_x"],
                h["block_z"],
                h["count"],
                tops.join(", ")
            );
        }
        m += "\n## Players\n\n| Player | dimension | chunk | view | loaded in view | waiting to send | ping |\n|---|---|---|---:|---:|---:|---:|\n";
        for pl in p["chunks"]["per_player"].as_array().into_iter().flatten() {
            m += &format!(
                "| {} | {} | {},{} | {} | {} | {} | {} |\n",
                pl["name"].as_str().unwrap_or(""),
                pl["dimension"].as_str().unwrap_or(""),
                pl["chunk_x"],
                pl["chunk_z"],
                pl["view_distance"],
                pl["loaded_chunks_in_view"],
                pl["chunks_waiting_to_send"],
                pl["ping_ms"]
            );
        }
    }
    m += &format!("\n## Process sample\n\n```json\n{}\n```\n", serde_json::to_string_pretty(sample).unwrap_or_default());
    let un = a["unavailable"].as_array().cloned().unwrap_or_default();
    if !un.is_empty() {
        m += "\n## Not available\n\n";
        for u in un {
            m += &format!("- {}\n", u.as_str().unwrap_or(""));
        }
    }
    m
}

// ---------------------------------------------------------------------------------------------
// Collection

/// /proc/stat fields: (busy, steal, iowait, total).
fn cpu_split() -> Option<(u64, u64, u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let v: Vec<u64> = s.lines().next()?.strip_prefix("cpu ")?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    if v.len() < 8 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest time is included in user)
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v[4];
    Some((total - idle - v[7], v[7], v[4], total))
}

/// Host CPU over a 500 ms window.
pub async fn sample_host_cpu() -> HostCpu {
    let Some(a) = cpu_split() else { return HostCpu::default() };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let Some(b) = cpu_split() else { return HostCpu::default() };
    let dt = b.3.saturating_sub(a.3) as f64;
    if dt <= 0.0 {
        return HostCpu::default();
    }
    let pct = |x: u64, y: u64| ((y.saturating_sub(x) as f64 / dt) * 1000.0).round() / 10.0;
    HostCpu { measured: true, busy_pct: pct(a.0, b.0) + pct(a.1, b.1), steal_pct: pct(a.1, b.1), iowait_pct: pct(a.2, b.2) }
}

pub async fn collect(app: &Arc<App>, inst: &Arc<Instance>) -> Inputs {
    let (id, kind, dir, mem_limit, xmx) = {
        let c = inst.cfg.read();
        (c.id.clone(), c.kind, c.dir.clone(), c.memory_limit_mb, c.xmx_mb)
    };
    let running = inst.status() == Status::Running;
    let mut inp = Inputs {
        kind: Some(kind),
        running,
        sample: inst.last_sample.lock().clone(),
        cores: crate::procfs::num_cpus(),
        ..Default::default()
    };
    if let Some(m) = mem_limit {
        inp.mem_limit_bytes = Some(m * 1048576);
        inp.mem_limit_source = "memory limit (cgroup)";
    } else if kind == Kind::Java && xmx > 0 {
        // RSS of a JVM exceeds -Xmx by its off-heap memory; the heap limit is the useful bound
        inp.mem_limit_bytes = Some(xmx as u64 * 1048576);
        inp.mem_limit_source = "Java -Xmx (heap only; RSS also includes off-heap memory)";
    }
    let mem = crate::procfs::read_meminfo();
    inp.mem_total_bytes = mem.total_bytes;
    inp.mem_available_bytes = mem.available_bytes;
    inp.disk_total_bytes = crate::procfs::disk_usage(&dir).map(|d| d.total_bytes);
    let now = crate::db::now();
    let q = crate::metrics::query(&app.db, &id, now - 900, now + 1, Some(0), 2000);
    if let (Some(ts), Some(series)) = (q["ts"].as_array(), q["series"].as_object()) {
        for (i, t) in ts.iter().enumerate() {
            let Some(t) = t.as_i64() else { continue };
            let row: serde_json::Map<String, Value> =
                series.iter().filter_map(|(k, col)| col.get(i).filter(|v| !v.is_null()).map(|v| (k.clone(), v.clone()))).collect();
            if !row.is_empty() {
                inp.history.push((t, Value::Object(row)));
            }
        }
    }
    inp.host = sample_host_cpu().await;
    if !running {
        return inp;
    }
    if kind == Kind::Java {
        let g = inst.game.lock().clone();
        if g.source == "tick query" || g.tps.is_some() {
            inp.java_tick = Some((g.tps, g.mspt_avg, g.mspt_p95));
        }
    } else {
        match inst.rpc_client() {
            Some(c) => match c.call("mcrs:perf/report", Value::Null).await {
                Ok(v) => inp.perf = Some(v),
                Err(e) => inp.perf_error = Some(e.to_string()),
            },
            None => inp.perf_error = Some("management connection not established".into()),
        }
    }
    // world spawn for pre-generation proposals
    let props = std::fs::read(dir.join("server.properties")).map(|b| crate::instance::decode_properties(&b)).unwrap_or_default();
    let level = crate::properties::PropertiesFile::parse(&props).get("level-name").unwrap_or("world").to_string();
    if crate::props_schema::validate_level_name(&level).is_ok()
        && let Some((dim, [x, _, z])) = crate::playerdata::world_spawn(&dir.join(&level))
        && dim == "minecraft:overworld"
    {
        inp.spawn = Some((x, z));
    }
    inp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perf(phases: &[(&str, f64)], mspt: f64) -> Value {
        json!({
            "tps": if mspt > 50.0 { 1000.0 / mspt } else { 20.0 },
            "mspt": {"p95": mspt * 1.2},
            "players_online": 4,
            "tick": {
                "mspt": {"avg_1m": mspt},
                "phases": phases.iter().map(|(k, v)| json!({"key": k, "label": k, "avg_ms_1m": v, "max_ms_1m": v, "p95_ms_1m": v, "share_1m": v / mspt})).collect::<Vec<_>>(),
                "slow_ticks": {"total": 0, "last_1m": 0, "worst_15m": []},
                "entity_profile": {"by_type": [], "by_chunk": []},
            },
            "entities": {"total": 50, "hotspots": []},
            "block_entities": {"hotspots": []},
            "chunks": {"loaded": {"minecraft:overworld": 2000}, "per_player": [
                {"name": "a", "dimension": "minecraft:overworld", "chunk_x": 100, "chunk_z": -40, "chunks_waiting_to_send": 0, "outbound_queued_bytes": 0, "ping_ms": 10}
            ]},
            "chunk_gen": {"in_flight": {"minecraft:overworld": 0}, "per_second": 0.0, "pregen_tasks": []},
            "io": {"pending_chunk_saves": 0, "pending_entity_saves": 0},
            "network": {"bytes_out_per_sec": 1000.0},
            "config": {"view_distance": 16, "simulation_distance": 12, "pause_when_empty_seconds": 60, "network_compression_threshold": 256,
                "threads": {"chunk_gen_threads": 0, "chunk_gen_threads_effective": 3, "io_threads": 2}, "max_pregen_radius": 4000},
        })
    }

    fn base(p: Value) -> Inputs {
        Inputs { kind: Some(Kind::Rust), running: true, perf: Some(p), sample: json!({"cpu_pct": 100.0}), cores: 8, ..Default::default() }
    }

    fn rec<'a>(a: &'a Value, id: &str) -> Option<&'a Value> {
        a["recommendations"].as_array().unwrap().iter().find(|r| r["id"] == id)
    }

    #[test]
    fn healthy_server_has_no_findings() {
        let a = analyze(&base(perf(&[("entities", 3.0), ("send_chunks", 1.0)], 8.0)));
        assert_eq!(a["status"], "ok");
        assert!(a["recommendations"].as_array().unwrap().is_empty());
    }

    #[test]
    fn view_bound_overload_recommends_lower_view_distance() {
        let a = analyze(&base(perf(&[("send_chunks", 30.0), ("chunk_pipeline", 15.0), ("light", 10.0), ("entities", 5.0)], 62.0)));
        assert_eq!(a["status"], "critical");
        let r = rec(&a, "view-distance").expect("view-distance recommendation");
        assert_eq!(r["change"]["current"], 16);
        let to = r["change"]["proposed"].as_i64().unwrap();
        assert!((6..16).contains(&to), "{to}");
        // the area reduction must cover the excess over the 35 ms target: 55 ms × (1 - r) ≥ 27 ms
        assert!(55.0 * (1.0 - area_ratio(16, to)) >= 27.0 - 1e-9);
        assert!(rec(&a, "simulation-distance").is_none(), "simulation is not the problem here");
        assert!(a["bottlenecks"][0]["title"].as_str().unwrap().contains("cannot keep up"));
    }

    #[test]
    fn entity_hotspot_is_named_with_coordinates() {
        let mut p = perf(&[("entities", 40.0), ("chunk_ticks", 8.0)], 55.0);
        p["entities"]["hotspots"] = json!([{"dimension": "minecraft:overworld", "chunk_x": 2, "chunk_z": -3, "block_x": 40, "block_z": -40, "count": 800,
            "top_types": [{"type": "minecraft:cow", "count": 780}]}]);
        p["tick"]["entity_profile"]["by_chunk"] = json!([{"chunk_x": 2, "chunk_z": -3, "avg_ms": 36.0}]);
        let a = analyze(&base(p));
        let b = a["bottlenecks"].as_array().unwrap().iter().find(|b| b["area"] == "entities").unwrap();
        assert!(b["title"].as_str().unwrap().contains("x=40 z=-40"));
        let r = rec(&a, "entity-hotspot").unwrap();
        assert!(r["title"].as_str().unwrap().contains("cow"));
        assert!(r["expected_effect"].as_str().unwrap().contains("35.1 ms"));
        let s = rec(&a, "simulation-distance").unwrap();
        assert_eq!(s["change"]["current"], 12);
        assert!(s["change"]["proposed"].as_i64().unwrap() < 12);
    }

    #[test]
    fn exploring_players_get_pregen_and_thread_advice() {
        let mut p = perf(&[("chunk_pipeline", 4.0)], 20.0);
        p["chunk_gen"]["in_flight"] = json!({"minecraft:overworld": 1500});
        p["chunk_gen"]["per_second"] = json!(60.0);
        let mut i = base(p);
        i.spawn = Some((0, 0));
        let a = analyze(&i);
        let r = rec(&a, "pregen").unwrap();
        assert_eq!(r["change"]["center_x"], 0);
        // farthest player is 100 chunks out, view 16 (+16 margin) → 132 → rounded up to 144
        assert_eq!(r["change"]["radius_chunks"], 144);
        assert!(r["expected_effect"].as_str().unwrap().contains("83521 chunks"));
        let t = rec(&a, "gen-threads").unwrap();
        assert_eq!(t["change"]["proposed"], 7);
        // a running pre-generation suppresses the advice
        let mut p2 = i.perf.clone().unwrap();
        p2["chunk_gen"]["pregen_tasks"] = json!([{"state": "running"}]);
        assert!(rec(&analyze(&base(p2)), "pregen").is_none());
    }

    #[test]
    fn steal_memory_growth_and_disk() {
        let mut i = base(perf(&[("entities", 1.0)], 5.0));
        i.host = HostCpu { measured: true, busy_pct: 60.0, steal_pct: 30.0, iowait_pct: 1.0 };
        i.mem_limit_bytes = Some(4 << 30);
        i.sample = json!({"cpu_pct": 50.0, "rss_bytes": 3.8 * 1073741824.0, "disk_free_bytes": 1.0e9});
        i.history = (0..60).map(|k| (k * 15, json!({"rss_bytes": 2.0e9 + k as f64 * 3.0e7}))).collect();
        let a = analyze(&i);
        let areas: Vec<(&str, &str)> =
            a["bottlenecks"].as_array().unwrap().iter().map(|b| (b["area"].as_str().unwrap(), b["severity"].as_str().unwrap())).collect();
        assert!(areas.contains(&("cpu", "critical")), "{areas:?}");
        assert!(areas.contains(&("memory", "critical")));
        assert!(areas.contains(&("disk", "critical")));
        assert!(a["bottlenecks"].as_array().unwrap().iter().any(|b| b["title"] == "Memory use keeps growing"));
        assert!(rec(&a, "cpu-steal").is_some());
    }

    #[test]
    fn idle_server_pause_when_empty() {
        let mut p = perf(&[("entities", 1.0)], 3.0);
        p["players_online"] = json!(0);
        p["config"]["pause_when_empty_seconds"] = json!(0);
        let mut i = base(p);
        i.sample = json!({"cpu_pct": 12.0});
        let r = rec(&analyze(&i), "pause-when-empty").cloned().unwrap();
        assert_eq!(r["change"]["proposed"], 60);
    }

    #[test]
    fn java_reports_unavailable_data_honestly() {
        let i = Inputs {
            kind: Some(Kind::Java),
            running: true,
            java_tick: Some((Some(14.0), Some(71.0), Some(90.0))),
            sample: json!({"cpu_pct": 98.0}),
            ..Default::default()
        };
        let a = analyze(&i);
        assert_eq!(a["status"], "critical");
        assert!(a["unavailable"].as_array().unwrap().iter().any(|u| u.as_str().unwrap().contains("tick phase breakdown")));
        assert!(a["recommendations"].as_array().unwrap().is_empty());
        let md = markdown("j", "now", &a, None, &i.sample);
        assert!(md.contains("## Not available"));
        assert!(md.contains("cannot keep up"));
    }

    #[test]
    fn idle_pipeline_ring_is_not_exploration() {
        // live run: 480 chunks parked in the pipeline at 0 chunks/s with one idle bot
        let mut p = perf(&[("entities", 2.0)], 6.0);
        p["chunk_gen"]["in_flight"] = json!({"minecraft:overworld": 480});
        assert!(!analyze(&base(p)).to_string().contains("exploring"));
    }

    #[test]
    fn slow_tick_attribution_is_weighted_by_time() {
        let mut p = perf(&[("entities", 2.0)], 6.0);
        p["tick"]["slow_ticks"] = json!({"total": 3, "last_1m": 3, "worst_15m": [
            {"tick": 1, "total_ms": 219.0, "dominant": "chunk_pipeline", "dominant_ms": 197.0, "dominant_share": 0.9},
            {"tick": 2, "total_ms": 60.0, "dominant": "messages", "dominant_ms": 40.0, "dominant_share": 0.66},
        ]});
        let a = analyze(&base(p));
        assert!(a.to_string().contains("mostly in `chunk_pipeline`"), "{a}");
    }

    #[test]
    fn helpers() {
        assert_eq!(distance_for_fraction(16, 0.5, 4), 11);
        assert_eq!(distance_for_fraction(16, 1.0, 4), 16);
        assert_eq!(distance_for_fraction(8, 0.01, 4), 4);
        let pts: Vec<(f64, f64)> = (0..10).map(|k| (k as f64, 3.0 * k as f64 + 1.0)).collect();
        assert!((slope(&pts).unwrap() - 3.0).abs() < 1e-9);
        assert!(slope(&pts[..3]).is_none());
        let stopped = analyze(&Inputs::default());
        assert_eq!(stopped["status"], "stopped");
    }
}
