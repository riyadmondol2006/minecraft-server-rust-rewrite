//! Real-user QA soak: runs a fleet of persona bots against one server implementation for a long
//! session (with a clean restart and a kill -9 crash recovery mid-session), samples resources and
//! tick health, scans the console log, and writes a JSON summary that `qa-compare` turns into a
//! Java-vs-mcrs report. Shared helpers here are also used by the realistic benchmark workload.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::pbot::{self, PCfg, PStats, Phase};
use crate::persona::Kind;
use crate::procmon::{self, Sample, Sampler};
use crate::results::Impl;
use crate::server::{self, Server, ServerOpts};

// ------------------------------------------------------------------ fleet

pub struct FleetBot {
    pub stats: Arc<Mutex<PStats>>,
    pub join: tokio::task::JoinHandle<()>,
}

pub struct Fleet {
    pub ctrl: watch::Sender<Phase>,
    pub bots: Vec<FleetBot>,
    pub host: String,
    pub port: u16,
    pub seed: u64,
    pub view: u8,
}

/// `explorer=4,miner=2,...` → [(Kind, n)].
pub fn parse_mix(s: &str) -> Result<Vec<(Kind, usize)>> {
    let mut v = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (k, n) = part.split_once('=').ok_or_else(|| anyhow!("mix entry `{part}` is not kind=count"))?;
        let kind = Kind::parse(k.trim()).ok_or_else(|| anyhow!("unknown persona `{k}`"))?;
        v.push((kind, n.trim().parse().map_err(|_| anyhow!("bad count in `{part}`"))?));
    }
    Ok(v)
}

/// Deterministic names: `<Prefix><index>` per kind.
pub fn names_for(mix: &[(Kind, usize)]) -> Vec<(String, Kind, u32)> {
    let mut out = Vec::new();
    for &(k, n) in mix {
        for i in 0..n {
            out.push((format!("{}{}", k.prefix(), i), k, i as u32));
        }
    }
    out
}

/// Split `total` players over persona weights (largest remainder; deterministic).
pub fn mix_for_count(weights: &[(Kind, f64)], total: usize) -> Vec<(Kind, usize)> {
    let sum: f64 = weights.iter().map(|w| w.1).sum();
    if sum <= 0.0 || total == 0 {
        return vec![];
    }
    let mut v: Vec<(Kind, usize, f64)> = weights
        .iter()
        .map(|&(k, w)| {
            let exact = w / sum * total as f64;
            (k, exact.floor() as usize, exact - exact.floor())
        })
        .collect();
    let mut left = total - v.iter().map(|x| x.1).sum::<usize>();
    let mut order: Vec<usize> = (0..v.len()).collect();
    order.sort_by(|&a, &b| v[b].2.partial_cmp(&v[a].2).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    for i in order {
        if left == 0 {
            break;
        }
        v[i].1 += 1;
        left -= 1;
    }
    v.into_iter().filter(|x| x.1 > 0).map(|x| (x.0, x.1)).collect()
}

impl Fleet {
    pub fn new(host: &str, port: u16, seed: u64, view: u8) -> Fleet {
        let (tx, _) = watch::channel(Phase::Run);
        Fleet { ctrl: tx, bots: Vec::new(), host: host.into(), port, seed, view }
    }

    pub fn spawn(
        &mut self,
        name: &str,
        kind: Kind,
        index: u32,
        peers: Vec<String>,
        others: Vec<(Kind, u32)>,
        leave_after: Option<Duration>,
    ) {
        let cfg = PCfg {
            host: self.host.clone(),
            port: self.port,
            name: name.into(),
            kind,
            seed: self.seed,
            view: self.view,
            index,
            leave_after,
            peers,
            others,
        };
        let stats = Arc::new(Mutex::new(PStats::default()));
        let rx = self.ctrl.subscribe();
        let s2 = stats.clone();
        let join = tokio::spawn(pbot::run_persona(cfg, s2, rx));
        self.bots.push(FleetBot { stats, join });
    }

    pub fn set(&self, p: Phase) {
        let _ = self.ctrl.send(p);
    }

    pub async fn stop(self) -> Vec<PStats> {
        let _ = self.ctrl.send(Phase::Stop);
        let mut out = Vec::new();
        for b in self.bots {
            let _ = tokio::time::timeout(Duration::from_secs(10), b.join).await;
            out.push(b.stats.lock().unwrap_or_else(|e| e.into_inner()).clone());
        }
        out
    }

    pub fn snapshot(&self) -> Vec<PStats> {
        self.bots.iter().map(|b| b.stats.lock().unwrap_or_else(|e| e.into_inner()).clone()).collect()
    }
}

// ------------------------------------------------------------------ server setup

/// server.properties of a survival server for persona runs (both implementations).
pub fn survival_properties(seed: &str, view: u32, sim: u32, port: u16, mgmt_port: u16, secret: &str) -> BTreeMap<String, String> {
    let mut p = server::base_properties(seed, view, sim, port, mgmt_port, secret);
    p.insert("gamemode".into(), "survival".into());
    p.insert("difficulty".into(), "normal".into());
    p.insert("allow-flight".into(), "false".into());
    p.insert("spawn-protection".into(), "0".into());
    p.insert("op-permission-level".into(), "2".into());
    p
}

/// ops.json (vanilla format) making every bot a level-2 operator (for /give, /tp, /summon, /fill).
pub fn write_ops(dir: &Path, names: &[String]) -> Result<()> {
    let v: Vec<Value> = names
        .iter()
        .map(|n| json!({"uuid": mc_protocol::profile::offline_uuid(n).to_string(), "name": n, "level": 2, "bypassesPlayerLimit": false}))
        .collect();
    std::fs::write(dir.join("ops.json"), serde_json::to_string_pretty(&v)?)?;
    Ok(())
}

// ------------------------------------------------------------------ tick sampling

#[derive(Clone, Debug, Default, Serialize)]
pub struct TickSample {
    /// Seconds since the QA run started.
    pub t: f64,
    pub tps: Option<f64>,
    pub mspt_avg: Option<f64>,
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
    pub players: Option<u32>,
    /// Server-side entity counts by type (`execute if entity @e[type=…]`), when sampled.
    pub entities: BTreeMap<String, u32>,
}

fn num(s: &str) -> Option<f64> {
    s.replace(',', ".").parse().ok()
}

/// `time query gametime` → (instant, ticks).
pub async fn gametime(s: &mut Server) -> Result<(Instant, i64)> {
    let r = Regex::new(r"The game time is (-?\d+) tick").expect("static regex");
    let t = Instant::now();
    let (d, line) = s.command("time query gametime", &r, Duration::from_secs(20)).await?;
    let v: i64 = r.captures(&line).and_then(|c| c[1].parse().ok()).ok_or_else(|| anyhow!("bad gametime reply {line}"))?;
    Ok((t + d, v))
}

/// vanilla `tick query` (implemented identically by mcrs): avg + P50/P95/P99 of the last 100 ticks.
pub async fn tick_query(s: &mut Server) -> Result<(Option<f64>, Option<f64>, Option<f64>, Option<f64>)> {
    let pct = Regex::new(r"Percentiles: P50: ([0-9.,]+)ms P95: ([0-9.,]+)ms P99: ([0-9.,]+)ms\. Sample: (\d+)").expect("static regex");
    let avg_re = Regex::new(r"Average time per tick: ([0-9.,]+)ms").expect("static regex");
    let from = s.line_count();
    let (_, line) = s.command("tick query", &pct, Duration::from_secs(20)).await?;
    let lines = s.lines_since(from);
    let avg = lines.iter().find_map(|l| avg_re.captures(l).and_then(|c| num(&c[1])));
    let c = pct.captures(&line);
    Ok((avg, c.as_ref().and_then(|c| num(&c[1])), c.as_ref().and_then(|c| num(&c[2])), c.as_ref().and_then(|c| num(&c[3]))))
}

/// Entity types whose server-side count the soak samples (natural spawning comparison).
pub const COUNTED: &[&str] = &["zombie", "husk", "skeleton", "creeper", "spider", "enderman", "drowned", "witch", "slime", "item"];

/// vanilla `execute if entity <selector>` → "Test passed, count: N" (0 when the test fails).
pub async fn entity_count(s: &mut Server, selector: &str) -> Option<u32> {
    let r = Regex::new(r"Test (passed, count: (\d+)|failed)").expect("static regex");
    let (_, line) = s.command(&format!("execute if entity {selector}"), &r, Duration::from_secs(5)).await.ok()?;
    let c = r.captures(&line)?;
    Some(c.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0))
}

pub async fn players_online(s: &mut Server) -> Option<u32> {
    let r = Regex::new(r"There are (\d+) of a max").expect("static regex");
    let (_, line) = s.command("list", &r, Duration::from_secs(20)).await.ok()?;
    r.captures(&line).and_then(|c| c[1].parse().ok())
}

// ------------------------------------------------------------------ log scan

#[derive(Clone, Debug, Default, Serialize)]
pub struct LogScan {
    pub lines: u64,
    pub categories: BTreeMap<String, crate::pbot::Counted>,
}

fn normalize(line: &str) -> String {
    // strip our timestamp prefix and the server's own timestamps/thread names, collapse numbers
    let l = line.trim_start().split_once(' ').map_or(line, |x| x.1);
    let re = Regex::new(r"\d+(\.\d+)?").expect("static regex");
    let s = re.replace_all(l, "#").to_string();
    s.chars().take(220).collect()
}

pub fn scan_log(path: &Path, scan: &mut LogScan) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let cats: &[(&str, &str)] = &[
        ("moved_wrongly", r"(?i)moved wrongly"),
        ("moved_too_quickly", r"(?i)moved too quickly"),
        ("cant_keep_up", r"(?i)can't keep up"),
        ("panic_or_exception", r"(?i)panicked|exception|stack backtrace|^\s*at [a-z]+\.|fatal|thread '.*' has overflowed"),
        ("unimplemented", r"(?i)unimplemented|not implemented"),
        ("chunk_or_save_error", r"(?i)corrupt|failed to (load|save|read|write)|couldn't (load|save)|region"),
        ("disconnect", r"(?i)lost connection|disconnect|kicked|timed out"),
        ("error", r"\bERROR\b|/ERROR\]"),
        ("warn", r"\bWARN\b|/WARN\]"),
    ];
    let res: Vec<(&str, Regex)> = cats.iter().map(|(n, r)| (*n, Regex::new(r).expect("static regex"))).collect();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        scan.lines += 1;
        for (n, re) in &res {
            if re.is_match(line) {
                scan.categories.entry((*n).into()).or_default().add(normalize(line));
                break;
            }
        }
    }
}

// ------------------------------------------------------------------ RSS trend

/// Least-squares slope of RSS (MiB per hour) over samples with t ≥ `skip_s` (seconds since the
/// sampler started). None with fewer than 10 samples.
pub fn rss_slope_mib_per_h(samples: &[Sample], skip_s: f64) -> Option<f64> {
    let pts: Vec<(f64, f64)> =
        samples.iter().filter(|s| s.t >= skip_s && s.proc.rss_kb > 0).map(|s| (s.t / 3600.0, s.proc.rss_kb as f64 / 1024.0)).collect();
    if pts.len() < 10 {
        return None;
    }
    let n = pts.len() as f64;
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    (sxx > 0.0).then(|| sxy / sxx)
}

// ------------------------------------------------------------------ aggregate

pub fn aggregate(stats: &[PStats]) -> Value {
    let mut by_kind: BTreeMap<String, Vec<&PStats>> = BTreeMap::new();
    for s in stats {
        by_kind.entry(s.kind.clone()).or_default().push(s);
        by_kind.entry("_all".into()).or_default().push(s);
    }
    let mut out = serde_json::Map::new();
    for (k, v) in by_kind {
        let sum = |f: &dyn Fn(&PStats) -> f64| v.iter().map(|s| f(s)).sum::<f64>();
        let mut lat: Vec<f64> = v.iter().flat_map(|s| s.chunk_latency_ms.iter().copied()).collect();
        lat.sort_by(f64::total_cmp);
        let pct = |p: f64| (!lat.is_empty()).then(|| lat[((lat.len() as f64 - 1.0) * p).round() as usize]);
        let mut logins: Vec<f64> = v.iter().flat_map(|s| s.login_ms.iter().copied()).collect();
        logins.sort_by(f64::total_cmp);
        let lp = |p: f64| (!logins.is_empty()).then(|| logins[((logins.len() as f64 - 1.0) * p).round() as usize]);
        let mut progress: BTreeMap<String, u64> = BTreeMap::new();
        for s in &v {
            for (pk, pv) in &s.progress {
                *progress.entry(pk.clone()).or_default() += pv;
            }
        }
        let merge = |f: &dyn Fn(&PStats) -> &crate::pbot::Counted| {
            let mut c = crate::pbot::Counted::default();
            for s in &v {
                let x = f(s);
                c.count += x.count;
                for e in &x.examples {
                    if c.examples.len() < 12 && !c.examples.contains(e) {
                        c.examples.push(format!("{}: {e}", s.name));
                    }
                }
            }
            c
        };
        out.insert(
            k,
            json!({
                "bots": v.len(),
                "sessions": sum(&|s| s.sessions as f64),
                "play_hours": sum(&|s| s.play_seconds) / 3600.0,
                "kicks": merge(&|s| &s.kicks),
                "connection_lost": merge(&|s| &s.connection_lost),
                "connect_failures": merge(&|s| &s.connect_failures),
                "expected_disconnects": sum(&|s| s.expected_disconnects as f64),
                "voluntary_quits": sum(&|s| s.voluntary_quits as f64),
                "corrections": sum(&|s| s.corrections as f64),
                "login_corrections": sum(&|s| s.login_corrections as f64),
                "corrections_per_play_hour": sum(&|s| s.corrections as f64) / (sum(&|s| s.play_seconds) / 3600.0).max(1e-9),
                "correction_examples": v.iter().flat_map(|s| s.correction_examples.iter().take(2).map(move |e| format!("{}: {e}", s.name))).take(12).collect::<Vec<_>>(),
                "expected_teleports": sum(&|s| s.expected_teleports as f64),
                "commands_sent": sum(&|s| s.commands_sent as f64),
                "command_errors": merge(&|s| &s.command_errors),
                "command_no_reply": merge(&|s| &s.command_no_reply),
                "chat_sent": sum(&|s| s.chat_sent as f64),
                "chat_echoed": sum(&|s| s.chat_echoed as f64),
                "digs_started": sum(&|s| s.digs_started as f64),
                "digs_finished": sum(&|s| s.digs_finished as f64),
                "digs_confirmed": sum(&|s| s.digs_confirmed as f64),
                "digs_rejected": merge(&|s| &s.digs_rejected),
                "places": sum(&|s| s.places as f64),
                "places_confirmed": sum(&|s| s.places_confirmed as f64),
                "places_rejected": merge(&|s| &s.places_rejected),
                "items_picked": sum(&|s| s.items_picked as f64),
                "inventory_resyncs": sum(&|s| s.inventory_resyncs as f64),
                "attacks": sum(&|s| s.attacks as f64),
                "hits_landed": sum(&|s| s.hits_landed as f64),
                "damage_taken": sum(&|s| s.damage_taken),
                "deaths": sum(&|s| s.deaths as f64),
                "death_messages": merge(&|s| &s.death_messages),
                "respawns": sum(&|s| s.respawns as f64),
                "eats_started": sum(&|s| s.eats_started as f64),
                "container_open_requests": sum(&|s| s.container_open_requests as f64),
                "container_opens": sum(&|s| s.container_opens as f64),
                "container_open_failures": merge(&|s| &s.container_open_failures),
                "clicks": sum(&|s| s.clicks as f64),
                "crafts_ok": sum(&|s| s.crafts_ok as f64),
                "crafts_failed": merge(&|s| &s.crafts_failed),
                "smelts_ok": sum(&|s| s.smelts_ok as f64),
                "smelts_failed": merge(&|s| &s.smelts_failed),
                "toggles": sum(&|s| s.toggles as f64),
                "toggles_confirmed": sum(&|s| s.toggles_confirmed as f64),
                "toggles_failed": merge(&|s| &s.toggles_failed),
                "mobs_summoned": sum(&|s| s.mobs_summoned as f64),
                "chunks": sum(&|s| s.chunks as f64),
                "chunk_latency_ms_p50": pct(0.5),
                "chunk_latency_ms_p95": pct(0.95),
                "chunk_latency_ms_p99": pct(0.99),
                "login_ms_p50": lp(0.5),
                "login_ms_p95": lp(0.95),
                "login_ms_max": logins.last().copied(),
                "wire_in_mb": sum(&|s| s.wire_in as f64) / 1048576.0,
                "wire_out_mb": sum(&|s| s.wire_out as f64) / 1048576.0,
                "persistence_checks": sum(&|s| s.persistence_checks as f64),
                "persistence_blocks_checked": sum(&|s| s.persistence_blocks_checked as f64),
                "persistence_block_mismatches": merge(&|s| &s.persistence_block_mismatches),
                "persistence_inventory_mismatches": merge(&|s| &s.persistence_inventory_mismatches),
                "persistence_position_mismatches": merge(&|s| &s.persistence_position_mismatches),
                "item_decode_errors": merge(&|s| &s.item_decode_errors),
                "chunk_decode_errors": sum(&|s| s.chunk_decode_errors as f64),
                "bot_errors": merge(&|s| &s.bot_errors),
                "stuck_events": sum(&|s| s.stuck_events as f64),
                "progress": progress,
            }),
        );
    }
    Value::Object(out)
}

// ------------------------------------------------------------------ soak

pub struct SoakOpts {
    pub imp: Impl,
    pub minutes: f64,
    pub mix: Vec<(Kind, usize)>,
    pub storm_every_s: u64,
    pub storm_size: usize,
    pub restart_at: Option<f64>,
    pub kill_at: Option<f64>,
    pub view: u32,
    pub sim: u32,
    pub seed: String,
    pub port: u16,
    pub mgmt_port: u16,
    pub cpus: Option<String>,
    pub memory_max: Option<String>,
    pub java: String,
    pub java_args: Vec<String>,
    pub server_jar: PathBuf,
    pub mcrs_bin: PathBuf,
    pub out: PathBuf,
    pub work: PathBuf,
    pub sample_s: u64,
    pub keep_world: bool,
    pub label: String,
    /// Sample server-side entity counts by type with every tick sample.
    pub count_entities: bool,
}

fn seed_u64(s: &str) -> u64 {
    s.parse::<i64>()
        .map(|v| v as u64)
        .unwrap_or_else(|_| s.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211)))
}

pub async fn soak(o: SoakOpts) -> Result<PathBuf> {
    let run_id = format!("qa-{}-{}", o.imp.name(), chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let raw = o.out.join(&run_id);
    std::fs::create_dir_all(raw.join("logs"))?;
    let dir = o.work.join(&run_id);
    let secret = server::random_secret();
    let names = names_for(&o.mix);
    let mut all_names: Vec<String> = names.iter().map(|n| n.0.clone()).collect();
    for i in 0..o.storm_size {
        all_names.push(format!("{}{i}", Kind::Storm.prefix()));
    }
    let props = survival_properties(&o.seed, o.view, o.sim, o.port, o.mgmt_port, &secret);
    let use_scope = server::scope_available();
    let java_cache = o.work.join("java-cache");
    if o.imp == Impl::Java {
        server::prepare_java_cache(&o.java, &o.server_jar, &java_cache)?;
    }
    let opts = ServerOpts {
        imp: o.imp,
        dir: dir.clone(),
        mgmt_port: o.mgmt_port,
        secret: secret.clone(),
        props,
        cpus: o.cpus.clone(),
        memory_max: o.memory_max.clone(),
        use_scope,
        java: o.java.clone(),
        java_args: o.java_args.clone(),
        server_jar: o.server_jar.clone(),
        java_cache: Some(java_cache),
        mcrs_bin: o.mcrs_bin.clone(),
        mcrs_threads: None,
    };
    Server::prepare(&opts, true)?;
    write_ops(&dir, &all_names)?;
    if o.imp == Impl::Rust {
        std::fs::write(dir.join("mcrs.toml"), crate::workloads::MCRS_TOML)?;
    }
    let t_run = Instant::now();
    let mut progress = std::fs::File::create(raw.join("progress.log"))?;
    let mut logp = |m: &str| {
        use std::io::Write;
        let line = format!("[{:>7.1}s {}] {m}", t_run.elapsed().as_secs_f64(), chrono::Local::now().format("%H:%M:%S"));
        eprintln!("{line}");
        let _ = writeln!(progress, "{line}");
    };
    let mut instance = 0usize;
    let mut instances: Vec<Value> = Vec::new();
    let mut all_samples: Vec<(f64, Vec<Sample>)> = Vec::new();
    let start_server = |instance: usize| -> Result<(Server, PathBuf)> {
        let log = raw.join("logs").join(format!("server-{instance}.log"));
        Ok((Server::start(&opts, &log)?, log))
    };
    let (mut srv, log0) = start_server(instance)?;
    let mut logs = vec![log0];
    let mut sampler = Sampler::start(srv.pid, Duration::from_secs(1));
    let mut sampler_offset = t_run.elapsed().as_secs_f64();
    let ready = srv.wait_ready(Duration::from_secs(600)).await.context("server did not start")?;
    logp(&format!("server {} ready in {:.1}s", o.imp.name(), ready.mgmt_started_s));
    instances.push(json!({"instance": 0, "start": "fresh world", "ready_s": ready.mgmt_started_s}));

    let seed = seed_u64(&o.seed);
    let mut fleet = Fleet::new("127.0.0.1", o.port, seed, o.view.min(127) as u8);
    let peer_names: Vec<String> = names.iter().map(|n| n.0.clone()).collect();
    let others: Vec<(Kind, u32)> = names.iter().map(|n| (n.1, n.2)).collect();
    for (name, kind, idx) in &names {
        let peers: Vec<String> = peer_names.iter().filter(|p| *p != name).cloned().collect();
        fleet.spawn(name, *kind, *idx, peers, others.clone(), None);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    logp(&format!("{} persona bots launched", names.len()));

    let total = Duration::from_secs_f64(o.minutes * 60.0);
    let restart_t = o.restart_at.map(|f| total.mul_f64(f));
    let kill_t = o.kill_at.map(|f| total.mul_f64(f));
    let mut restarted = false;
    let mut killed = false;
    let mut next_storm = if o.storm_every_s > 0 { Some(Duration::from_secs(o.storm_every_s)) } else { None };
    let mut ticks: Vec<TickSample> = Vec::new();
    let mut last_gt: Option<(Instant, i64)> = None;
    let mut next_sample = Duration::from_secs(o.sample_s);
    let mut events: Vec<Value> = Vec::new();
    let mut storm_n = 0usize;
    while t_run.elapsed() < total {
        let el = t_run.elapsed();
        // planned restart / kill
        let do_restart = !restarted && restart_t.is_some_and(|t| el >= t);
        let do_kill = !killed && kill_t.is_some_and(|t| el >= t);
        if do_restart || do_kill {
            let kind = if do_kill { "kill -9" } else { "clean stop" };
            logp(&format!("{kind}: restarting the server"));
            fleet.set(if do_kill { Phase::Killing } else { Phase::Restarting });
            tokio::time::sleep(Duration::from_millis(300)).await;
            let t_stop = Instant::now();
            let stop_s = if do_kill {
                srv.kill();
                0.0
            } else {
                srv.stop(Duration::from_secs(180)).await.unwrap_or(-1.0)
            };
            let samples = sampler.stop();
            all_samples.push((sampler_offset, samples));
            let _ = t_stop;
            instance += 1;
            let (s2, log) = start_server(instance)?;
            srv = s2;
            logs.push(log);
            sampler = Sampler::start(srv.pid, Duration::from_secs(1));
            sampler_offset = t_run.elapsed().as_secs_f64();
            let r = srv.wait_ready(Duration::from_secs(600)).await;
            let ready_s = match &r {
                Ok(r) => r.mgmt_started_s,
                Err(e) => {
                    logp(&format!("restart failed: {e:#}"));
                    events.push(json!({"t": el.as_secs_f64(), "event": format!("{kind} restart FAILED: {e:#}")}));
                    break;
                }
            };
            logp(&format!("restarted in {ready_s:.1}s"));
            instances.push(json!({"instance": instance, "start": format!("after {kind}"), "stop_s": stop_s, "ready_s": ready_s, "at_s": el.as_secs_f64()}));
            events.push(json!({"t": el.as_secs_f64(), "event": kind, "stop_s": stop_s, "restart_ready_s": ready_s}));
            fleet.set(Phase::Run);
            last_gt = None;
            if do_kill {
                killed = true;
            } else {
                restarted = true;
            }
        }
        // login storm
        if let Some(ns) = next_storm
            && el >= ns
        {
            logp(&format!("login storm: {} bots", o.storm_size));
            for i in 0..o.storm_size {
                let stay = Duration::from_secs(30 + (seed.wrapping_add((storm_n * 31 + i) as u64) % 31));
                fleet.spawn(&format!("{}{i}", Kind::Storm.prefix()), Kind::Storm, i as u32, vec![], vec![], Some(stay));
            }
            events.push(json!({"t": el.as_secs_f64(), "event": "login storm", "bots": o.storm_size}));
            storm_n += 1;
            next_storm = Some(ns + Duration::from_secs(o.storm_every_s));
        }
        if el >= next_sample {
            next_sample += Duration::from_secs(o.sample_s);
            let mut ts = TickSample { t: el.as_secs_f64(), ..Default::default() };
            if let Ok((t, g)) = gametime(&mut srv).await {
                if let Some((t0, g0)) = last_gt {
                    let dt = t.duration_since(t0).as_secs_f64();
                    if dt > 0.0 {
                        ts.tps = Some((g - g0) as f64 / dt);
                    }
                }
                last_gt = Some((t, g));
            }
            if let Ok((a, p50, p95, p99)) = tick_query(&mut srv).await {
                ts.mspt_avg = a;
                ts.p50 = p50;
                ts.p95 = p95;
                ts.p99 = p99;
            }
            ts.players = players_online(&mut srv).await;
            if o.count_entities {
                for t in COUNTED {
                    if let Some(n) = entity_count(&mut srv, &format!("@e[type=minecraft:{t}]")).await {
                        ts.entities.insert((*t).into(), n);
                    }
                }
                if let Some(n) = entity_count(&mut srv, "@e").await {
                    ts.entities.insert("all".into(), n);
                }
            }
            if ticks.len().is_multiple_of(8) {
                logp(&format!(
                    "t={:.0}s tps={:?} mspt={:?} p99={:?} players={:?}",
                    ts.t,
                    ts.tps.map(|v| (v * 100.0).round() / 100.0),
                    ts.mspt_avg,
                    ts.p99,
                    ts.players
                ));
            }
            ticks.push(ts);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    logp("soak window over; stopping bots");
    let stats = fleet.stop().await;
    let t_save = Instant::now();
    let save = srv
        .command("save-all flush", &Regex::new("Saved the game").expect("static"), Duration::from_secs(600))
        .await
        .map(|_| t_save.elapsed().as_secs_f64());
    let stop_s = srv.stop(Duration::from_secs(180)).await.ok();
    let samples = sampler.stop();
    all_samples.push((sampler_offset, samples));
    let world_mb = procmon::dir_size(&dir) as f64 / 1048576.0;

    let mut scan = LogScan::default();
    for l in &logs {
        scan_log(l, &mut scan);
    }
    let mut per_instance = Vec::new();
    let mut series_rss = Vec::new();
    let mut series_cpu = Vec::new();
    for (i, (off, s)) in all_samples.iter().enumerate() {
        let _ = procmon::write_csv(&raw.join("logs").join(format!("server-{i}.proc.csv")), s);
        let u = s.last().and_then(|l| procmon::usage(s, 0.0, l.t));
        per_instance.push(json!({
            "instance": i,
            "usage": u,
            "rss_slope_mib_per_h_after_10min": rss_slope_mib_per_h(s, 600.0),
            "rss_first_5min_avg_mb": avg_rss(s, 0.0, 300.0),
            "rss_last_5min_avg_mb": s.last().and_then(|l| avg_rss(s, (l.t - 300.0).max(0.0), l.t)),
        }));
        for (k, smp) in s.iter().enumerate() {
            if k % 5 == 0 {
                series_rss.push([off + smp.t, smp.proc.rss_kb as f64 / 1024.0]);
                series_cpu.push([off + smp.t, smp.proc_cores]);
            }
        }
    }
    let summary = json!({
        "schema": "mcrs-qa/1",
        "run_id": run_id,
        "label": o.label,
        "impl": o.imp.name(),
        "started": chrono::Local::now().to_rfc3339(),
        "minutes": o.minutes,
        "mix": o.mix.iter().map(|(k, n)| (format!("{k:?}").to_lowercase(), *n)).collect::<BTreeMap<_, _>>(),
        "storm": {"every_s": o.storm_every_s, "size": o.storm_size},
        "view_distance": o.view,
        "simulation_distance": o.sim,
        "seed": o.seed,
        "server_cpus": o.cpus,
        "memory_max": o.memory_max,
        "java_args": o.java_args,
        "server_binary": if o.imp == Impl::Java { o.server_jar.display().to_string() } else { o.mcrs_bin.display().to_string() },
        "events": events,
        "instances": instances,
        "per_instance": per_instance,
        "final_save_s": save.ok(),
        "final_stop_s": stop_s,
        "world_mb": world_mb,
        "ticks": ticks,
        "series_rss_mb": series_rss,
        "series_cpu_cores": series_cpu,
        "log_scan": scan,
        "bots": aggregate(&stats),
        "per_bot": stats,
        "machine_load_end": crate::sysinfo::load_snapshot(),
    });
    let path = raw.join("summary.json");
    std::fs::write(&path, serde_json::to_string_pretty(&summary)?)?;
    if !o.keep_world {
        let _ = std::fs::remove_dir_all(&dir);
    }
    logp(&format!("wrote {}", path.display()));
    Ok(path)
}

fn avg_rss(s: &[Sample], t0: f64, t1: f64) -> Option<f64> {
    let v: Vec<f64> = s.iter().filter(|x| x.t >= t0 && x.t <= t1 && x.proc.rss_kb > 0).map(|x| x.proc.rss_kb as f64 / 1024.0).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Markdown comparison of two soak summaries (Java vs mcrs).
pub fn compare(java: &Path, rust: &Path) -> Result<String> {
    let j: Value = serde_json::from_str(&std::fs::read_to_string(java)?)?;
    let r: Value = serde_json::from_str(&std::fs::read_to_string(rust)?)?;
    if j["schema"] != "mcrs-qa/1" || r["schema"] != "mcrs-qa/1" {
        bail!("not mcrs-qa/1 summaries");
    }
    let mut s = String::new();
    use std::fmt::Write;
    let _ = writeln!(s, "# Real-user QA soak: official 26.3 server vs mcrs\n");
    let _ = writeln!(
        s,
        "Java run `{}` · mcrs run `{}` · {} min each · view {} / simulation {} · seed {}\n",
        j["run_id"], r["run_id"], j["minutes"], j["view_distance"], j["simulation_distance"], j["seed"]
    );
    let _ = writeln!(s, "Persona mix: `{}`; login storm every {} s × {} bots.\n", j["mix"], j["storm"]["every_s"], j["storm"]["size"]);
    let row = |s: &mut String, label: &str, a: &Value, b: &Value| {
        let f = |v: &Value| match v {
            Value::Null => "–".to_owned(),
            Value::Number(n) => {
                let x = n.as_f64().unwrap_or(0.0);
                if x.fract() == 0.0 && x.abs() < 1e12 { format!("{x:.0}") } else { format!("{x:.2}") }
            }
            Value::Object(o) if o.contains_key("count") => format!("{}", o["count"]),
            other => other.to_string(),
        };
        let _ = writeln!(s, "| {label} | {} | {} |", f(a), f(b));
    };
    let _ = writeln!(s, "## Outcomes (all bots)\n\n| Outcome | Java | mcrs |\n|---|---|---|");
    let keys = [
        "sessions",
        "play_hours",
        "kicks",
        "connection_lost",
        "connect_failures",
        "expected_disconnects",
        "corrections",
        "corrections_per_play_hour",
        "login_corrections",
        "commands_sent",
        "command_errors",
        "command_no_reply",
        "chat_sent",
        "chat_echoed",
        "digs_started",
        "digs_confirmed",
        "digs_rejected",
        "places",
        "places_confirmed",
        "places_rejected",
        "items_picked",
        "inventory_resyncs",
        "attacks",
        "hits_landed",
        "damage_taken",
        "deaths",
        "respawns",
        "container_opens",
        "container_open_failures",
        "crafts_ok",
        "crafts_failed",
        "smelts_ok",
        "smelts_failed",
        "toggles",
        "toggles_confirmed",
        "toggles_failed",
        "mobs_summoned",
        "chunks",
        "chunk_latency_ms_p50",
        "chunk_latency_ms_p95",
        "login_ms_p50",
        "login_ms_p95",
        "login_ms_max",
        "persistence_checks",
        "persistence_blocks_checked",
        "persistence_block_mismatches",
        "persistence_inventory_mismatches",
        "persistence_position_mismatches",
        "item_decode_errors",
        "bot_errors",
        "stuck_events",
    ];
    for k in keys {
        row(&mut s, k, &j["bots"]["_all"][k], &r["bots"]["_all"][k]);
    }
    let _ = writeln!(s, "\n## Server\n\n| Metric | Java | mcrs |\n|---|---|---|");
    let tick_stats = |v: &Value, key: &str| -> (Value, Value, Value) {
        let xs: Vec<f64> = v["ticks"].as_array().into_iter().flatten().filter_map(|t| t[key].as_f64()).collect();
        if xs.is_empty() {
            return (Value::Null, Value::Null, Value::Null);
        }
        let mean = xs.iter().sum::<f64>() / xs.len() as f64;
        (json!(mean), json!(xs.iter().copied().fold(f64::INFINITY, f64::min)), json!(xs.iter().copied().fold(f64::NEG_INFINITY, f64::max)))
    };
    for (k, l) in [
        ("tps", "TPS"),
        ("mspt_avg", "MSPT avg (tick query)"),
        ("p95", "MSPT P95 (100-tick windows)"),
        ("p99", "MSPT P99 (100-tick windows)"),
    ] {
        let (a, amin, amax) = tick_stats(&j, k);
        let (b, bmin, bmax) = tick_stats(&r, k);
        row(&mut s, &format!("{l} mean"), &a, &b);
        row(&mut s, &format!("{l} min"), &amin, &bmin);
        row(&mut s, &format!("{l} max"), &amax, &bmax);
    }
    for (i, (pj, pr)) in
        j["per_instance"].as_array().into_iter().flatten().zip(r["per_instance"].as_array().into_iter().flatten()).enumerate()
    {
        row(&mut s, &format!("instance {i}: CPU avg cores"), &pj["usage"]["cpu_cores_avg"], &pr["usage"]["cpu_cores_avg"]);
        row(&mut s, &format!("instance {i}: RSS avg MiB"), &pj["usage"]["rss_avg_mb"], &pr["usage"]["rss_avg_mb"]);
        row(&mut s, &format!("instance {i}: RSS max MiB"), &pj["usage"]["rss_max_mb"], &pr["usage"]["rss_max_mb"]);
        row(
            &mut s,
            &format!("instance {i}: RSS slope after 10 min (MiB/h)"),
            &pj["rss_slope_mib_per_h_after_10min"],
            &pr["rss_slope_mib_per_h_after_10min"],
        );
    }
    for (ij, ir) in j["instances"].as_array().into_iter().flatten().zip(r["instances"].as_array().into_iter().flatten()) {
        row(&mut s, &format!("{}: ready (s)", ij["start"].as_str().unwrap_or("?")), &ij["ready_s"], &ir["ready_s"]);
        if ij.get("stop_s").is_some() {
            row(&mut s, &format!("{}: stop (s)", ij["start"].as_str().unwrap_or("?")), &ij["stop_s"], &ir["stop_s"]);
        }
    }
    row(&mut s, "final save-all flush (s)", &j["final_save_s"], &r["final_save_s"]);
    row(&mut s, "world size at end (MiB)", &j["world_mb"], &r["world_mb"]);
    let _ = writeln!(s, "\n## Console log scan\n\n| Category | Java | mcrs |\n|---|---|---|");
    let mut cats: Vec<String> = j["log_scan"]["categories"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    for k in r["log_scan"]["categories"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
        if !cats.contains(&k) {
            cats.push(k);
        }
    }
    for c in &cats {
        row(&mut s, c, &j["log_scan"]["categories"][c]["count"], &r["log_scan"]["categories"][c]["count"]);
    }
    let _ = writeln!(s, "\n## Examples\n");
    for (side, v) in [("Java", &j), ("mcrs", &r)] {
        let _ = writeln!(s, "### {side}\n");
        for k in [
            "kicks",
            "connection_lost",
            "connect_failures",
            "command_errors",
            "digs_rejected",
            "places_rejected",
            "crafts_failed",
            "smelts_failed",
            "toggles_failed",
            "container_open_failures",
            "persistence_block_mismatches",
            "persistence_inventory_mismatches",
            "persistence_position_mismatches",
            "item_decode_errors",
            "bot_errors",
            "death_messages",
        ] {
            let ex = &v["bots"]["_all"][k]["examples"];
            if ex.as_array().is_some_and(|a| !a.is_empty()) {
                let _ = writeln!(
                    s,
                    "- **{k}**: {}",
                    ex.as_array()
                        .into_iter()
                        .flatten()
                        .map(|e| format!("`{}`", e.as_str().unwrap_or("").replace('`', "'")))
                        .collect::<Vec<_>>()
                        .join("; ")
                );
            }
        }
        for c in &cats {
            let ex = &v["log_scan"]["categories"][c]["examples"];
            if ex.as_array().is_some_and(|a| !a.is_empty()) && c != "disconnect" {
                let _ = writeln!(
                    s,
                    "- log **{c}**: {}",
                    ex.as_array()
                        .into_iter()
                        .flatten()
                        .take(6)
                        .map(|e| format!("`{}`", e.as_str().unwrap_or("").replace('`', "'")))
                        .collect::<Vec<_>>()
                        .join("; ")
                );
            }
        }
        let corr = &v["bots"]["_all"]["correction_examples"];
        if corr.as_array().is_some_and(|a| !a.is_empty()) {
            let _ = writeln!(
                s,
                "- corrections: {}",
                corr.as_array()
                    .into_iter()
                    .flatten()
                    .take(8)
                    .map(|e| format!("`{}`", e.as_str().unwrap_or("")))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        let _ = writeln!(s);
    }
    let _ = writeln!(s, "## Per persona (Java / mcrs)\n");
    let kinds: Vec<String> = j["bots"].as_object().map(|o| o.keys().filter(|k| *k != "_all").cloned().collect()).unwrap_or_default();
    let _ = writeln!(
        s,
        "| Persona | kicks | lost | corrections | cmd errors | digs ok/rej | places ok/rej | deaths | progress |\n|---|---|---|---|---|---|---|---|---|"
    );
    for k in kinds {
        let g = |v: &Value, key: &str| -> String {
            let x = &v["bots"][&k][key];
            if let Some(c) = x.get("count") { c.to_string() } else { x.as_f64().map(|f| format!("{f:.0}")).unwrap_or("–".into()) }
        };
        let _ = writeln!(
            s,
            "| {k} | {} / {} | {} / {} | {} / {} | {} / {} | {}/{} / {}/{} | {}/{} / {}/{} | {} / {} | `{}` / `{}` |",
            g(&j, "kicks"),
            g(&r, "kicks"),
            g(&j, "connection_lost"),
            g(&r, "connection_lost"),
            g(&j, "corrections"),
            g(&r, "corrections"),
            g(&j, "command_errors"),
            g(&r, "command_errors"),
            g(&j, "digs_confirmed"),
            g(&j, "digs_rejected"),
            g(&r, "digs_confirmed"),
            g(&r, "digs_rejected"),
            g(&j, "places_confirmed"),
            g(&j, "places_rejected"),
            g(&r, "places_confirmed"),
            g(&r, "places_rejected"),
            g(&j, "deaths"),
            g(&r, "deaths"),
            j["bots"][&k]["progress"],
            r["bots"][&k]["progress"]
        );
    }
    Ok(s)
}
