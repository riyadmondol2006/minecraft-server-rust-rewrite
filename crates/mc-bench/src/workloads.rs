//! Workload orchestration: runs every workload of a scenario against both implementations
//! (alternating Java/Rust per repetition), records raw output and fills the [`Recorder`].

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::bot::{self, BotConfig, BotLive, BotReport, Plan};
use crate::procmon::{self, Sample, Sampler, Usage};
use crate::results::{Impl, Recorder};
use crate::scenario::{self, Scenario};
use crate::server::{self, ReadyTimes, Server, ServerOpts};

pub struct Ctx {
    pub sc: Scenario,
    pub repo: PathBuf,
    pub raw: PathBuf,
    pub servers_dir: PathBuf,
    pub server_jar: PathBuf,
    pub mcrs_bin: PathBuf,
    pub java: String,
    pub java_cache: PathBuf,
    pub use_scope: bool,
    pub self_exe: PathBuf,
    pub worldgen_diff: PathBuf,
    pub secret: String,
    pub rec: Recorder,
    pub progress: std::fs::File,
    pub commands: Vec<String>,
    pub loads: Vec<Value>,
    pub noisy_workloads: Vec<String>,
    pub started: Instant,
    pub(crate) counter: usize,
    /// Time series attached to the realistic suite file (RSS/CPU over time, MSPT vs players).
    pub series: Vec<crate::results::Series>,
}

const MB: f64 = 1024.0 * 1024.0;

/// `mcrs.toml` written into every mcrs benchmark instance (recorded in the conditions).
pub const MCRS_TOML: &str = "[limits]\nview-distance-cap = 64\n\n[skins]\nenabled = false\n";

fn re(s: &str) -> Regex {
    Regex::new(s).expect("static regex")
}

impl Ctx {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sc: Scenario,
        repo: PathBuf,
        out_dir: PathBuf,
        run_id: String,
        server_jar: PathBuf,
        mcrs_bin: PathBuf,
        java: String,
        self_exe: PathBuf,
        worldgen_diff: PathBuf,
    ) -> Result<Ctx> {
        let raw = out_dir.join("raw").join(&run_id);
        std::fs::create_dir_all(raw.join("logs"))?;
        let servers_dir = repo.join("run/bench/servers");
        std::fs::create_dir_all(&servers_dir)?;
        let java_cache = repo.join("run/bench/java-cache");
        let progress = std::fs::OpenOptions::new().create(true).append(true).open(raw.join("progress.log"))?;
        let use_scope = server::scope_available();
        Ok(Ctx {
            sc,
            repo,
            raw,
            servers_dir,
            server_jar,
            mcrs_bin,
            java,
            java_cache,
            use_scope,
            self_exe,
            worldgen_diff,
            secret: server::random_secret(),
            rec: Recorder::default(),
            progress,
            commands: Vec::new(),
            loads: Vec::new(),
            noisy_workloads: Vec::new(),
            started: Instant::now(),
            counter: 0,
            series: Vec::new(),
        })
    }

    pub fn log(&mut self, msg: &str) {
        let line = format!("[{:>8.1}s {}] {msg}", self.started.elapsed().as_secs_f64(), chrono::Local::now().format("%H:%M:%S"));
        eprintln!("{line}");
        let _ = writeln!(self.progress, "{line}");
    }

    /// Record machine load before a workload; returns background busy cores.
    pub(crate) fn load_check(&mut self, workload: &str, phase: &str) -> f64 {
        let busy = crate::sysinfo::host_busy_over(3.0).unwrap_or(f64::NAN);
        let mut snap = crate::sysinfo::load_snapshot();
        snap["workload"] = json!(workload);
        snap["phase"] = json!(phase);
        snap["host_busy_cores_3s"] = json!((busy * 100.0).round() / 100.0);
        if busy > self.sc.noisy_background_cores && !self.noisy_workloads.iter().any(|w| w == workload) {
            self.noisy_workloads.push(workload.to_owned());
        }
        self.log(&format!("load {phase} {workload}: busy cores {busy:.2}, {}", snap["loadavg"]));
        self.loads.push(snap);
        busy
    }

    pub fn load_check_public(&mut self, workload: &str, phase: &str) -> f64 {
        self.load_check(workload, phase)
    }

    pub(crate) fn note_noise(&mut self, workload: &str, u: &Usage) {
        if u.background_cores_avg > self.sc.noisy_background_cores && !self.noisy_workloads.iter().any(|w| w == workload) {
            self.noisy_workloads.push(workload.to_owned());
        }
    }

    fn opts(&self, imp: Impl, dir: PathBuf, view: u32, threads: Option<usize>) -> ServerOpts {
        let props = server::base_properties(
            &self.sc.seed,
            view,
            self.sc.simulation_distance.min(view.max(2)),
            self.sc.port,
            self.sc.mgmt_port,
            &self.secret,
        );
        ServerOpts {
            imp,
            dir,
            mgmt_port: self.sc.mgmt_port,
            secret: self.secret.clone(),
            props,
            cpus: self.sc.server_cpus.clone(),
            memory_max: self.sc.memory_max.clone(),
            use_scope: self.use_scope,
            java: self.java.clone(),
            java_args: self.sc.java_args.clone(),
            server_jar: self.server_jar.clone(),
            java_cache: Some(self.java_cache.clone()),
            mcrs_bin: self.mcrs_bin.clone(),
            mcrs_threads: threads.or(self.sc.mcrs_threads),
        }
    }

    /// Start a fresh server and wait until it reports `started`.
    async fn launch(&mut self, imp: Impl, tag: &str, view: u32, threads: Option<usize>) -> Result<(Server, Sampler, ReadyTimes, String)> {
        self.counter += 1;
        let name = format!("{:03}-{tag}-{}", self.counter, imp.name());
        let dir = self.servers_dir.join(&name);
        let o = self.opts(imp, dir.clone(), view, threads);
        Server::prepare(&o, true)?;
        if imp == Impl::Rust {
            // mcrs caps view distance at 32 by default like vanilla; allow up to 64 so view
            // distances > 32 can be measured (vanilla cannot exceed 32 at all).
            // Skin auto-fetch is off: vanilla does no skin lookups for offline-mode players, and with
            // it on mcrs delays each offline login by its fetch timeout when names are unknown.
            std::fs::write(dir.join("mcrs.toml"), MCRS_TOML)?;
        }
        let log = self.raw.join("logs").join(format!("{name}.log"));
        self.log(&format!("start {name}"));
        let mut s = Server::start(&o, &log)?;
        self.commands.push(format!("[{name}] cwd={} :: {}", o.dir.display(), server::shell_join(&s.cmdline)));
        let sampler = Sampler::start(s.pid, Duration::from_millis(500));
        let ready = match s.wait_ready(Duration::from_secs(self.sc.startup_timeout_s)).await {
            Ok(r) => r,
            Err(e) => {
                s.kill();
                let _ = sampler.stop();
                return Err(e.context(format!("{name} did not start")));
            }
        };
        self.log(&format!("ready {name}: {:.2}s (mgmt), done line {:?}", ready.mgmt_started_s, ready.done_line_s));
        Ok((s, sampler, ready, name))
    }

    /// Stop the server, save sampler CSV, delete its world directory unless `keep`.
    async fn finish(&mut self, mut s: Server, sampler: Sampler, name: &str, keep: bool) -> (Option<f64>, Vec<Sample>) {
        let stop = match s.stop(Duration::from_secs(180)).await {
            Ok(t) => Some(t),
            Err(e) => {
                self.log(&format!("stop {name}: {e:#}"));
                None
            }
        };
        let samples = sampler.stop();
        let _ = procmon::write_csv(&self.raw.join("logs").join(format!("{name}.proc.csv")), &samples);
        if !keep {
            let _ = std::fs::remove_dir_all(&s.opts.dir);
        }
        (stop, samples)
    }

    fn rel(sampler_started: Instant, t: Instant) -> f64 {
        t.saturating_duration_since(sampler_started).as_secs_f64()
    }

    pub(crate) fn save_raw(&self, name: &str, v: &impl serde::Serialize) {
        if let Ok(s) = serde_json::to_string_pretty(v) {
            let _ = std::fs::write(self.raw.join(format!("{name}.json")), s);
        }
    }

    pub(crate) fn order(&self, rep: usize) -> Vec<Impl> {
        let mut v = self.sc.implementations.clone();
        if rep % 2 == 1 {
            v.reverse();
        }
        v
    }
}

// ------------------------------------------------------------------ tick metrics

#[derive(Debug, Default, serde::Serialize)]
pub struct TickWindow {
    pub tps: Option<f64>,
    pub mspt_avg: Option<f64>,
    pub mspt_p50: Option<f64>,
    pub mspt_p95: Option<f64>,
    pub mspt_p99: Option<f64>,
    pub source: String,
    pub series: Vec<[f64; 2]>,
    pub raw: Vec<String>,
}

fn num(s: &str) -> Option<f64> {
    s.replace(',', ".").parse().ok()
}

async fn gametime(s: &mut Server) -> Result<(Instant, i64)> {
    // en_us commands.time.query.gametime (26.3): "The game time is %s tick(s)"
    let r = re(r"The game time is (-?\d+) tick");
    let t = Instant::now();
    let (d, line) = s.command("time query gametime", &r, Duration::from_secs(15)).await?;
    let v: i64 = r.captures(&line).and_then(|c| c[1].parse().ok()).ok_or_else(|| anyhow!("bad gametime reply {line}"))?;
    Ok((t + d, v))
}

/// Tick rate and MSPT over `secs`. TPS (both): `time query gametime` delta / wall time.
/// MSPT — Java: `tick query` every 5 s (each reports the last 100 ticks; avg = mean of window
/// averages, percentiles = mean of window percentiles); mcrs: `mcrs:metrics` at the end (its
/// percentiles cover the last 1200 ticks = the 60 s window at 20 TPS).
pub async fn tick_window(s: &mut Server, imp: Impl, secs: u64) -> Result<TickWindow> {
    let mut w = TickWindow { source: if imp == Impl::Java { "tick query".into() } else { "mcrs:metrics".into() }, ..Default::default() };
    let (t0, g0) = gametime(s).await?;
    let pct = re(r"Percentiles: P50: ([0-9.,]+)ms P95: ([0-9.,]+)ms P99: ([0-9.,]+)ms\. Sample: (\d+)");
    let avg_re = re(r"Average time per tick: ([0-9.,]+)ms");
    let (mut avgs, mut p50s, mut p95s, mut p99s) = (vec![], vec![], vec![], vec![]);
    let end = t0 + Duration::from_secs(secs);
    let mut next = t0 + Duration::from_secs(5);
    while next <= end {
        tokio::time::sleep_until(next.into()).await;
        let at = t0.elapsed().as_secs_f64();
        match imp {
            Impl::Java => {
                let from = s.line_count();
                if let Ok((_, line)) = s.command("tick query", &pct, Duration::from_secs(10)).await {
                    let lines = s.lines_since(from);
                    let avg = lines.iter().find_map(|l| avg_re.captures(l).and_then(|c| num(&c[1])));
                    if let Some(c) = pct.captures(&line) {
                        p50s.extend(num(&c[1]));
                        p95s.extend(num(&c[2]));
                        p99s.extend(num(&c[3]));
                    }
                    if let Some(a) = avg {
                        avgs.push(a);
                        w.series.push([at, a]);
                    }
                    w.raw.extend(lines.into_iter().filter(|l| l.contains("tick") || l.contains("Percentiles") || l.contains("Target")));
                }
            }
            Impl::Rust => {
                if let Ok(m) = s.rpc("mcrs:metrics", None).await {
                    if let Some(a) = m["mspt"]["avg"].as_f64() {
                        w.series.push([at, a]);
                    }
                    w.raw.push(m.to_string());
                }
            }
        }
        next += Duration::from_secs(5);
    }
    let (t1, g1) = gametime(s).await?;
    let dt = t1.duration_since(t0).as_secs_f64();
    if dt > 0.0 {
        w.tps = Some((g1 - g0) as f64 / dt);
    }
    match imp {
        Impl::Java => {
            let mean = |v: &Vec<f64>| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
            w.mspt_avg = mean(&avgs);
            w.mspt_p50 = mean(&p50s);
            w.mspt_p95 = mean(&p95s);
            w.mspt_p99 = mean(&p99s);
        }
        Impl::Rust => {
            let m = s.rpc("mcrs:metrics", None).await?;
            w.mspt_avg = m["mspt"]["avg"].as_f64();
            w.mspt_p50 = m["mspt"]["p50"].as_f64();
            w.mspt_p95 = m["mspt"]["p95"].as_f64();
            w.mspt_p99 = m["mspt"]["p99"].as_f64();
            w.raw.push(m.to_string());
        }
    }
    Ok(w)
}

/// `save-all flush` → "Saved the game" (seconds).
async fn save_flush(s: &mut Server) -> Result<f64> {
    let (d, _) = s.command("save-all flush", &re(r"Saved the game"), Duration::from_secs(600)).await?;
    Ok(d.as_secs_f64())
}

// ------------------------------------------------------------------ bots

struct BotHandle {
    live: Arc<BotLive>,
    stop: watch::Sender<bool>,
    join: tokio::task::JoinHandle<BotReport>,
}

fn spawn_bot(port: u16, name: &str, view: u32, plan: Plan, exit_when_done: bool) -> BotHandle {
    let live = Arc::new(BotLive::default());
    let (tx, rx) = watch::channel(false);
    let cfg = BotConfig {
        host: "127.0.0.1".into(),
        port,
        name: name.into(),
        view_distance: view.min(127) as u8,
        plan,
        desired_chunks_per_tick: 64.0,
    };
    let l2 = live.clone();
    let join = tokio::spawn(async move { bot::run_bot(cfg, l2, rx, exit_when_done).await });
    BotHandle { live, stop: tx, join }
}

async fn stop_bot(b: BotHandle) -> BotReport {
    let _ = b.stop.send(true);
    match tokio::time::timeout(Duration::from_secs(10), b.join).await {
        Ok(Ok(r)) => r,
        _ => BotReport { error: Some("bot task did not finish".into()), ..Default::default() },
    }
}

async fn wait_state(live: &BotLive, want: &[u8], timeout: Duration) -> Option<u8> {
    let end = Instant::now() + timeout;
    loop {
        let s = live.state.load(Ordering::Relaxed);
        if want.contains(&s) {
            return Some(s);
        }
        if Instant::now() > end {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ------------------------------------------------------------------ workloads

pub async fn run_all(ctx: &mut Ctx) -> Result<()> {
    let sc = ctx.sc.clone();
    if let Some(k) = &sc.kernel {
        let r = kernel(ctx, k).await;
        guard(ctx, "kernel", r);
    }
    if let Some(l) = &sc.lifecycle {
        let r = lifecycle(ctx, l).await;
        guard(ctx, "lifecycle", r);
    }
    if let Some(j) = &sc.join {
        let r = join(ctx, j).await;
        guard(ctx, "join", r);
    }
    if let Some(p) = &sc.players {
        let r = players(ctx, p).await;
        guard(ctx, "players", r);
    }
    if let Some(e) = &sc.explore {
        let r = explore(ctx, e).await;
        guard(ctx, "explore", r);
    }
    if let Some(p) = &sc.pregen {
        let r = pregen(ctx, p).await;
        guard(ctx, "pregen", r);
    }
    if let Some(c) = &sc.correctness {
        let r = correctness(ctx, c).await;
        guard(ctx, "correctness", r);
    }
    if let Some(r) = &sc.realistic {
        let res = crate::realistic::run(ctx, r).await;
        guard(ctx, "realistic", res);
    }
    Ok(())
}

fn guard(ctx: &mut Ctx, what: &str, r: Result<()>) {
    if let Err(e) = r {
        ctx.log(&format!("workload {what} aborted: {e:#}"));
    }
}

// ---- generation kernel (stage-equivalent)

fn kernel_line(line: &str) -> Option<Value> {
    let i = line.find('{')?;
    let v: Value = serde_json::from_str(line[i..].trim()).ok()?;
    v.get("impl").is_some().then_some(v)
}

async fn kernel(ctx: &mut Ctx, k: &crate::scenario::Kernel) -> Result<()> {
    ctx.load_check("kernel", "before");
    let cp = {
        let o = Command::new(ctx.repo.join("tools/bench/genbench.sh")).arg(&ctx.server_jar).output()?;
        if !o.status.success() {
            bail!("genbench.sh failed: {}", String::from_utf8_lossy(&o.stderr));
        }
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    };
    let work = ctx.repo.join("run/bench/genbench/work");
    std::fs::create_dir_all(&work)?;
    let note = "Stage-equivalent: vanilla 26.3 doCreateBiomes + doFill (noise, aquifers, ore veins) + buildSurface \
                via tools/bench/java/GenBench.java vs the same steps through mc-worldgen's stage API (chunk_biomes, \
                fill_noise, build_surface; `mcrs-bench gen-kernel --stages noise-surface`). No carvers, structures, \
                features, light, scheduler or I/O on either side. Same chunk positions, thread count and CPU set; \
                one warm-up rep per process discarded.";
    for &n in &k.chunks {
        for &t in &k.threads {
            if t == 1 && k.max_single_thread_chunks.is_some_and(|m| n > m) {
                continue;
            }
            let name = format!("kernel_{n}_t{t}_chunks_per_s");
            ctx.rec.def(&name, &format!("Gen kernel {n} chunks, {t} thread(s)"), "chunks/s", true, "generation-kernel", Some(note));
            let cpu_name = format!("kernel_{n}_t{t}_peak_rss_mb");
            ctx.rec.def(&cpu_name, &format!("Gen kernel {n} chunks, {t} thr: process peak RSS"), "MiB", false, "generation-kernel", None);
            let tname = format!("kernel_{n}_t{t}_mcrs_terrain_chunks_per_s");
            ctx.rec.def(&tname, &format!("mcrs generate() as the server uses it, {n} chunks, {t} thread(s)"), "chunks/s", true, "generation-kernel",
                Some("mcrs `ChunkGenerator::generate` as the server calls it: the stage-equivalent steps + conversion to a final chunk (+ carvers only in mc-worldgen builds that have them; the git-HEAD build measured by tools/bench/run.sh does not). Rust-only row."));
            ctx.rec.na(
                &tname,
                Impl::Java,
                "GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the stage-equivalent row above",
            );
            let mut runs: Vec<(Impl, &str)> = ctx.sc.implementations.iter().map(|i| (*i, "noise-surface")).collect();
            if ctx.sc.implementations.contains(&Impl::Rust) {
                runs.push((Impl::Rust, "terrain"));
            }
            for (imp, stages) in runs {
                let (name, cpu_name) = if stages == "terrain" { (tname.clone(), String::new()) } else { (name.clone(), cpu_name.clone()) };
                let mut cmd: Vec<String> = Vec::new();
                if let Some(c) = &ctx.sc.server_cpus {
                    cmd.extend(["taskset".into(), "-c".into(), c.clone()]);
                }
                let reps = ctx.sc.repeats.to_string();
                match imp {
                    Impl::Java => {
                        cmd.push(ctx.java.clone());
                        cmd.extend(ctx.sc.java_args.iter().cloned());
                        cmd.extend(["-cp".into(), cp.clone(), "GenBench".into(), "bench".into(), "minecraft:overworld".into()]);
                        cmd.extend([ctx.sc.seed.clone(), t.to_string(), n.to_string(), reps, k.warmups.to_string()]);
                    }
                    Impl::Rust => {
                        cmd.push(ctx.self_exe.to_string_lossy().into_owned());
                        cmd.extend(["gen-kernel".into(), "--vanilla".into(), ctx.server_jar.to_string_lossy().into_owned()]);
                        cmd.extend(["--seed".into(), ctx.sc.seed.clone(), "--threads".into(), t.to_string()]);
                        cmd.extend(["--chunks".into(), n.to_string(), "--reps".into(), reps, "--warmups".into(), k.warmups.to_string()]);
                        cmd.extend(["--stages".into(), stages.into()]);
                    }
                }
                let tag = format!("kernel-{n}-t{t}-{}-{stages}", imp.name());
                ctx.log(&format!("run {tag}"));
                let short: Vec<String> =
                    cmd.iter().map(|a| if a.len() > 200 { "<genbench classpath>".into() } else { a.clone() }).collect();
                ctx.commands.push(format!("[{tag}] cwd={} :: {}", work.display(), server::shell_join(&short)));
                let mut child = Command::new(&cmd[0])
                    .args(&cmd[1..])
                    .current_dir(&work)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .with_context(|| format!("spawning {tag}"))?;
                let sampler = Sampler::start(child.id(), Duration::from_millis(500));
                let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
                let out = tokio::task::spawn_blocking(move || {
                    use std::io::Read;
                    let mut s = String::new();
                    let _ = std::io::BufReader::new(stdout).read_to_string(&mut s);
                    (s, child.wait())
                })
                .await?;
                let samples = sampler.stop();
                let _ = procmon::write_csv(&ctx.raw.join("logs").join(format!("{tag}.proc.csv")), &samples);
                let _ = std::fs::write(ctx.raw.join("logs").join(format!("{tag}.out")), &out.0);
                let lines: Vec<Value> = out.0.lines().filter_map(kernel_line).collect();
                let mut got = 0;
                for l in &lines {
                    if l["warmup"].as_bool() == Some(false)
                        && let Some(secs) = l["seconds"].as_f64()
                    {
                        ctx.rec.add(&name, imp, n as f64 / secs);
                        got += 1;
                    }
                }
                if got == 0 {
                    ctx.rec.fail(
                        &name,
                        imp,
                        &format!("no results (exit {:?}); see raw logs/{tag}.out", out.1.as_ref().ok().and_then(|s| s.code())),
                    );
                }
                if let Some(u) = procmon::usage(&samples, 0.0, f64::MAX) {
                    if !cpu_name.is_empty() {
                        ctx.rec.add(&cpu_name, imp, u.hwm_mb.max(u.rss_max_mb));
                    }
                    ctx.note_noise("kernel", &u);
                }
                ctx.log(&format!("done {tag}: {} measured reps", got));
            }
        }
    }
    ctx.load_check("kernel", "after");
    Ok(())
}

// ---- startup, idle tick, save, stop

async fn lifecycle(ctx: &mut Ctx, l: &crate::scenario::Lifecycle) -> Result<()> {
    let g = "lifecycle";
    ctx.rec.def(
        "startup_fresh_s",
        "Startup, new world (spawn → management `started`)",
        "s",
        false,
        g,
        Some("Java prepares its spawn area with the full pipeline; mcrs generates terrain only"),
    );
    ctx.rec.def("startup_existing_s", "Startup, existing world", "s", false, g, None);
    ctx.rec.def("startup_rss_mb", "RSS 5 s after startup (new world)", "MiB", false, g, None);
    ctx.rec.def("startup_threads", "Threads after startup", "threads", false, g, None);
    ctx.rec.def("save_flush_fresh_s", "`save-all flush` after startup + idle", "s", false, g, None);
    ctx.rec.def("stop_s", "Stop (console `stop` → process exit)", "s", false, g, None);
    let t = "tick-idle";
    ctx.rec.def(
        "idle_tps",
        "Idle TPS (no players)",
        "ticks/s",
        true,
        t,
        Some("Δ`time query gametime` / Δwall time over the window; the two command round-trips limit resolution to roughly ±0.05 TPS"),
    );
    ctx.rec.def("idle_mspt_avg", "Idle MSPT avg", "ms", false, t, Some("Java: `tick query`; mcrs: `mcrs:metrics`"));
    ctx.rec.def("idle_mspt_p95", "Idle MSPT p95", "ms", false, t, Some("Java: mean of 100-tick window P95s; mcrs: 1200-tick window"));
    ctx.rec.def("idle_mspt_p99", "Idle MSPT p99", "ms", false, t, Some("Java: mean of 100-tick window P99s; mcrs: 1200-tick window"));
    ctx.rec.def("idle_cpu_cores", "Idle CPU (avg cores)", "cores", false, t, None);
    ctx.rec.def("idle_rss_mb", "Idle RSS (avg)", "MiB", false, t, None);
    for rep in 0..ctx.sc.repeats {
        for imp in ctx.order(rep) {
            ctx.load_check("lifecycle", "before");
            let view = ctx.sc.view_distance;
            let (mut s, sampler, ready, name) = match ctx.launch(imp, "lifecycle", view, None).await {
                Ok(v) => v,
                Err(e) => {
                    ctx.rec.fail("startup_fresh_s", imp, &format!("{e:#}"));
                    continue;
                }
            };
            ctx.rec.add("startup_fresh_s", imp, ready.mgmt_started_s);
            let t_ready = Instant::now();
            tokio::time::sleep(Duration::from_secs(5)).await;
            if let Some(p) = procmon::read_proc(s.pid) {
                ctx.rec.add("startup_rss_mb", imp, p.rss_kb as f64 / 1024.0);
                ctx.rec.add("startup_threads", imp, p.threads as f64);
            }
            tokio::time::sleep(Duration::from_secs(l.settle_s.saturating_sub(5))).await;
            let w0 = Instant::now();
            let tick = tick_window(&mut s, imp, l.idle_window_s).await;
            let w1 = Instant::now();
            match tick {
                Ok(w) => {
                    ctx.rec.add_opt("idle_tps", imp, w.tps);
                    ctx.rec.add_opt("idle_mspt_avg", imp, w.mspt_avg);
                    ctx.rec.add_opt("idle_mspt_p95", imp, w.mspt_p95);
                    ctx.rec.add_opt("idle_mspt_p99", imp, w.mspt_p99);
                    ctx.save_raw(&format!("{name}-idle-tick"), &w);
                }
                Err(e) => ctx.rec.fail("idle_tps", imp, &format!("{e:#}")),
            }
            match save_flush(&mut s).await {
                Ok(d) => ctx.rec.add("save_flush_fresh_s", imp, d),
                Err(e) => ctx.rec.fail("save_flush_fresh_s", imp, &format!("{e:#}")),
            }
            let st = sampler.started;
            let (stop, samples) = ctx.finish(s, sampler, &name, true).await;
            ctx.rec.add_opt("stop_s", imp, stop);
            if let Some(u) = procmon::usage(&samples, Ctx::rel(st, w0), Ctx::rel(st, w1)) {
                ctx.rec.add("idle_cpu_cores", imp, u.cpu_cores_avg);
                ctx.rec.add("idle_rss_mb", imp, u.rss_avg_mb);
                ctx.note_noise("lifecycle", &u);
            }
            let _ = t_ready;
            // restart on the existing world
            let dir = ctx.servers_dir.join(&name);
            let o = ctx.opts(imp, dir.clone(), view, None);
            let log = ctx.raw.join("logs").join(format!("{name}-restart.log"));
            match Server::start(&o, &log) {
                Ok(mut s2) => {
                    ctx.commands.push(format!("[{name}-restart] cwd={} :: {}", o.dir.display(), server::shell_join(&s2.cmdline)));
                    match s2.wait_ready(Duration::from_secs(ctx.sc.startup_timeout_s)).await {
                        Ok(r) => ctx.rec.add("startup_existing_s", imp, r.mgmt_started_s),
                        Err(e) => ctx.rec.fail("startup_existing_s", imp, &format!("{e:#}")),
                    }
                    let _ = s2.stop(Duration::from_secs(120)).await;
                }
                Err(e) => ctx.rec.fail("startup_existing_s", imp, &format!("{e:#}")),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    Ok(())
}

// ---- join latency per view distance

async fn join(ctx: &mut Ctx, j: &crate::scenario::Join) -> Result<()> {
    let g = "join";
    for &v in &j.view_distances {
        let clamp_note =
            if v > 32 { format!("Java clamps view-distance to 32 (requested {v}); see effective radius metric") } else { String::new() };
        let n = |s: &str| format!("join_v{v}_{s}");
        let from = "All join timings start when the bot opens the TCP connection: vanilla 26.3 already loads spawn chunks during the configuration phase (PrepareSpawnTask), so timing from the play Login packet would hide part of Java's work.";
        ctx.rec.def(&n("login_ms"), &format!("View {v}: connect → play Login (cold)"), "ms", false, g, Some(from));
        ctx.rec.def(&n("first_chunk_ms"), &format!("View {v}: connect → first chunk (cold)"), "ms", false, g, Some(from));
        ctx.rec.def(&n("half_view_s"), &format!("View {v}: connect → 50 % of tracked view (cold)"), "s", false, g, Some(from));
        ctx.rec.def(&n("inner_view_s"), &format!("View {v}: connect → inner view (cold)"), "s", false, g,
            Some("Inner view = vanilla isInViewDistance circle; full view = every chunk the server tracks for the player (ChunkTrackingView.forEach, one ring larger)"));
        ctx.rec.def(
            &n("full_view_s"),
            &format!("View {v}: connect → full view (cold, new world)"),
            "s",
            false,
            g,
            Some(&format!(
                "Chunks generated on demand. Java: full pipeline (structures, carvers, features, light); mcrs: terrain only. {clamp_note}"
            )),
        );
        ctx.rec.def(&n("full_view_warm_s"), &format!("View {v}: connect → full view (warm rejoin)"), "s", false, g, Some(from));
        ctx.rec.def(
            &n("chunks"),
            &format!("View {v}: chunks in the initial tracked view"),
            "chunks",
            true,
            g,
            Some("Vanilla ChunkTrackingView geometry at the effective radius; the view is complete when all of them arrived"),
        );
        ctx.rec.def(
            &n("effective_radius"),
            &format!("View {v}: effective chunk radius sent"),
            "chunks",
            true,
            g,
            Some("clamp(client view distance, 2, server view distance); Java max 32"),
        );
        ctx.rec.def(&n("cold_mib"), &format!("View {v}: bytes received for the initial view"), "MiB", false, "network", None);
        ctx.rec.def(&n("cold_cpu_s"), &format!("View {v}: server CPU time during the cold join"), "cpu-s", false, g, None);
        for rep in 0..ctx.sc.repeats {
            for imp in ctx.order(rep) {
                ctx.load_check("join", "before");
                let (s, sampler, _, name) = match ctx.launch(imp, &format!("join-v{v}"), v, None).await {
                    Ok(x) => x,
                    Err(e) => {
                        ctx.rec.fail(&n("full_view_s"), imp, &format!("{e:#}"));
                        continue;
                    }
                };
                tokio::time::sleep(Duration::from_secs(j.settle_s)).await;
                let t0 = Instant::now();
                let b = spawn_bot(ctx.sc.port, "BenchA", v, Plan::Idle, false);
                let st = wait_state(
                    &b.live,
                    &[bot::STATE_VIEW_COMPLETE, bot::STATE_FAILED, bot::STATE_CLOSED],
                    Duration::from_secs(j.timeout_s),
                )
                .await;
                let t1 = Instant::now();
                let ra = stop_bot(b).await;
                ctx.save_raw(&format!("{name}-botA"), &ra);
                if st == Some(bot::STATE_VIEW_COMPLETE) {
                    ctx.rec.add_opt(&n("login_ms"), imp, ra.play_login_ms);
                    ctx.rec.add_opt(&n("first_chunk_ms"), imp, ra.first_chunk_ms);
                    ctx.rec.add_opt(&n("half_view_s"), imp, ra.half_view_ms.map(|x| x / 1000.0));
                    ctx.rec.add_opt(&n("inner_view_s"), imp, ra.inner_view_ms.map(|x| x / 1000.0));
                    ctx.rec.add_opt(&n("full_view_s"), imp, ra.view_complete_ms.map(|x| x / 1000.0));
                    ctx.rec.add_opt(&n("chunks"), imp, ra.initial_view_chunks.map(|x| x as f64));
                    ctx.rec.add_opt(&n("effective_radius"), imp, ra.effective_radius.map(f64::from));
                    ctx.rec.add(&n("cold_mib"), imp, ra.wire_bytes_in as f64 / MB);
                } else {
                    ctx.rec.fail(&n("full_view_s"), imp, &format!("state {st:?}: {:?}", ra.error));
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                let b2 = spawn_bot(ctx.sc.port, "BenchB", v, Plan::Idle, false);
                let st2 = wait_state(
                    &b2.live,
                    &[bot::STATE_VIEW_COMPLETE, bot::STATE_FAILED, bot::STATE_CLOSED],
                    Duration::from_secs(j.timeout_s),
                )
                .await;
                let rb = stop_bot(b2).await;
                ctx.save_raw(&format!("{name}-botB"), &rb);
                if st2 == Some(bot::STATE_VIEW_COMPLETE) {
                    ctx.rec.add_opt(&n("full_view_warm_s"), imp, rb.view_complete_ms.map(|x| x / 1000.0));
                } else {
                    ctx.rec.fail(&n("full_view_warm_s"), imp, &format!("state {st2:?}: {:?}", rb.error));
                }
                let stt = sampler.started;
                let (_, samples) = ctx.finish(s, sampler, &name, false).await;
                if let Some(u) = procmon::usage(&samples, Ctx::rel(stt, t0), Ctx::rel(stt, t1)) {
                    ctx.rec.add(&n("cold_cpu_s"), imp, u.cpu_seconds);
                    ctx.note_noise("join", &u);
                }
                ctx.log(&format!(
                    "join v{v} {}: cold {:?} ms, warm {:?} ms, chunks {:?}, radius {:?}",
                    imp.name(),
                    ra.view_complete_ms,
                    rb.view_complete_ms,
                    ra.initial_view_chunks,
                    ra.effective_radius
                ));
            }
        }
    }
    Ok(())
}

// ---- players scaling

async fn players(ctx: &mut Ctx, p: &crate::scenario::Players) -> Result<()> {
    let g = "players";
    let mut sustain: BTreeMap<Impl, Vec<(usize, bool)>> = BTreeMap::new();
    for &count in &p.counts {
        let n = |s: &str| format!("players_{count}_{s}");
        ctx.rec.def(&n("tps"), &format!("{count} walking players: TPS"), "ticks/s", true, g, None);
        ctx.rec.def(
            &n("mspt_avg"),
            &format!("{count} walking players: MSPT avg"),
            "ms",
            false,
            g,
            Some("Java simulates mobs, block ticks, light etc.; mcrs has no mobs/redstone — not like-for-like"),
        );
        ctx.rec.def(&n("mspt_p95"), &format!("{count} walking players: MSPT p95"), "ms", false, g, None);
        ctx.rec.def(&n("mspt_p99"), &format!("{count} walking players: MSPT p99"), "ms", false, g, None);
        ctx.rec.def(&n("cpu_cores"), &format!("{count} walking players: CPU (avg cores)"), "cores", false, g, None);
        ctx.rec.def(&n("rss_mb"), &format!("{count} walking players: RSS avg"), "MiB", false, g, None);
        ctx.rec.def(&n("failures"), &format!("{count} walking players: bots failed/disconnected"), "bots", false, g, None);
        ctx.rec.def(
            &n("kib_s_per_player"),
            &format!("{count} walking players: downstream per player"),
            "KiB/s",
            false,
            "network",
            Some("Wire bytes (compressed) received by each bot during the window"),
        );
        ctx.rec.def(&n("chunks_s_per_player"), &format!("{count} walking players: chunks/s per player"), "chunks/s", true, "network", None);
        for rep in 0..ctx.sc.repeats {
            for imp in ctx.order(rep) {
                ctx.load_check("players", "before");
                let (mut s, sampler, _, name) = match ctx.launch(imp, &format!("players-{count}"), p.view_distance, None).await {
                    Ok(x) => x,
                    Err(e) => {
                        ctx.rec.fail(&n("tps"), imp, &format!("{e:#}"));
                        continue;
                    }
                };
                tokio::time::sleep(Duration::from_secs(5)).await;
                let mut bots = Vec::new();
                for i in 0..count {
                    let heading = 360.0 * i as f64 / count as f64;
                    let plan =
                        Plan::Walk { heading_deg: heading, speed: p.speed, y: p.fly_y, every_ticks: p.move_interval_ticks, climb: false };
                    bots.push(spawn_bot(ctx.sc.port, &format!("Bench{i}"), p.view_distance, plan, false));
                    tokio::time::sleep(Duration::from_millis(p.stagger_ms)).await;
                }
                // identical start for both servers (spawn points differ): once a bot's spawn view has
                // arrived, teleport it to (0.5, fly_y, 0.5); it then walks along its heading.
                let mut pending: Vec<usize> = (0..count).collect();
                let tp_deadline = Instant::now() + Duration::from_secs(120);
                while !pending.is_empty() && Instant::now() < tp_deadline {
                    let mut left = Vec::new();
                    for i in pending {
                        match bots[i].live.state.load(Ordering::Relaxed) {
                            bot::STATE_VIEW_COMPLETE => {
                                let _ = s.send(&format!("tp Bench{i} 0.5 {} 0.5", p.fly_y));
                            }
                            bot::STATE_FAILED | bot::STATE_CLOSED => {}
                            _ => left.push(i),
                        }
                    }
                    pending = left;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                tokio::time::sleep(Duration::from_secs(p.warmup_s)).await;
                let in0: Vec<u64> = bots.iter().map(|b| b.live.wire_in.load(Ordering::Relaxed)).collect();
                let ch0: Vec<u64> = bots.iter().map(|b| b.live.chunks.load(Ordering::Relaxed)).collect();
                let w0 = Instant::now();
                let w = tick_window(&mut s, imp, p.window_s).await;
                let w1 = Instant::now();
                let secs = w1.duration_since(w0).as_secs_f64();
                let in1: Vec<u64> = bots.iter().map(|b| b.live.wire_in.load(Ordering::Relaxed)).collect();
                let ch1: Vec<u64> = bots.iter().map(|b| b.live.chunks.load(Ordering::Relaxed)).collect();
                let failed = bots
                    .iter()
                    .filter(|b| {
                        matches!(b.live.state.load(Ordering::Relaxed), bot::STATE_FAILED | bot::STATE_CLOSED | bot::STATE_CONNECTING)
                    })
                    .count();
                let mut reports = Vec::new();
                for b in bots {
                    reports.push(stop_bot(b).await);
                }
                ctx.save_raw(&format!("{name}-bots"), &reports);
                let ok_tick = match w {
                    Ok(_) if failed * 2 > count => {
                        let why = format!(
                            "{failed}/{count} bots disconnected (see raw {name}-bots.json); tick numbers of that repetition would describe a mostly empty server"
                        );
                        for m in ["tps", "mspt_avg", "mspt_p95", "mspt_p99"] {
                            ctx.rec.fail(&n(m), imp, &why);
                        }
                        false
                    }
                    Ok(w) => {
                        ctx.rec.add_opt(&n("tps"), imp, w.tps);
                        ctx.rec.add_opt(&n("mspt_avg"), imp, w.mspt_avg);
                        ctx.rec.add_opt(&n("mspt_p95"), imp, w.mspt_p95);
                        ctx.rec.add_opt(&n("mspt_p99"), imp, w.mspt_p99);
                        let ok = w.tps.is_some_and(|t| t >= 19.5) && w.mspt_p95.is_some_and(|m| m <= 50.0);
                        ctx.save_raw(&format!("{name}-tick"), &w);
                        ok
                    }
                    Err(e) => {
                        ctx.rec.fail(&n("tps"), imp, &format!("{e:#}"));
                        false
                    }
                };
                ctx.rec.add(&n("failures"), imp, failed as f64);
                let per: f64 = in1.iter().zip(&in0).map(|(a, b)| (a - b) as f64).sum::<f64>() / count as f64 / secs / 1024.0;
                ctx.rec.add(&n("kib_s_per_player"), imp, per);
                let chs: f64 = ch1.iter().zip(&ch0).map(|(a, b)| (a - b) as f64).sum::<f64>() / count as f64 / secs;
                ctx.rec.add(&n("chunks_s_per_player"), imp, chs);
                sustain.entry(imp).or_default().push((count, ok_tick && failed == 0));
                let stt = sampler.started;
                let (_, samples) = ctx.finish(s, sampler, &name, false).await;
                if let Some(u) = procmon::usage(&samples, Ctx::rel(stt, w0), Ctx::rel(stt, w1)) {
                    ctx.rec.add(&n("cpu_cores"), imp, u.cpu_cores_avg);
                    ctx.rec.add(&n("rss_mb"), imp, u.rss_avg_mb);
                    ctx.note_noise("players", &u);
                }
                ctx.log(&format!("players {count} {}: failed {failed}, {per:.1} KiB/s/player", imp.name()));
            }
        }
    }
    let max_tested = p.counts.iter().copied().max().unwrap_or(0);
    ctx.rec.def(
        "players_max_sustainable",
        "Max sustainable walking players (tested counts)",
        "players",
        true,
        g,
        Some(&format!(
            "Largest tested count where every repetition kept TPS ≥ 19.5, MSPT p95 ≤ 50 ms and no bot failed. \
        Equal to the largest tested count ({max_tested}) means the limit was not reached — a lower bound, not a maximum."
        )),
    );
    for (imp, runs) in sustain {
        let mut best = 0usize;
        for &c in &p.counts {
            let all: Vec<bool> = runs.iter().filter(|r| r.0 == c).map(|r| r.1).collect();
            if !all.is_empty() && all.iter().all(|x| *x) {
                best = best.max(c);
            } else {
                break;
            }
        }
        ctx.rec.add("players_max_sustainable", imp, best as f64);
    }
    Ok(())
}

// ---- exploration (end-to-end on-demand generation through a player)

async fn explore(ctx: &mut Ctx, e: &crate::scenario::Explore) -> Result<()> {
    let g = "generation-server";
    let r = e.view_distance as i32;
    for &target in &e.targets {
        let (mut pts, union) = scenario::explore_waypoints(target, r, r);
        // chunks every server must deliver after the first waypoint completed (fixed by geometry)
        let required = union - bot::view_chunks(0, 0, r, true).len();
        for p in pts.iter_mut() {
            p.0 += e.origin[0];
            p.1 += e.origin[1];
        }
        let n = |s: &str| format!("explore_{target}_{s}");
        let note = format!(
            "One bot is teleported (console `tp`) through {} waypoints (square spiral around chunk {:?}, {} chunks apart, view {}, y {}) and \
             waits at each until every chunk of its view has arrived; measured from the first view complete to the last. \
             Java runs its full pipeline (structures, carvers, features, light); mcrs terrain only (noise, surface, \
             carvers). Not stage-equivalent.",
            pts.len(),
            e.origin,
            r,
            e.view_distance,
            e.fly_y
        );
        ctx.rec.def(&n("chunks_per_s"), &format!("Explore {required} required chunks: chunks/s"), "chunks/s", true, g, Some(&note));
        ctx.rec.def(&n("seconds"), &format!("Explore {required} required chunks: wall time"), "s", false, g, None);
        ctx.rec.def(
            &n("chunks"),
            &format!("Explore {required} required chunks: new chunks actually received"),
            "chunks",
            true,
            g,
            Some("Should equal the required count; more means the server also sent chunks outside the tracked views"),
        );
        ctx.rec.def(&n("cpu_s"), &format!("Explore ≈{target} chunks: server CPU time"), "cpu-s", false, g, None);
        ctx.rec.def(&n("peak_rss_mb"), &format!("Explore ≈{target} chunks: server peak RSS"), "MiB", false, g, None);
        ctx.rec.def(&n("save_s"), &format!("Explore ≈{target} chunks: `save-all flush` afterwards"), "s", false, "lifecycle", None);
        ctx.rec.def(&n("disk_write_mb"), &format!("Explore ≈{target} chunks: bytes written by the server process"), "MiB", false, g, None);
        ctx.rec.def(&n("world_mb"), &format!("Explore ≈{target} chunks: world size on disk after save"), "MiB", false, g, None);
        for rep in 0..ctx.sc.repeats {
            for imp in ctx.order(rep) {
                ctx.load_check("explore", "before");
                let (mut s, sampler, _, name) = match ctx.launch(imp, &format!("explore-{target}"), e.view_distance, None).await {
                    Ok(x) => x,
                    Err(err) => {
                        ctx.rec.fail(&n("chunks_per_s"), imp, &format!("{err:#}"));
                        continue;
                    }
                };
                tokio::time::sleep(Duration::from_secs(5)).await;
                let plan = Plan::Waypoints {
                    pts: pts.clone(),
                    y: e.fly_y,
                    step: e.step,
                    every_ticks: e.move_interval_ticks,
                    timeout: Duration::from_secs(e.waypoint_timeout_s),
                    teleport: true,
                };
                let t_bot = Instant::now();
                let b = spawn_bot(ctx.sc.port, "Explorer", e.view_distance, plan, true);
                // wait for the spawn view, then teleport waypoint by waypoint (console `tp`)
                let mut drive_err = None;
                match wait_state(
                    &b.live,
                    &[bot::STATE_VIEW_COMPLETE, bot::STATE_FAILED, bot::STATE_CLOSED],
                    Duration::from_secs(e.waypoint_timeout_s),
                )
                .await
                {
                    Some(bot::STATE_VIEW_COMPLETE) => {
                        for (i, (wx, wz)) in pts.iter().enumerate() {
                            let cmd = format!("tp Explorer {} {} {}", wx * 16 + 8, e.fly_y, wz * 16 + 8);
                            if let Err(err) = s.send(&cmd) {
                                drive_err = Some(format!("{err:#}"));
                                break;
                            }
                            let end = Instant::now() + Duration::from_secs(e.waypoint_timeout_s);
                            while b.live.waypoint.load(Ordering::Relaxed) <= i as u64 {
                                let st = b.live.state.load(Ordering::Relaxed);
                                if st == bot::STATE_FAILED || st == bot::STATE_CLOSED || Instant::now() > end {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(5)).await;
                            }
                            if b.live.waypoint.load(Ordering::Relaxed) <= i as u64 {
                                drive_err = Some(format!("waypoint {i} {:?} not completed", (wx, wz)));
                                break;
                            }
                        }
                    }
                    other => drive_err = Some(format!("initial view not complete (state {other:?})")),
                }
                let rep_bot = if drive_err.is_some() {
                    let mut r = stop_bot(b).await;
                    if r.error.is_none() {
                        r.error = drive_err;
                    }
                    r
                } else {
                    match tokio::time::timeout(Duration::from_secs(30), b.join).await {
                        Ok(Ok(r)) => r,
                        _ => BotReport { error: Some("explore bot did not finish".into()), ..Default::default() },
                    }
                };
                ctx.save_raw(&format!("{name}-explorer"), &rep_bot);
                let mut window = None;
                if rep_bot.error.is_none() && rep_bot.waypoints.len() == pts.len() {
                    let a = &rep_bot.waypoints[0];
                    let z = rep_bot.waypoints.last().expect("non-empty");
                    let secs = z.complete_s - a.complete_s;
                    let chunks = (z.unique_chunks_total - a.unique_chunks_total) as f64;
                    ctx.rec.add(&n("chunks_per_s"), imp, required as f64 / secs);
                    ctx.rec.add(&n("seconds"), imp, secs);
                    ctx.rec.add(&n("chunks"), imp, chunks);
                    window = Some((a.complete_s, z.complete_s));
                    ctx.log(&format!(
                        "explore {target} {}: {chunks} new chunks received ({required} required) in {secs:.2}s (union {union})",
                        imp.name()
                    ));
                } else {
                    ctx.rec.fail(&n("chunks_per_s"), imp, rep_bot.error.as_deref().unwrap_or("incomplete"));
                    ctx.log(&format!("explore {target} {} failed: {:?}", imp.name(), rep_bot.error));
                }
                match save_flush(&mut s).await {
                    Ok(d) => ctx.rec.add(&n("save_s"), imp, d),
                    Err(err) => ctx.rec.fail(&n("save_s"), imp, &format!("{err:#}")),
                }
                let world = s.opts.dir.join("world");
                let stt = sampler.started;
                let (_, samples) = ctx.finish(s, sampler, &name, true).await;
                ctx.rec.add(&n("world_mb"), imp, procmon::dir_size(&world) as f64 / MB);
                if let Some(u) = procmon::usage(&samples, 0.0, f64::MAX) {
                    ctx.rec.add(&n("peak_rss_mb"), imp, u.hwm_mb.max(u.rss_max_mb));
                    ctx.rec.add(&n("disk_write_mb"), imp, u.disk_write_bytes as f64 / MB);
                    ctx.note_noise("explore", &u);
                }
                if let Some((a, z)) = window {
                    // bot times are relative to its spawn (t_bot); map them onto the sampler clock
                    let off = Ctx::rel(stt, t_bot);
                    if let Some(u) = procmon::usage(&samples, off + a, off + z) {
                        ctx.rec.add(&n("cpu_s"), imp, u.cpu_seconds);
                    }
                }
                let _ = std::fs::remove_dir_all(ctx.servers_dir.join(&name));
            }
        }
    }
    Ok(())
}

// ---- mcrs pre-generation

async fn pregen(ctx: &mut Ctx, p: &crate::scenario::Pregen) -> Result<()> {
    let g = "generation-server";
    for &target in &p.targets {
        let r = scenario::pregen_radius(target);
        let total = (2 * r + 1) * (2 * r + 1);
        for &t in &p.threads {
            let n = |s: &str| format!("pregen_{target}_t{t}_{s}");
            let note = format!(
                "mcrs `mcrs:pregen/start` radius {r} = {total} chunks, `--threads {t}`; terrain only, saved to disk. \
                 Vanilla has no pre-generation command (see explore_* for an end-to-end comparison)."
            );
            ctx.rec.def(&n("chunks_per_s"), &format!("Pregen {total} chunks, {t} thread(s)"), "chunks/s", true, g, Some(&note));
            ctx.rec.def(&n("cpu_s"), &format!("Pregen {total} chunks, {t} thr: CPU time"), "cpu-s", false, g, None);
            ctx.rec.def(&n("peak_rss_mb"), &format!("Pregen {total} chunks, {t} thr: peak RSS"), "MiB", false, g, None);
            ctx.rec.def(&n("disk_write_mb"), &format!("Pregen {total} chunks, {t} thr: bytes written"), "MiB", false, g, None);
            ctx.rec.def(&n("world_mb"), &format!("Pregen {total} chunks, {t} thr: world size"), "MiB", false, g, None);
            let na = "vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)";
            for m in ["chunks_per_s", "cpu_s", "peak_rss_mb", "disk_write_mb", "world_mb"] {
                ctx.rec.na(&n(m), Impl::Java, na);
            }
            if !ctx.sc.implementations.contains(&Impl::Rust) {
                continue;
            }
            for _rep in 0..ctx.sc.repeats {
                ctx.load_check("pregen", "before");
                let (mut s, sampler, _, name) = match ctx.launch(Impl::Rust, &format!("pregen-{target}-t{t}"), 2, Some(t)).await {
                    Ok(x) => x,
                    Err(e) => {
                        ctx.rec.fail(&n("chunks_per_s"), Impl::Rust, &format!("{e:#}"));
                        continue;
                    }
                };
                tokio::time::sleep(Duration::from_secs(5)).await;
                let t0 = Instant::now();
                let start = s
                    .rpc(
                        "mcrs:pregen/start",
                        Some(json!({"dimension": "minecraft:overworld", "center_x": 0, "center_z": 0, "radius_chunks": r})),
                    )
                    .await;
                let mut result = Err(anyhow!("pregen did not start"));
                if let Ok(v) = &start {
                    let id = v["id"].as_u64().unwrap_or(0);
                    let deadline = Instant::now() + Duration::from_secs(p.timeout_s);
                    loop {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        match s.rpc("mcrs:pregen/status", Some(json!({"id": id}))).await {
                            Ok(st) if st["state"] == "done" => {
                                result = Ok((t0.elapsed().as_secs_f64(), st));
                                break;
                            }
                            Ok(st) if st["state"] == "cancelled" => {
                                result = Err(anyhow!("pregen cancelled: {st}"));
                                break;
                            }
                            Ok(_) => {}
                            Err(e) => {
                                result = Err(e);
                                break;
                            }
                        }
                        if Instant::now() > deadline {
                            result = Err(anyhow!("pregen timeout"));
                            break;
                        }
                    }
                } else if let Err(e) = start {
                    result = Err(e);
                }
                let t1 = Instant::now();
                let save = save_flush(&mut s).await;
                let world = s.opts.dir.join("world");
                let stt = sampler.started;
                let (_, samples) = ctx.finish(s, sampler, &name, true).await;
                match result {
                    Ok((secs, st)) => {
                        let done = st["done"].as_f64().unwrap_or(total as f64);
                        ctx.rec.add(&n("chunks_per_s"), Impl::Rust, done / secs);
                        ctx.save_raw(&format!("{name}-status"), &st);
                        ctx.log(&format!(
                            "pregen {total} t{t}: {secs:.2}s ({:.1} chunks/s), server-reported {}",
                            done / secs,
                            st["chunks_per_sec"]
                        ));
                    }
                    Err(e) => ctx.rec.fail(&n("chunks_per_s"), Impl::Rust, &format!("{e:#}")),
                }
                if let Err(e) = save {
                    ctx.log(&format!("save after pregen failed: {e:#}"));
                }
                ctx.rec.add(&n("world_mb"), Impl::Rust, procmon::dir_size(&world) as f64 / MB);
                if let Some(u) = procmon::usage(&samples, Ctx::rel(stt, t0), Ctx::rel(stt, t1)) {
                    ctx.rec.add(&n("cpu_s"), Impl::Rust, u.cpu_seconds);
                    ctx.note_noise("pregen", &u);
                }
                if let Some(u) = procmon::usage(&samples, 0.0, f64::MAX) {
                    ctx.rec.add(&n("peak_rss_mb"), Impl::Rust, u.hwm_mb.max(u.rss_max_mb));
                    ctx.rec.add(&n("disk_write_mb"), Impl::Rust, u.disk_write_bytes as f64 / MB);
                }
                let _ = std::fs::remove_dir_all(ctx.servers_dir.join(&name));
            }
        }
    }
    Ok(())
}

// ---- generation correctness (mcrs server output vs vanilla kernel)

fn parse_rate(out: &str, kind: &str) -> Option<(u64, u64)> {
    let line = out.lines().find(|l| l.starts_with(&format!("{kind}\t")))?;
    let i = line.find('(')?;
    let j = line.find(')')?;
    let (a, b) = line[i + 1..j].split_once('/')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

async fn correctness(ctx: &mut Ctx, c: &crate::scenario::Correctness) -> Result<()> {
    let g = "correctness";
    let r = c.radius;
    let side = 2 * r + 1;
    let note = format!(
        "mcrs pregen output read back from its region files (persisted status minecraft:terrain) vs vanilla `terrain` status from \
         the real DedicatedServer chunk pipeline (tools/java-extractor oracle), {n} chunks around (0,0), compared by \
         mc-worldgen-diff. Vanilla terrain = noise + surface + carvers + structure terrain adaptation (beardifier); every block \
         that differs comes from a stage the measured mcrs build does not implement (carvers and beardifier at the measured git HEAD).",
        n = side * side
    );
    for (m, l) in [("blocks", "block states"), ("biomes", "biome cells"), ("heightmaps", "heightmap columns")] {
        ctx.rec.def(&format!("gen_exact_{m}_pct"), &format!("Terrain-status {l} identical to vanilla"), "%", true, g, Some(&note));
        ctx.rec.na(&format!("gen_exact_{m}_pct"), Impl::Java, "reference (vanilla pipeline)");
    }
    if !ctx.sc.implementations.contains(&Impl::Rust) {
        return Ok(());
    }
    let base = ctx.repo.join("run/bench/correctness");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base)?;
    let (rust_dir, java_dir) = (base.join("rust"), base.join("java-terrain"));
    // vanilla reference: real server pipeline at status terrain (own port from the bench range)
    ctx.log("correctness: vanilla terrain oracle");
    let o = Command::new(ctx.repo.join("tools/java-extractor/run.sh"))
        .env("MCRS_ORACLE_PORT", (ctx.sc.port + 4).to_string())
        .args(["worldgen", "--seed", &ctx.sc.seed, "--dimension", "minecraft:overworld", "--status", "terrain"])
        .args(["--x0", &(-r).to_string(), "--z0", &(-r).to_string(), "--x1", &r.to_string(), "--z1", &r.to_string(), "--out"])
        .arg(&java_dir)
        .output()?;
    let _ = std::fs::write(ctx.raw.join("correctness-oracle.log"), [o.stdout.as_slice(), b"\n--- stderr\n", o.stderr.as_slice()].concat());
    if !o.status.success() {
        bail!("vanilla oracle failed (see raw correctness-oracle.log)");
    }
    let (mut s, sampler, _, name) = ctx.launch(Impl::Rust, "correctness", 2, None).await?;
    let v = s
        .rpc("mcrs:pregen/start", Some(json!({"dimension": "minecraft:overworld", "center_x": 0, "center_z": 0, "radius_chunks": r})))
        .await?;
    let id = v["id"].as_u64().unwrap_or(0);
    let deadline = Instant::now() + Duration::from_secs(1200);
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let st = s.rpc("mcrs:pregen/status", Some(json!({"id": id}))).await?;
        if st["state"] == "done" {
            break;
        }
        if Instant::now() > deadline {
            bail!("pregen for correctness timed out");
        }
    }
    save_flush(&mut s).await?;
    let world = s.opts.dir.join("world");
    let _ = ctx.finish(s, sampler, &name, true).await;
    let jkeys = crate::regiondump::heightmap_keys(&java_dir.join("c.0.0.nbt"))?;
    let region = world.join("dimensions/minecraft/overworld/region");
    let sum = crate::regiondump::dump(&region, -r, -r, r, r, &rust_dir, &jkeys)?;
    // compare only heightmaps present on both sides (the comparator requires equal sets)
    let rkeys = crate::regiondump::heightmap_keys(&rust_dir.join("c.0.0.nbt"))?;
    let common: Vec<String> = jkeys.iter().filter(|k| rkeys.contains(k)).cloned().collect();
    crate::regiondump::filter_heightmaps(&java_dir, &common)?;
    crate::regiondump::filter_heightmaps(&rust_dir, &common)?;
    let out = Command::new(&ctx.worldgen_diff).arg(&java_dir).arg(&rust_dir).output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let _ = std::fs::write(ctx.raw.join("correctness-diff.txt"), format!("{text}\n--- stderr\n{}", String::from_utf8_lossy(&out.stderr)));
    ctx.save_raw("correctness-dump-summary", &json!({"rust": sum, "vanilla_heightmaps": jkeys, "compared_heightmaps": common}));
    for m in ["blocks", "biomes", "heightmaps"] {
        match parse_rate(&text, m) {
            Some((eq, tot)) if tot > 0 => ctx.rec.add(&format!("gen_exact_{m}_pct"), Impl::Rust, eq as f64 * 100.0 / tot as f64),
            _ => ctx.rec.fail(&format!("gen_exact_{m}_pct"), Impl::Rust, "comparator produced no rate (see raw correctness-diff.txt)"),
        }
    }
    ctx.log(&format!("correctness: {}", text.lines().rev().take(4).collect::<Vec<_>>().join(" | ")));
    let _ = std::fs::remove_dir_all(ctx.servers_dir.join(&name));
    Ok(())
}
