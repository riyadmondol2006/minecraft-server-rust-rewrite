//! Realistic benchmark workload: survival persona bots (explorer, miner, builder, fighter,
//! redstoner, chatter, afk, churn) against a fresh world on each implementation, at several
//! player counts and view distances. Records CPU (core-seconds per minute, average and peak
//! cores), RAM (RSS average/peak, per player, per player-view chunk), TPS and MSPT (vanilla
//! `tick query`, which mcrs implements with the same 100-tick window), chunk delivery latency,
//! bandwidth per player, login latency, startup/save/stop times. A side stops scaling once it
//! degrades (see `Realistic::degrade_tps`).

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde_json::json;

use crate::bot::view_chunks;
use crate::persona::Kind;
use crate::procmon::{self, Sampler};
use crate::qa::{self, Fleet};
use crate::results::{Impl, Series};
use crate::scenario::Realistic;
use crate::server::{self, Server, ServerOpts};
use crate::workloads::{Ctx, MCRS_TOML};

const MB: f64 = 1024.0 * 1024.0;

fn weights(r: &Realistic) -> Result<Vec<(Kind, f64)>> {
    let mut v = Vec::new();
    for (k, w) in &r.weights {
        let kind = Kind::parse(k).ok_or_else(|| anyhow!("unknown persona `{k}` in realistic.weights"))?;
        if r.exclude.iter().any(|e| e.eq_ignore_ascii_case(k)) {
            continue;
        }
        v.push((kind, *w));
    }
    Ok(v)
}

struct RunOut {
    tps: Option<f64>,
    mspt_avg: Option<f64>,
    mspt_p95: Option<f64>,
    mspt_p99: Option<f64>,
    mspt_worst_p99: Option<f64>,
    failures: usize,
}

#[allow(clippy::too_many_lines)]
async fn one_run(ctx: &mut Ctx, r: &Realistic, imp: Impl, view: u32, count: usize, rep: usize) -> Result<RunOut> {
    let g = format!("realistic-v{view}");
    let n = |s: &str| format!("real_v{view}_p{count}_{s}");
    ctx.counter += 1;
    let name = format!("{:03}-real-v{view}-p{count}-r{rep}-{}", ctx.counter, imp.name());
    let dir = ctx.servers_dir.join(&name);
    let props = qa::survival_properties(&ctx.sc.seed, view, view, ctx.sc.port, ctx.sc.mgmt_port, &ctx.secret);
    let opts = ServerOpts {
        imp,
        dir: dir.clone(),
        mgmt_port: ctx.sc.mgmt_port,
        secret: ctx.secret.clone(),
        props,
        cpus: ctx.sc.server_cpus.clone(),
        memory_max: ctx.sc.memory_max.clone(),
        use_scope: ctx.use_scope,
        java: ctx.java.clone(),
        java_args: ctx.sc.java_args.clone(),
        server_jar: ctx.server_jar.clone(),
        java_cache: Some(ctx.java_cache.clone()),
        mcrs_bin: ctx.mcrs_bin.clone(),
        mcrs_threads: ctx.sc.mcrs_threads,
    };
    Server::prepare(&opts, true)?;
    let mix = qa::mix_for_count(&weights(r)?, count);
    let names = qa::names_for(&mix);
    let all: Vec<String> = names.iter().map(|x| x.0.clone()).collect();
    qa::write_ops(&dir, &all)?;
    if imp == Impl::Rust {
        std::fs::write(dir.join("mcrs.toml"), MCRS_TOML)?;
    }
    let log = ctx.raw.join("logs").join(format!("{name}.log"));
    ctx.log(&format!("start {name} ({count} players: {mix:?})"));
    let mut s = Server::start(&opts, &log)?;
    ctx.commands.push(format!("[{name}] cwd={} :: {}", dir.display(), server::shell_join(&s.cmdline)));
    let sampler = Sampler::start(s.pid, Duration::from_millis(500));
    let ready = match s.wait_ready(Duration::from_secs(ctx.sc.startup_timeout_s)).await {
        Ok(rd) => rd,
        Err(e) => {
            s.kill();
            let _ = sampler.stop();
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e.context(format!("{name} did not start")));
        }
    };
    ctx.rec.add(&format!("real_v{view}_startup_s"), imp, ready.mgmt_started_s);
    // bots
    let seed: u64 = ctx.sc.seed.parse::<i64>().map(|v| v as u64).unwrap_or(12345);
    let mut fleet = Fleet::new("127.0.0.1", ctx.sc.port, seed, view.min(127) as u8);
    let others: Vec<(Kind, u32)> = names.iter().map(|x| (x.1, x.2)).collect();
    let t_join = Instant::now();
    for (bn, kind, idx) in &names {
        let peers: Vec<String> = all.iter().filter(|p| *p != bn).cloned().collect();
        fleet.spawn(bn, *kind, *idx, peers, others.clone(), None);
        tokio::time::sleep(Duration::from_millis(r.stagger_ms)).await;
    }
    let warm_end = t_join + Duration::from_secs(r.warmup_s) + Duration::from_millis(r.stagger_ms * count as u64);
    tokio::time::sleep_until(warm_end.into()).await;
    // ---- measurement window
    for b in &fleet.bots {
        let mut st = b.stats.lock().unwrap_or_else(|e| e.into_inner());
        st.measure = true;
        st.window_latency_ms.clear();
    }
    let before = fleet.snapshot();
    let (t0, g0) = qa::gametime(&mut s).await?;
    let w0 = Instant::now();
    let mut windows: Vec<(f64, f64, f64)> = Vec::new(); // (avg, p95, p99)
    let mut next = w0 + Duration::from_secs(r.sample_every_s);
    let end = w0 + Duration::from_secs(r.window_s);
    while next <= end {
        tokio::time::sleep_until(next.into()).await;
        if let Ok((Some(a), _, Some(p95), Some(p99))) = qa::tick_query(&mut s).await {
            windows.push((a, p95, p99));
        }
        next += Duration::from_secs(r.sample_every_s);
    }
    let (t1, g1) = qa::gametime(&mut s).await?;
    let w1 = Instant::now();
    // mcrs reports its loaded full chunks; vanilla exposes no such count
    let server_chunks: Option<f64> = if imp == Impl::Rust {
        s.rpc("mcrs:metrics", None)
            .await
            .ok()
            .and_then(|m| m["loaded_chunks"].as_object().map(|o| o.values().filter_map(|v| v.as_f64()).sum()))
    } else {
        None
    };
    let after = fleet.snapshot();
    for b in &fleet.bots {
        b.stats.lock().unwrap_or_else(|e| e.into_inner()).measure = false;
    }
    let secs = w1.duration_since(w0).as_secs_f64();
    let tps = {
        let dt = t1.duration_since(t0).as_secs_f64();
        (dt > 0.0).then(|| (g1 - g0) as f64 / dt)
    };
    let mean =
        |f: &dyn Fn(&(f64, f64, f64)) -> f64| (!windows.is_empty()).then(|| windows.iter().map(f).sum::<f64>() / windows.len() as f64);
    let out = RunOut {
        tps,
        mspt_avg: mean(&|w| w.0),
        mspt_p95: mean(&|w| w.1),
        mspt_p99: mean(&|w| w.2),
        mspt_worst_p99: windows.iter().map(|w| w.2).fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v)))),
        failures: after.iter().map(|a| (a.kicks.count + a.connection_lost.count) as usize).sum(),
    };
    // bot-side window metrics
    let wire: f64 = after.iter().zip(&before).map(|(a, b)| (a.wire_in - b.wire_in) as f64).sum();
    let mut lat: Vec<f64> = after.iter().flat_map(|a| a.window_latency_ms.iter().copied()).collect();
    lat.sort_by(f64::total_cmp);
    let pct = |v: &[f64], p: f64| (!v.is_empty()).then(|| v[((v.len() as f64 - 1.0) * p).round() as usize]);
    let mut logins: Vec<f64> = after.iter().filter_map(|a| a.login_ms.first().copied()).collect();
    logins.sort_by(f64::total_cmp);
    let mut union: HashSet<(i32, i32)> = HashSet::new();
    for a in &after {
        if let Some((cx, cz, rr)) = a.view {
            union.extend(view_chunks(cx, cz, rr, true));
        }
    }
    let corrections: u64 = after.iter().zip(&before).map(|(a, b)| a.corrections - b.corrections).sum();
    // save + stop
    let t_save = Instant::now();
    let save = s
        .command("save-all flush", &regex::Regex::new("Saved the game").expect("static"), Duration::from_secs(600))
        .await
        .map(|_| t_save.elapsed().as_secs_f64());
    let stats = fleet.stop().await;
    ctx.save_raw(&format!("{name}-bots"), &stats);
    let stt = sampler.started;
    let stop = s.stop(Duration::from_secs(180)).await.ok();
    let samples = sampler.stop();
    let _ = procmon::write_csv(&ctx.raw.join("logs").join(format!("{name}.proc.csv")), &samples);
    let world_mb = procmon::dir_size(&dir) as f64 / MB;
    let _ = std::fs::remove_dir_all(&dir);
    let rel = |t: Instant| t.saturating_duration_since(stt).as_secs_f64();
    if let Some(u) = procmon::usage(&samples, rel(w0), rel(w1)) {
        ctx.note_noise("realistic", &u);
        ctx.rec.add(&n("cpu_cores"), imp, u.cpu_cores_avg);
        ctx.rec.add(&n("cpu_core_s_per_min"), imp, u.cpu_seconds / (u.secs / 60.0).max(1e-9));
        ctx.rec.add(&n("rss_avg_mb"), imp, u.rss_avg_mb);
        ctx.rec.add(&n("rss_peak_mb"), imp, u.rss_max_mb);
        ctx.rec.add(&n("rss_per_player_mb"), imp, u.rss_avg_mb / count as f64);
        // growth over the window: least-squares slope of RSS (MiB per minute)
        let pts: Vec<(f64, f64)> = samples
            .iter()
            .filter(|x| x.t >= rel(w0) && x.t <= rel(w1) && x.proc.rss_kb > 0)
            .map(|x| (x.t / 60.0, x.proc.rss_kb as f64 / 1024.0))
            .collect();
        if pts.len() >= 10 {
            let m = pts.len() as f64;
            let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / m, pts.iter().map(|p| p.1).sum::<f64>() / m);
            let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
            if sxx > 0.0 {
                ctx.rec.add(&n("rss_growth_mb_per_min"), imp, pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx);
            }
        }
        match server_chunks {
            Some(c) if c > 0.0 => {
                ctx.rec.add(&n("server_loaded_chunks"), imp, c);
                ctx.rec.add(&n("rss_per_loaded_chunk_kb"), imp, u.rss_avg_mb * 1024.0 / c);
            }
            _ if imp == Impl::Java => {
                ctx.rec.na(
                    &n("server_loaded_chunks"),
                    imp,
                    "vanilla exposes no loaded-chunk count (no command, metric or management method)",
                );
                ctx.rec.na(&n("rss_per_loaded_chunk_kb"), imp, "vanilla exposes no loaded-chunk count; compare RSS per player-view chunk");
            }
            _ => {}
        }
        if !union.is_empty() {
            ctx.rec.add(&n("rss_per_view_chunk_kb"), imp, u.rss_avg_mb * 1024.0 / union.len() as f64);
        }
        // peak cores: max over 5 s moving windows inside the measurement window
        let win: Vec<&procmon::Sample> = samples.iter().filter(|x| x.t >= rel(w0) && x.t <= rel(w1)).collect();
        let mut peak: f64 = 0.0;
        for i in 0..win.len() {
            if let Some(j) = (i..win.len()).find(|&j| win[j].t - win[i].t >= 5.0) {
                let c = (win[j].proc.cpu_ticks - win[i].proc.cpu_ticks) as f64 / procmon::clk_tck() / (win[j].t - win[i].t);
                peak = peak.max(c);
            }
        }
        if peak > 0.0 {
            ctx.rec.add(&n("cpu_cores_peak"), imp, peak);
        }
    }
    let rss_series: Vec<[f64; 2]> = samples.iter().step_by(4).map(|x| [x.t, x.proc.rss_kb as f64 / 1024.0]).collect();
    let cpu_series: Vec<[f64; 2]> = samples.iter().step_by(4).map(|x| [x.t, x.proc_cores]).collect();
    ctx.save_raw(
        &format!("{name}-series"),
        &json!({"rss_mb": rss_series, "cpu_cores": cpu_series, "window": [rel(w0), rel(w1)], "join_at": rel(t_join)}),
    );
    if rep == 0 {
        // first repetition of every configuration: time series for the "over time" charts
        // (x = seconds since the server process started)
        for (metric, unit, data) in [("rss_over_time", "MiB", &rss_series), ("cpu_over_time", "cores", &cpu_series)] {
            let sname = format!("{metric}_v{view}_p{count}");
            let i = ctx.series.iter().position(|x| x.name == sname).unwrap_or_else(|| {
                ctx.series.push(Series {
                    name: sname.clone(),
                    unit: Some(unit.into()),
                    x_unit: Some("s".into()),
                    java: vec![],
                    rust: vec![],
                });
                ctx.series.len() - 1
            });
            match imp {
                Impl::Java => ctx.series[i].java = data.clone(),
                Impl::Rust => ctx.series[i].rust = data.clone(),
            }
        }
    }
    let half = out.failures * 2 > count;
    if half {
        let why = format!("{}/{count} bots were kicked or lost (see raw {name}-bots.json)", out.failures);
        for m in ["tps", "mspt_avg", "mspt_p95", "mspt_p99", "mspt_worst_p99"] {
            ctx.rec.fail(&n(m), imp, &why);
        }
    } else {
        ctx.rec.add_opt(&n("tps"), imp, out.tps);
        ctx.rec.add_opt(&n("mspt_avg"), imp, out.mspt_avg);
        ctx.rec.add_opt(&n("mspt_p95"), imp, out.mspt_p95);
        ctx.rec.add_opt(&n("mspt_p99"), imp, out.mspt_p99);
        ctx.rec.add_opt(&n("mspt_worst_p99"), imp, out.mspt_worst_p99);
    }
    ctx.rec.add(&n("failures"), imp, out.failures as f64);
    ctx.rec.add(&n("corrections_per_player_min"), imp, corrections as f64 / count as f64 / (secs / 60.0));
    ctx.rec.add(&n("kib_s_per_player"), imp, wire / count as f64 / secs / 1024.0);
    ctx.rec.add_opt(&n("chunk_latency_p50_ms"), imp, pct(&lat, 0.5));
    ctx.rec.add_opt(&n("chunk_latency_p95_ms"), imp, pct(&lat, 0.95));
    ctx.rec.add_opt(&n("login_p50_ms"), imp, pct(&logins, 0.5));
    ctx.rec.add_opt(&n("login_p95_ms"), imp, pct(&logins, 0.95));
    ctx.rec.add(&n("view_chunks"), imp, union.len() as f64);
    ctx.rec.add_opt(&format!("real_v{view}_save_s"), imp, save.ok());
    ctx.rec.add_opt(&format!("real_v{view}_stop_s"), imp, stop);
    ctx.rec.add(&format!("real_v{view}_world_mb"), imp, world_mb);
    ctx.log(&format!(
        "{name}: tps {:?} mspt {:?}/{:?}/{:?} failures {} {:.1} KiB/s/player, {} view chunks",
        out.tps,
        out.mspt_avg,
        out.mspt_p95,
        out.mspt_p99,
        out.failures,
        wire / count as f64 / secs / 1024.0,
        union.len()
    ));
    let _ = g;
    Ok(out)
}

fn define(ctx: &mut Ctx, view: u32, count: usize) {
    let g = format!("realistic-v{view}");
    let n = |s: &str| format!("real_v{view}_p{count}_{s}");
    let p = format!("{count} players");
    let d = |ctx: &mut Ctx, k: &str, label: &str, unit: &str, hib: bool, note: Option<&str>| {
        ctx.rec.def(&n(k), &format!("{p}: {label}"), unit, hib, &g, note)
    };
    d(ctx, "tps", "TPS", "ticks/s", true, Some("Δ`time query gametime` / Δwall time over the measurement window"));
    d(
        ctx,
        "mspt_avg",
        "MSPT avg",
        "ms",
        false,
        Some("vanilla `tick query` every 5 s on both servers (mcrs implements it identically: last 100 ticks); mean of the windows"),
    );
    d(ctx, "mspt_p95", "MSPT P95", "ms", false, None);
    d(ctx, "mspt_p99", "MSPT P99", "ms", false, None);
    d(
        ctx,
        "mspt_worst_p99",
        "MSPT worst 100-tick P99 (≈ max)",
        "ms",
        false,
        Some("largest P99 of the 100-tick windows sampled during the measurement window (neither server exposes a per-tick maximum)"),
    );
    d(ctx, "cpu_cores", "CPU avg cores", "cores", false, None);
    d(
        ctx,
        "cpu_cores_peak",
        "CPU peak cores (5 s)",
        "cores",
        false,
        Some("largest 5-second average inside the measurement window, from /proc samples every 0.5 s"),
    );
    d(ctx, "cpu_core_s_per_min", "CPU time", "core-s/min", false, None);
    d(ctx, "rss_avg_mb", "RSS avg", "MiB", false, None);
    d(ctx, "rss_peak_mb", "RSS peak", "MiB", false, None);
    d(ctx, "rss_per_player_mb", "RSS per player", "MiB", false, None);
    d(
        ctx,
        "rss_per_view_chunk_kb",
        "RSS per player-view chunk",
        "KiB",
        false,
        Some(
            "RSS avg / size of the union of all bots' tracked views (vanilla ChunkTrackingView geometry) at the end of the window; the server keeps more chunks loaded than that union",
        ),
    );
    d(
        ctx,
        "rss_growth_mb_per_min",
        "RSS growth during the window",
        "MiB/min",
        false,
        Some(
            "least-squares slope of RSS over the measurement window (/proc every 0.5 s); the JVM grows its heap in steps and rarely returns it",
        ),
    );
    d(
        ctx,
        "server_loaded_chunks",
        "chunks loaded by the server",
        "chunks",
        false,
        Some("mcrs:metrics loaded_chunks at the end of the window (all dimensions)"),
    );
    d(ctx, "rss_per_loaded_chunk_kb", "RSS per server-loaded chunk", "KiB", false, None);
    d(
        ctx,
        "chunk_latency_p50_ms",
        "chunk delivery latency P50",
        "ms",
        false,
        Some(
            "per chunk: time from entering a bot's tracked view (set_chunk_cache_center/radius) to its level_chunk_with_light, during the window",
        ),
    );
    d(ctx, "chunk_latency_p95_ms", "chunk delivery latency P95", "ms", false, None);
    d(ctx, "kib_s_per_player", "downstream per player", "KiB/s", false, Some("wire bytes (compressed) received per bot during the window"));
    d(ctx, "login_p50_ms", "login latency P50", "ms", false, Some("TCP connect → configuration finished, first session of each bot"));
    d(ctx, "login_p95_ms", "login latency P95", "ms", false, None);
    d(
        ctx,
        "corrections_per_player_min",
        "server corrections (rubber-band)",
        "/player/min",
        false,
        Some("server teleports the bots did not ask for (moved wrongly / too quickly / into a block)"),
    );
    d(ctx, "failures", "bots kicked/lost", "bots", false, None);
    d(
        ctx,
        "view_chunks",
        "player-view chunks (union)",
        "chunks",
        true,
        Some("same bots and paths on both sides; differences mean the bots ended up elsewhere (e.g. deaths)"),
    );
}

pub async fn run(ctx: &mut Ctx, r: &Realistic) -> Result<()> {
    let w = weights(r)?;
    if w.is_empty() {
        return Err(anyhow!("realistic: no personas left after exclusions"));
    }
    let mut mspt_pts: BTreeMap<(u32, Impl), Vec<(f64, f64)>> = BTreeMap::new();
    for &view in &r.view_distances {
        let lg = "realistic-lifecycle";
        ctx.rec.def(
            &format!("real_v{view}_startup_s"),
            &format!("View {view}: startup, fresh world (spawn → management `started`)"),
            "s",
            false,
            lg,
            None,
        );
        ctx.rec.def(&format!("real_v{view}_save_s"), &format!("View {view}: `save-all flush` after the window"), "s", false, lg, None);
        ctx.rec.def(&format!("real_v{view}_stop_s"), &format!("View {view}: `stop` → exit after the window"), "s", false, lg, None);
        ctx.rec.def(&format!("real_v{view}_world_mb"), &format!("View {view}: world size on disk after the run"), "MiB", false, lg, None);
        let mut degraded: BTreeMap<Impl, Option<usize>> = BTreeMap::new();
        for &count in &r.counts {
            define(ctx, view, count);
            let mut tps_by: BTreeMap<Impl, Vec<f64>> = BTreeMap::new();
            let mut half_failed: BTreeMap<Impl, usize> = BTreeMap::new();
            for rep in 0..ctx.sc.repeats {
                for imp in ctx.order(rep) {
                    if let Some(Some(at)) = degraded.get(&imp) {
                        if rep == 0 {
                            for m in ["tps", "mspt_avg", "cpu_cores", "rss_avg_mb"] {
                                ctx.rec.na(
                                    &format!("real_v{view}_p{count}_{m}"),
                                    imp,
                                    &format!(
                                        "not run: this side already degraded at {at} players (mean TPS < {} or > half of the bots lost)",
                                        r.degrade_tps
                                    ),
                                );
                            }
                        }
                        continue;
                    }
                    ctx.load_check("realistic", "before");
                    match one_run(ctx, r, imp, view, count, rep).await {
                        Ok(o) => {
                            if let Some(t) = o.tps {
                                tps_by.entry(imp).or_default().push(t);
                            }
                            if o.failures * 2 > count {
                                *half_failed.entry(imp).or_default() += 1;
                            }
                            if let Some(m) = o.mspt_avg {
                                mspt_pts.entry((view, imp)).or_default().push((count as f64, m));
                            }
                        }
                        Err(e) => {
                            ctx.log(&format!("realistic v{view} p{count} {}: {e:#}", imp.name()));
                            ctx.rec.fail(&format!("real_v{view}_p{count}_tps"), imp, &format!("{e:#}"));
                            *half_failed.entry(imp).or_default() += 1;
                        }
                    }
                }
            }
            for imp in ctx.sc.implementations.clone() {
                if degraded.get(&imp).is_some_and(|d| d.is_some()) {
                    continue;
                }
                let tps = tps_by.get(&imp).cloned().unwrap_or_default();
                let all_low = !tps.is_empty() && tps.iter().all(|t| *t < r.degrade_tps);
                let failed = half_failed.get(&imp).copied().unwrap_or(0) >= ctx.sc.repeats;
                if all_low || failed {
                    ctx.log(&format!("realistic: {} degraded at view {view}, {count} players", imp.name()));
                    degraded.insert(imp, Some(count));
                }
            }
        }
        for imp in ctx.sc.implementations.clone() {
            let name = format!("real_v{view}_max_sustained_players");
            ctx.rec.def(&name, &format!("View {view}: largest tested player count before degrading"), "players", true, "realistic-lifecycle",
                Some("largest tested count at which the side had not degraded (mean TPS ≥ degrade_tps and ≤ half of the bots lost in at least one repetition); equal to the largest tested count = limit not reached"));
            let max_tested = r.counts.iter().copied().max().unwrap_or(0);
            let v = match degraded.get(&imp).copied().flatten() {
                Some(at) => r.counts.iter().copied().filter(|c| *c < at).max().unwrap_or(0),
                None => max_tested,
            };
            ctx.rec.add(&name, imp, v as f64);
        }
    }
    for x in &r.extra_runs {
        let (view, count) = (x.view_distance, x.count);
        let lg = "realistic-lifecycle";
        ctx.rec.def(
            &format!("real_v{view}_startup_s"),
            &format!("View {view}: startup, fresh world (spawn → management `started`)"),
            "s",
            false,
            lg,
            None,
        );
        ctx.rec.def(&format!("real_v{view}_save_s"), &format!("View {view}: `save-all flush` after the window"), "s", false, lg, None);
        ctx.rec.def(&format!("real_v{view}_stop_s"), &format!("View {view}: `stop` → exit after the window"), "s", false, lg, None);
        ctx.rec.def(&format!("real_v{view}_world_mb"), &format!("View {view}: world size on disk after the run"), "MiB", false, lg, None);
        define(ctx, view, count);
        for rep in 0..x.repeats {
            for imp in ctx.order(rep) {
                ctx.load_check("realistic", "before");
                match one_run(ctx, r, imp, view, count, rep).await {
                    Ok(o) => {
                        if let Some(m) = o.mspt_avg {
                            mspt_pts.entry((view, imp)).or_default().push((count as f64, m));
                        }
                    }
                    Err(e) => {
                        ctx.log(&format!("realistic v{view} p{count} {}: {e:#}", imp.name()));
                        ctx.rec.fail(&format!("real_v{view}_p{count}_tps"), imp, &format!("{e:#}"));
                    }
                }
            }
        }
    }
    for ((view, imp), pts) in mspt_pts {
        let name = format!("mspt_vs_players_v{view}");
        let i = ctx.series.iter().position(|s| s.name == name).unwrap_or_else(|| {
            ctx.series.push(Series {
                name: name.clone(),
                unit: Some("ms".into()),
                x_unit: Some("players".into()),
                java: vec![],
                rust: vec![],
            });
            ctx.series.len() - 1
        });
        let v: Vec<[f64; 2]> = pts.iter().map(|p| [p.0, p.1]).collect();
        match imp {
            Impl::Java => ctx.series[i].java = v,
            Impl::Rust => ctx.series[i].rust = v,
        }
    }
    Ok(())
}

/// Metrics derived after a run from the raw per-run bot reports (`<run>-bots.json`): bytes per
/// delivered chunk and chunks per player-minute (whole session of each run). Added to the
/// realistic suite file so the report shows them next to bandwidth per player.
pub fn derive(raw_dir: &std::path::Path, suite_file: &std::path::Path) -> Result<usize> {
    use crate::results::{Metric, ResultFile, Side};
    let re = regex::Regex::new(r"^\d+-real-v(\d+)-p(\d+)-r(\d+)-(java|rust)-bots\.json$").expect("static regex");
    // (view, players, side) → (KiB per chunk samples, chunks per player-minute samples)
    type Acc = BTreeMap<(u32, usize, &'static str), (Vec<f64>, Vec<f64>)>;
    let mut acc: Acc = BTreeMap::new();
    for e in std::fs::read_dir(raw_dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(k) = re.captures(&name) else { continue };
        let view: u32 = k[1].parse()?;
        let count: usize = k[2].parse()?;
        let side: &'static str = if &k[4] == "java" { "java" } else { "rust" };
        let bots: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(e.path())?)?;
        let wire: f64 = bots.iter().filter_map(|b| b["wire_in"].as_f64()).sum();
        let chunks: f64 = bots.iter().filter_map(|b| b["chunks"].as_f64()).sum();
        let play_min: f64 = bots.iter().filter_map(|b| b["play_seconds"].as_f64()).sum::<f64>() / 60.0;
        let entry = acc.entry((view, count, side)).or_default();
        if chunks > 0.0 {
            entry.0.push(wire / chunks / 1024.0);
        }
        if play_min > 0.0 {
            entry.1.push(chunks / play_min);
        }
    }
    let mut f: ResultFile = serde_json::from_str(&std::fs::read_to_string(suite_file)?)?;
    let side_of = |v: &[f64]| -> Option<Side> {
        let s = crate::stats::summarize(v)?;
        Some(Side {
            value: Some(s.mean),
            samples: v.to_vec(),
            stddev: s.stddev,
            min: Some(s.min),
            max: Some(s.max),
            n: Some(v.len()),
            na: None,
        })
    };
    let mut added = 0;
    let keys: std::collections::BTreeSet<(u32, usize)> = acc.keys().map(|k| (k.0, k.1)).collect();
    for (view, count) in keys {
        let get = |side: &str, i: usize| {
            acc.get(&(view, count, if side == "java" { "java" } else { "rust" }))
                .map(|x| if i == 0 { x.0.clone() } else { x.1.clone() })
                .unwrap_or_default()
        };
        for (i, key, label, unit, better) in [
            (0usize, "kib_per_chunk", "bytes per delivered chunk (whole session)", "KiB/chunk", "lower"),
            (1, "chunks_per_player_min", "chunks delivered per player-minute (whole session)", "chunks/min", "higher"),
        ] {
            let name = format!("real_v{view}_p{count}_{key}");
            f.metrics.retain(|m| m.name != name);
            f.metrics.push(Metric {
                name,
                label: Some(format!("{count} players: {label}")),
                unit: Some(unit.into()),
                better: better.into(),
                group: Some(format!("realistic-v{view}")),
                note: Some("derived from the raw per-run bot reports (wire bytes and chunk packets received over each bot's whole session); bandwidth per player depends on how many chunks the bots were sent, e.g. an explorer that is not held back by missing chunks travels farther".into()),
                java: side_of(&get("java", i)),
                rust: side_of(&get("rust", i)),
            });
            added += 1;
        }
    }
    std::fs::write(suite_file, serde_json::to_string_pretty(&f)?)?;
    Ok(added)
}
