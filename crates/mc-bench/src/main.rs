//! `mcrs-bench`: Java-vs-Rust benchmark harness for mcrs. See docs/benchmarks.md.
#![recursion_limit = "512"]

mod bot;
mod kernel;
mod mgmt;
mod pbot;
mod persona;
mod physics;
mod procmon;
mod qa;
mod realistic;
mod regiondump;
mod report;
mod results;
mod scenario;
mod server;
mod stats;
mod svg;
mod sysinfo;
mod workloads;
mod world;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::results::{Impl, ResultFile, SCHEMA};

const USAGE: &str = "\
mcrs-bench — Java-vs-Rust benchmark harness for mcrs (docs/benchmarks.md)

  mcrs-bench run <scenario.toml> [--out DIR] [--server-jar JAR] [--mcrs BIN] [--mcrs-source TEXT] [--java BIN] [--only java|rust]
  mcrs-bench report [--dir DIR] --prefix NAME
  mcrs-bench gen-kernel --vanilla JAR --seed S --threads T --chunks N [--reps R] [--warmups W] [--dim D] [--stages noise-surface|terrain]
  mcrs-bench bots --port P [--host H] [--count N] [--view V] [--secs S] [--walk]
  mcrs-bench region-dump REGION_DIR X0 Z0 X1 Z1 OUT_DIR [HEIGHTMAP,...]
  mcrs-bench rpc --port P --secret S METHOD [JSON_PARAMS]
  mcrs-bench sysinfo
  mcrs-bench soak --impl java|rust [--minutes M] [--mix explorer=4,miner=4,...] [--storm-every S] [--storm-size N]
                  [--restart-at F] [--kill-at F] [--view V] [--sim S] [--seed SEED] [--port P] [--mgmt-port P]
                  [--cpus LIST] [--memory-max 6G] [--java-args ARGS] [--sample-every S] [--out DIR] [--keep-world] [--count-entities]
  mcrs-bench qa-compare JAVA_SUMMARY.json RUST_SUMMARY.json
  mcrs-bench realistic-derive RAW_RUN_DIR bench-results/realistic-realistic.json
";

struct Args(Vec<String>);

impl Args {
    fn opt(&mut self, k: &str) -> Option<String> {
        let i = self.0.iter().position(|a| a == k)?;
        if i + 1 >= self.0.len() {
            return None;
        }
        let v = self.0.remove(i + 1);
        self.0.remove(i);
        Some(v)
    }
    fn flag(&mut self, k: &str) -> bool {
        match self.0.iter().position(|a| a == k) {
            Some(i) => {
                self.0.remove(i);
                true
            }
            None => false,
        }
    }
    fn num<T: std::str::FromStr>(&mut self, k: &str, d: T) -> Result<T> {
        match self.opt(k) {
            Some(v) => v.parse().map_err(|_| anyhow!("invalid value for {k}: {v}")),
            None => Ok(d),
        }
    }
}

fn repo_root() -> PathBuf {
    let mut p = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if p.join("AGENTS.md").exists() && p.join("crates").is_dir() {
            return p;
        }
        if !p.pop() {
            return std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        }
    }
}

fn main() -> Result<()> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv[0] == "-h" || argv[0] == "--help" {
        print!("{USAGE}");
        return Ok(());
    }
    let cmd = argv.remove(0);
    let mut a = Args(argv);
    match cmd.as_str() {
        "run" => tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run(a)),
        "report" => {
            let dir = PathBuf::from(a.opt("--dir").unwrap_or_else(|| "bench-results".into()));
            let prefix = a.opt("--prefix").ok_or_else(|| anyhow!("--prefix NAME is required"))?;
            let p = report::generate(&dir, &prefix)?;
            println!("{}", p.display());
            Ok(())
        }
        "gen-kernel" => {
            let vanilla = PathBuf::from(a.opt("--vanilla").ok_or_else(|| anyhow!("--vanilla required"))?);
            let seed: i64 = a.num("--seed", 12345)?;
            let threads: usize = a.num("--threads", 1)?;
            let chunks: usize = a.num("--chunks", 256)?;
            let reps: usize = a.num("--reps", 3)?;
            let warmups: usize = a.num("--warmups", 1)?;
            let dim = a.opt("--dim").unwrap_or_else(|| "minecraft:overworld".into());
            let stages = a.opt("--stages").unwrap_or_else(|| "noise-surface".into());
            kernel::bench(&vanilla, &dim, seed, threads, chunks, reps, warmups, &stages)
        }
        "bots" => tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(bots(a)),
        "rpc" => tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async move {
            let port: u16 = a.num("--port", 25681)?;
            let secret = a.opt("--secret").ok_or_else(|| anyhow!("--secret required"))?;
            let method = a.0.first().cloned().ok_or_else(|| anyhow!("usage: rpc --port P --secret S METHOD [JSON params]"))?;
            let params = a.0.get(1).map(|p| serde_json::from_str::<Value>(p)).transpose()?;
            let mut m = mgmt::Mgmt::connect(port, &secret).await?;
            println!("{}", serde_json::to_string_pretty(&m.call(&method, params, Duration::from_secs(30)).await?)?);
            Ok(())
        }),
        "region-dump" => {
            if a.0.len() < 6 {
                bail!("usage: region-dump REGION_DIR X0 Z0 X1 Z1 OUT_DIR [HEIGHTMAP,...]");
            }
            let p = |s: &str| s.parse::<i32>().map_err(|_| anyhow!("bad coordinate {s}"));
            let hm: Vec<String> = a.0.get(6).map(|s| s.split(',').map(str::to_owned).collect()).unwrap_or_default();
            let s = regiondump::dump(Path::new(&a.0[0]), p(&a.0[1])?, p(&a.0[2])?, p(&a.0[3])?, p(&a.0[4])?, Path::new(&a.0[5]), &hm)?;
            println!("{}", serde_json::to_string_pretty(&s)?);
            Ok(())
        }
        "soak" => tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(soak(a)),
        "realistic-derive" => {
            if a.0.len() < 2 {
                bail!("usage: realistic-derive RAW_RUN_DIR SUITE_JSON");
            }
            let n = realistic::derive(Path::new(&a.0[0]), Path::new(&a.0[1]))?;
            println!("added {n} derived metrics");
            Ok(())
        }
        "qa-compare" => {
            if a.0.len() < 2 {
                bail!("usage: qa-compare JAVA_SUMMARY.json RUST_SUMMARY.json");
            }
            print!("{}", qa::compare(Path::new(&a.0[0]), Path::new(&a.0[1]))?);
            Ok(())
        }
        "sysinfo" => {
            let root = repo_root();
            println!("{}", serde_json::to_string_pretty(&sysinfo::collect(&root, &root, "java"))?);
            println!("{}", sysinfo::load_snapshot());
            Ok(())
        }
        _ => {
            eprint!("{USAGE}");
            bail!("unknown command {cmd}")
        }
    }
}

async fn bots(mut a: Args) -> Result<()> {
    let port: u16 = a.num("--port", 25680)?;
    let host = a.opt("--host").unwrap_or_else(|| "127.0.0.1".into());
    let count: usize = a.num("--count", 1)?;
    let view: u8 = a.num("--view", 8)?;
    let secs: u64 = a.num("--secs", 20)?;
    let walk = a.flag("--walk");
    let (tx, rx) = tokio::sync::watch::channel(false);
    let mut hs = Vec::new();
    let mut lives = Vec::new();
    for i in 0..count {
        let plan = if walk {
            bot::Plan::Walk { heading_deg: 360.0 * i as f64 / count as f64, speed: 0.5, y: 300.0, every_ticks: 10, climb: true }
        } else {
            bot::Plan::Idle
        };
        let cfg =
            bot::BotConfig { host: host.clone(), port, name: format!("Bot{i}"), view_distance: view, plan, desired_chunks_per_tick: 64.0 };
        let live = Arc::new(bot::BotLive::default());
        lives.push(live.clone());
        hs.push(tokio::spawn(bot::run_bot(cfg, live, rx.clone(), false)));
    }
    tokio::time::sleep(Duration::from_secs(secs)).await;
    let _ = tx.send(true);
    let mut reps = Vec::new();
    for h in hs {
        reps.push(h.await?);
    }
    println!("{}", serde_json::to_string_pretty(&reps)?);
    Ok(())
}

async fn soak(mut a: Args) -> Result<()> {
    let root = repo_root();
    let imp = match a.opt("--impl").as_deref() {
        Some("java") => Impl::Java,
        Some("rust") => Impl::Rust,
        _ => bail!("--impl java|rust is required"),
    };
    let self_exe = std::env::current_exe()?;
    let bin_dir = self_exe.parent().ok_or_else(|| anyhow!("no exe dir"))?.to_path_buf();
    let mix = qa::parse_mix(
        &a.opt("--mix").unwrap_or_else(|| "explorer=4,miner=4,builder=4,fighter=4,redstoner=2,chatter=3,afk=2,churn=3".into()),
    )?;
    let opts = qa::SoakOpts {
        imp,
        minutes: a.num("--minutes", 60.0)?,
        mix,
        storm_every_s: a.num("--storm-every", 600)?,
        storm_size: a.num("--storm-size", 20)?,
        restart_at: a.opt("--restart-at").map(|v| v.parse()).transpose().map_err(|_| anyhow!("bad --restart-at"))?,
        kill_at: a.opt("--kill-at").map(|v| v.parse()).transpose().map_err(|_| anyhow!("bad --kill-at"))?,
        view: a.num("--view", 10)?,
        sim: a.num("--sim", 10)?,
        seed: a.opt("--seed").unwrap_or_else(|| "12345".into()),
        port: a.num("--port", 25720)?,
        mgmt_port: a.num("--mgmt-port", 25721)?,
        cpus: a.opt("--cpus"),
        memory_max: a.opt("--memory-max"),
        java: a.opt("--java").unwrap_or_else(|| "/usr/bin/java".into()),
        java_args: a.opt("--java-args").unwrap_or_else(|| "-Xmx4G".into()).split_whitespace().map(str::to_owned).collect(),
        server_jar: std::fs::canonicalize(a.opt("--server-jar").unwrap_or_else(|| root.join("server.jar").to_string_lossy().into_owned()))
            .context("server.jar not found")?,
        mcrs_bin: PathBuf::from(a.opt("--mcrs").unwrap_or_else(|| bin_dir.join("mcrs").to_string_lossy().into_owned())),
        out: PathBuf::from(a.opt("--out").unwrap_or_else(|| root.join("bench-results/raw").to_string_lossy().into_owned())),
        work: root.join("run/bench-qa"),
        sample_s: a.num("--sample-every", 15)?,
        keep_world: a.flag("--keep-world"),
        label: a.opt("--label").unwrap_or_else(|| "qa soak — shared machine".into()),
        count_entities: a.flag("--count-entities"),
    };
    std::fs::create_dir_all(&opts.work)?;
    let p = qa::soak(opts).await?;
    println!("{}", p.display());
    Ok(())
}

fn sha256_file(p: &Path) -> Option<String> {
    let o = std::process::Command::new("sha256sum").arg(p).output().ok()?;
    String::from_utf8_lossy(&o.stdout).split_whitespace().next().map(str::to_owned)
}

async fn run(mut a: Args) -> Result<()> {
    let scenario_path = PathBuf::from(a.0.first().cloned().ok_or_else(|| anyhow!("usage: run <scenario.toml>"))?);
    a.0.remove(0);
    let root = repo_root();
    let mut sc = scenario::load(&scenario_path)?;
    let out_dir = PathBuf::from(a.opt("--out").unwrap_or_else(|| root.join("bench-results").to_string_lossy().into_owned()));
    let server_jar = std::fs::canonicalize(a.opt("--server-jar").unwrap_or_else(|| root.join("server.jar").to_string_lossy().into_owned()))
        .context("server.jar not found")?;
    let self_exe = std::env::current_exe()?;
    let bin_dir = self_exe.parent().ok_or_else(|| anyhow!("no exe dir"))?.to_path_buf();
    let mcrs_bin = PathBuf::from(a.opt("--mcrs").unwrap_or_else(|| bin_dir.join("mcrs").to_string_lossy().into_owned()));
    let java = a.opt("--java").unwrap_or_else(|| "/usr/bin/java".into());
    let mcrs_source = a.opt("--mcrs-source").unwrap_or_else(|| "not recorded (run through tools/bench/run.sh to record it)".into());
    if let Some(only) = a.opt("--only") {
        sc.implementations = match only.as_str() {
            "java" => vec![Impl::Java],
            "rust" => vec![Impl::Rust],
            o => bail!("--only java|rust, got {o}"),
        };
    }
    if sc.implementations.contains(&Impl::Rust) && !mcrs_bin.exists() {
        bail!("mcrs binary not found at {} (cargo build --release -p mc-server)", mcrs_bin.display());
    }
    let worldgen_diff = bin_dir.join("mc-worldgen-diff");
    let run_id = format!("{}-{}", sc.name, chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let started = chrono::Local::now();
    let mut ctx = workloads::Ctx::new(
        sc.clone(),
        root.clone(),
        out_dir.clone(),
        run_id.clone(),
        server_jar.clone(),
        mcrs_bin.clone(),
        java.clone(),
        self_exe,
        worldgen_diff,
    )?;
    ctx.log(&format!("run {run_id}: scenario {}, scope memory limits: {}", scenario_path.display(), ctx.use_scope));
    if sc.implementations.contains(&Impl::Java) {
        server::prepare_java_cache(&java, &server_jar, &ctx.java_cache)?;
    }
    let hw = sysinfo::collect(&root, &out_dir, &java);
    std::fs::write(ctx.raw.join("sysinfo.json"), serde_json::to_string_pretty(&hw)?)?;
    std::fs::copy(&scenario_path, ctx.raw.join("scenario.toml"))?;
    ctx.load_check_public("run", "before");
    workloads::run_all(&mut ctx).await?;
    ctx.load_check_public("run", "after");
    let finished = chrono::Local::now();
    std::fs::write(ctx.raw.join("commands.txt"), ctx.commands.join("\n") + "\n")?;
    std::fs::write(ctx.raw.join("machine-load.json"), serde_json::to_string_pretty(&ctx.loads)?)?;

    // ---- conditions shared by every suite file
    let busy: Vec<f64> = ctx.loads.iter().filter_map(|l| l["host_busy_cores_3s"].as_f64()).collect();
    let l1: Vec<f64> = ctx.loads.iter().filter_map(|l| l["loadavg"][0].as_f64()).collect();
    let mm = |v: &[f64]| -> String {
        if v.is_empty() {
            "?".into()
        } else {
            format!("{:.1}–{:.1}", v.iter().copied().fold(f64::INFINITY, f64::min), v.iter().copied().fold(f64::NEG_INFINITY, f64::max))
        }
    };
    let load_summary = format!(
        "host busy cores sampled before each run (3 s, includes other agents): {}; 1-min loadavg {} on {} CPUs; noisy (>{} background cores) during: {}",
        mm(&busy),
        mm(&l1),
        procmon::num_cpus(),
        sc.noisy_background_cores,
        if ctx.noisy_workloads.is_empty() { "none".to_owned() } else { ctx.noisy_workloads.join(", ") }
    );
    let mut props =
        server::base_properties(&sc.seed, sc.view_distance, sc.simulation_distance, sc.port, sc.mgmt_port, "<random 40-char secret>");
    props.insert("view-distance".into(), "<per workload>".into());
    let memory_limit = match (&sc.memory_max, ctx.use_scope) {
        (Some(m), true) => {
            format!("systemd user scope MemoryMax={m}, MemorySwapMax=0 (both servers); Java heap {}", sc.java_args.join(" "))
        }
        (Some(m), false) => format!("requested MemoryMax={m} but systemd-run --user --scope is unavailable: NO cgroup limit applied"),
        (None, _) => "none".into(),
    };
    let conditions = json!({
        "label": sc.label,
        "scenario": sc.name,
        "run_id": run_id,
        "started": started.to_rfc3339(),
        "finished": finished.to_rfc3339(),
        "duration_s": (finished - started).num_milliseconds() as f64 / 1000.0,
        "hardware": hw,
        "seed": sc.seed,
        "repeats": sc.repeats,
        "server_cpus": sc.server_cpus,
        "bench_cpus": sc.bench_cpus,
        "memory_limit": memory_limit,
        "java_args": sc.java_args,
        "server_jar": format!("{} (sha256 {})", server_jar.display(), sha256_file(&server_jar).unwrap_or_default()),
        "mcrs_binary": format!(
            "{} (release profile, built {}, sha256 {}, --threads {}) — built from the shared working tree, which other agents were editing; see hardware.git",
            mcrs_bin.display(),
            std::fs::metadata(&mcrs_bin).and_then(|m| m.modified()).map(|t| chrono::DateTime::<chrono::Local>::from(t).to_rfc3339()).unwrap_or_default(),
            sha256_file(&mcrs_bin).unwrap_or_default(),
            sc.mcrs_threads.map(|t| t.to_string()).unwrap_or_else(|| "default = available CPUs".into())
        ),
        "server_properties": props,
        "mcrs_source": mcrs_source,
        "mcrs_toml": workloads::MCRS_TOML,
        "bot_behaviour": "offline-mode login, ClientInformation with the workload's view distance, answers keep-alive/ping/teleport, \
    chunk_batch_received with desired_chunks_per_tick = 64; client_tick_end every tick; walking bots start after their initial view arrived and send move_player_pos every \
    move_interval_ticks ticks (default 10 = 2 Hz, 5 blocks per packet = 10 blocks/s) at y = fly_y in creative flight; the \
    walking bots are first teleported (console `tp`) to (0.5, fly_y, 0.5) so both servers see identical paths; the explorer is \
    teleported with console `tp` through waypoints around chunk explore.origin; chunk packets are not decoded beyond their coordinates",
        "load_summary": load_summary,
        "noisy_workloads": ctx.noisy_workloads,
        "noisy_threshold_cores": sc.noisy_background_cores,
        "command_lines": ctx.commands,
        "raw_dir": format!("bench-results/raw/{run_id}"),
    });
    let caveats = "mcrs may implement only part of the game at the measured source (see conditions.mcrs_source and \
docs/STATUS.md for that commit); the official server always does all of its work in the same runs. Rows marked as stage-equivalent (generation kernel, correctness) compare identical work; every other row compares a complete \
server against a partial one. MSPT percentiles are computed differently per side (Java `tick query` 100-tick windows vs \
mcrs:metrics 1200-tick window). The machine was shared with other agents' builds and tests while measuring.";
    let suites: &[(&str, &str, &[&str])] = &[
        ("generation", "World generation throughput", &["generation-kernel", "generation-server"]),
        ("correctness", "World generation correctness", &["correctness"]),
        ("join", "Chunk loading latency for joining players", &["join"]),
        ("tick", "TPS / MSPT idle and with players", &["tick-idle", "players"]),
        ("network", "Network bandwidth", &["network"]),
        ("lifecycle", "Startup, save and stop", &["lifecycle"]),
        (
            "realistic",
            "Realistic persona workloads",
            &["realistic-v10", "realistic-v32", "realistic-v8", "realistic-v12", "realistic-v16", "realistic-lifecycle"],
        ),
    ];
    let all = ctx.rec.metrics();
    std::fs::create_dir_all(&out_dir)?;
    for (suite, title, groups) in suites {
        let ms: Vec<_> = all.iter().filter(|m| m.group.as_deref().is_some_and(|g| groups.contains(&g))).cloned().collect();
        if ms.is_empty() {
            continue;
        }
        let f = ResultFile {
            schema: SCHEMA.into(),
            suite: (*suite).into(),
            title: Some(format!("{title} — {}", sc.label)),
            description: Some(format!("mcrs-bench scenario `{}`, run {run_id}", sc.name)),
            timestamp: Some(finished.to_rfc3339()),
            conditions: conditions.clone(),
            metrics: ms,
            series: if *suite == "realistic" { ctx.series.clone() } else { vec![] },
            notes: Some(caveats.into()),
        };
        let path = out_dir.join(format!("{}-{suite}.json", sc.name));
        std::fs::write(&path, serde_json::to_string_pretty(&f)?)?;
        ctx.log(&format!("wrote {}", path.display()));
    }
    let r = report::generate(&out_dir, &sc.name)?;
    ctx.log(&format!("report {}", r.display()));
    Ok(())
}
