//! Server instances: configuration, process supervision (start / graceful stop / kill, crash
//! detection, auto-restart with backoff), console I/O, management-protocol connection and the
//! Java `tick query` probe.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::app::App;
use crate::console::{Console, message_part};
use crate::db::{now, now_ms};
use crate::properties::PropertiesFile;
use crate::rpc::RpcClient;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Rust,
    Java,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertRules {
    pub tps_below: Option<f64>,
    pub tps_samples: u32,
    pub memory_above_mb: Option<u64>,
    pub disk_free_below_mb: Option<u64>,
    pub on_crash: bool,
    pub on_player_join: bool,
    pub on_player_leave: bool,
}

impl Default for AlertRules {
    fn default() -> Self {
        AlertRules {
            tps_below: Some(15.0),
            tps_samples: 6,
            memory_above_mb: None,
            disk_free_below_mb: Some(2048),
            on_crash: true,
            on_player_join: false,
            on_player_leave: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupPolicy {
    /// "world" (active world only) or "full" (instance directory minus logs/caches).
    pub scope: String,
    pub keep_last: u32,
    pub max_age_days: u32,
    pub compression_level: i32,
}

impl Default for BackupPolicy {
    fn default() -> Self {
        BackupPolicy { scope: "world".into(), keep_last: 10, max_age_days: 0, compression_level: 3 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceConfig {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub dir: PathBuf,
    // Java
    pub java_path: String,
    pub server_jar: String,
    pub xms_mb: u32,
    pub xmx_mb: u32,
    pub jvm_args: Vec<String>,
    // Rust
    pub binary: String,
    /// Rust only: the official server.jar (or extracted data dir) mcrs reads vanilla data from,
    /// passed as `--vanilla`. Relative to the instance dir; empty = `server.jar` in the instance
    /// dir if present, else mcrs' own lookup (`$MCRS_VANILLA`).
    pub vanilla_jar: String,
    pub engine_args: Vec<String>,
    /// Extra args after `nogui` (Java) / after engine args (Rust).
    pub server_args: Vec<String>,
    pub env: BTreeMap<String, String>,
    // Lifecycle
    pub auto_start: bool,
    pub auto_restart: bool,
    pub restart_backoff_initial_secs: u32,
    pub restart_backoff_max_secs: u32,
    pub max_consecutive_restarts: u32,
    pub stop_timeout_secs: u32,
    pub term_timeout_secs: u32,
    // Resources
    pub nice: Option<i32>,
    pub cpu_affinity: Vec<usize>,
    pub memory_limit_mb: Option<u64>,
    pub cpu_quota_percent: Option<u32>,
    // Management protocol
    pub manage_rpc: bool,
    pub rpc_port: u16,
    /// Java only: seconds between `tick query` probes (0 = off).
    pub tps_probe_secs: u32,
    pub alerts: AlertRules,
    pub backup: BackupPolicy,
}

impl Default for InstanceConfig {
    fn default() -> Self {
        InstanceConfig {
            id: String::new(),
            name: String::new(),
            kind: Kind::Java,
            dir: PathBuf::new(),
            java_path: "java".into(),
            server_jar: "server.jar".into(),
            xms_mb: 1024,
            xmx_mb: 2048,
            jvm_args: Vec::new(),
            binary: "mcrs".into(),
            vanilla_jar: String::new(),
            engine_args: Vec::new(),
            server_args: Vec::new(),
            env: BTreeMap::new(),
            auto_start: false,
            auto_restart: true,
            restart_backoff_initial_secs: 5,
            restart_backoff_max_secs: 300,
            max_consecutive_restarts: 5,
            stop_timeout_secs: 60,
            term_timeout_secs: 20,
            nice: None,
            cpu_affinity: Vec::new(),
            memory_limit_mb: None,
            cpu_quota_percent: None,
            manage_rpc: true,
            rpc_port: 0,
            tps_probe_secs: 15,
            alerts: AlertRules::default(),
            backup: BackupPolicy::default(),
        }
    }
}

impl InstanceConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty() || self.id.len() > 48 || !self.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err("id must be 1-48 chars of a-z, 0-9, -".into());
        }
        if self.name.trim().is_empty() || self.name.len() > 64 {
            return Err("name must be 1-64 characters".into());
        }
        if !self.dir.is_absolute() {
            return Err("instance directory must be an absolute path".into());
        }
        if self.kind == Kind::Java {
            if self.xms_mb < 64 || self.xmx_mb < 128 || self.xms_mb > self.xmx_mb || self.xmx_mb > 1 << 20 {
                return Err("invalid heap sizes (need 64 <= Xms <= Xmx)".into());
            }
            if self.server_jar.is_empty() {
                return Err("server_jar is required for Java instances".into());
            }
        }
        if self.kind == Kind::Rust && self.binary.is_empty() {
            return Err("binary is required for Rust instances".into());
        }
        for a in self.jvm_args.iter().chain(&self.engine_args).chain(&self.server_args) {
            if a.len() > 4096 || a.contains('\0') {
                return Err("invalid argument".into());
            }
        }
        if self.nice.is_some_and(|n| !(-20..=19).contains(&n)) {
            return Err("nice must be between -20 and 19".into());
        }
        let cpus = crate::procfs::num_cpus();
        if self.cpu_affinity.iter().any(|&c| c >= cpus.max(1024)) {
            return Err("invalid CPU in affinity list".into());
        }
        if self.cpu_quota_percent.is_some_and(|q| q == 0 || q > 100 * cpus as u32) {
            return Err(format!("cpu quota must be 1..={}%", 100 * cpus));
        }
        if self.memory_limit_mb.is_some_and(|m| m < 256) {
            return Err("memory limit must be at least 256 MB".into());
        }
        if self.stop_timeout_secs == 0 || self.stop_timeout_secs > 3600 || self.term_timeout_secs == 0 || self.term_timeout_secs > 600 {
            return Err("invalid stop timeouts".into());
        }
        if !["world", "full"].contains(&self.backup.scope.as_str()) || !(1..=19).contains(&self.backup.compression_level) {
            return Err("invalid backup policy".into());
        }
        for k in self.env.keys() {
            if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(format!("invalid environment variable name {k}"));
            }
        }
        Ok(())
    }

    pub fn properties_path(&self) -> PathBuf {
        self.dir.join("server.properties")
    }

    pub fn jar_path(&self) -> PathBuf {
        let p = Path::new(&self.server_jar);
        if p.is_absolute() { p.to_path_buf() } else { self.dir.join(p) }
    }

    /// Resolve the mcrs binary: absolute path as given; a bare name (default `mcrs`) is looked
    /// up next to the running panel executable (release tarballs and `cargo build` put both
    /// there), then in the instance directory, then on PATH; other relative paths are relative
    /// to the instance directory.
    pub fn binary_path(&self) -> PathBuf {
        resolve_binary(&self.binary, &self.dir, panel_exe_dir().as_deref())
    }

    /// The vanilla data source passed to mcrs as `--vanilla`, if any (see `vanilla_jar`).
    pub fn vanilla_path(&self) -> Option<PathBuf> {
        if self.vanilla_jar.is_empty() {
            let d = self.dir.join("server.jar");
            return d.is_file().then_some(d);
        }
        let p = Path::new(&self.vanilla_jar);
        Some(if p.is_absolute() { p.to_path_buf() } else { self.dir.join(p) })
    }

    /// Whether the user already passes `--vanilla` in the engine/server arguments.
    pub fn has_explicit_vanilla_arg(&self) -> bool {
        self.engine_args.iter().chain(&self.server_args).any(|a| a == "--vanilla" || a.starts_with("--vanilla="))
    }
}

/// Directory of the running panel executable.
pub fn panel_exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
}

fn on_path(name: &Path) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// See `InstanceConfig::binary_path`.
pub fn resolve_binary(binary: &str, inst_dir: &Path, exe_dir: Option<&Path>) -> PathBuf {
    let p = Path::new(binary);
    if p.is_absolute() {
        return p.to_path_buf();
    }
    if p.components().count() == 1 {
        if let Some(c) = exe_dir.map(|d| d.join(p)).filter(|c| c.is_file()) {
            return c;
        }
        let c = inst_dir.join(p);
        if c.is_file() {
            return c;
        }
        // Left bare: the OS searches PATH.
        return p.to_path_buf();
    }
    inst_dir.join(p)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
    /// Crashed and waiting to be restarted.
    Backoff,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub at: i64,
    pub crashed: bool,
    pub uptime_secs: i64,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct GameMetrics {
    /// "mcrs:metrics", "tick query" or "none"
    pub source: String,
    pub at: i64,
    pub tps: Option<f64>,
    pub mspt_avg: Option<f64>,
    pub mspt_p50: Option<f64>,
    pub mspt_p95: Option<f64>,
    pub mspt_p99: Option<f64>,
    pub mspt_max: Option<f64>,
    pub players: Option<u64>,
    pub loaded_chunks: Option<Value>,
    pub entities: Option<u64>,
    pub chunk_gen: Option<Value>,
    pub net: Option<Value>,
    pub uptime_s: Option<f64>,
    pub memory_rss_bytes: Option<u64>,
    pub target_tps: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Runtime {
    pub status: Status,
    pub pid: Option<u32>,
    pub started_at: Option<i64>,
    pub ready_at: Option<i64>,
    pub last_exit: Option<ExitInfo>,
    pub last_error: Option<String>,
    #[serde(skip)]
    pub stdin: Option<mpsc::Sender<String>>,
    #[serde(skip)]
    pub stop_requested: bool,
    pub consecutive_crashes: u32,
    pub next_restart_at: Option<i64>,
    pub rpc: String,
    /// Whether the server answers `mcrs:*` extension methods (None = unknown yet).
    pub extensions: Option<bool>,
    #[serde(skip)]
    pub generation: u64,
    pub wrapped_in_scope: bool,
}

pub struct Instance {
    pub cfg: RwLock<InstanceConfig>,
    pub rt: Mutex<Runtime>,
    pub console: Console,
    pub rpc: Mutex<Option<Arc<RpcClient>>>,
    pub game: Mutex<GameMetrics>,
    /// Serialises lifecycle operations (start/stop/backup/restore/world ops).
    pub op: tokio::sync::Mutex<()>,
    pub probe_until: Mutex<i64>,
    pub last_sample: Mutex<Value>,
    /// Untruncated stdout lines (up to `console::MAX_RAW_LINE`) for `/data get entity`
    /// queries; only fed while someone listens.
    pub raw_lines: tokio::sync::broadcast::Sender<Arc<str>>,
    /// Serialises panel-issued player commands / entity queries on the console.
    pub player_cmd: tokio::sync::Mutex<()>,
    /// Lines that answer a panel entity query until this time are tagged as probe output.
    pub data_probe_until: Mutex<i64>,
    /// Last Java player snapshot (ms timestamp, value) to coalesce concurrent viewers.
    pub players_cache: Mutex<Option<(i64, Value)>>,
}

impl Instance {
    pub fn new(cfg: InstanceConfig, console_dir: PathBuf) -> Instance {
        Instance {
            cfg: RwLock::new(cfg),
            rt: Mutex::new(Runtime {
                status: Status::Stopped,
                pid: None,
                started_at: None,
                ready_at: None,
                last_exit: None,
                last_error: None,
                stdin: None,
                stop_requested: false,
                consecutive_crashes: 0,
                next_restart_at: None,
                rpc: "disconnected".into(),
                extensions: None,
                generation: 0,
                wrapped_in_scope: false,
            }),
            console: Console::new(console_dir),
            rpc: Mutex::new(None),
            game: Mutex::new(GameMetrics::default()),
            op: tokio::sync::Mutex::new(()),
            probe_until: Mutex::new(0),
            last_sample: Mutex::new(Value::Null),
            raw_lines: tokio::sync::broadcast::channel(64).0,
            player_cmd: tokio::sync::Mutex::new(()),
            data_probe_until: Mutex::new(0),
            players_cache: Mutex::new(None),
        }
    }

    pub fn id(&self) -> String {
        self.cfg.read().id.clone()
    }

    pub fn status(&self) -> Status {
        self.rt.lock().status
    }

    pub fn is_alive(&self) -> bool {
        matches!(self.status(), Status::Starting | Status::Running | Status::Stopping)
    }

    pub fn rpc_client(&self) -> Option<Arc<RpcClient>> {
        self.rpc.lock().clone().filter(|c| !c.is_closed())
    }

    pub fn summary(&self) -> Value {
        let cfg = self.cfg.read();
        let rt = self.rt.lock();
        json!({
            "id": cfg.id,
            "name": cfg.name,
            "kind": cfg.kind,
            "dir": cfg.dir,
            "status": rt.status,
            "pid": rt.pid,
            "started_at": rt.started_at,
            "ready_at": rt.ready_at,
            "rpc": rt.rpc,
            "extensions": rt.extensions,
            "last_exit": rt.last_exit,
            "last_error": rt.last_error,
            "consecutive_crashes": rt.consecutive_crashes,
            "next_restart_at": rt.next_restart_at,
            "wrapped_in_scope": rt.wrapped_in_scope,
            "game": *self.game.lock(),
            "sample": *self.last_sample.lock(),
        })
    }

    /// Write a command line to the server's stdin.
    pub async fn send_stdin(&self, line: &str) -> Result<(), String> {
        let tx = self.rt.lock().stdin.clone().ok_or("server is not running")?;
        tx.send(format!("{line}\n")).await.map_err(|_| "server stdin closed".to_string())
    }

    /// Send a console command and wait for a line containing `expect` (case-sensitive).
    pub async fn command_and_wait(&self, cmd: &str, expect: &[&str], timeout: Duration) -> Result<String, String> {
        let mut rx = self.console.tx.subscribe();
        self.console.push("cmd", &format!("> {cmd}  (panel)"), false);
        self.send_stdin(cmd).await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Err(_) => return Err(format!("timed out waiting for the server to answer `{cmd}`")),
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(_)) => return Err("console closed".into()),
                Ok(Ok(l)) => {
                    if (l.stream == "out" || l.stream == "err") && expect.iter().any(|e| l.text.contains(e)) {
                        return Ok(l.text);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Persistence

pub fn save_config(app: &App, cfg: &InstanceConfig) -> rusqlite::Result<()> {
    let json = serde_json::to_string(cfg).unwrap_or_default();
    app.db.with(|c| {
        c.execute(
            "INSERT INTO instances(id, config, created_at) VALUES(?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET config=excluded.config",
            rusqlite::params![cfg.id, json, now()],
        )
        .map(|_| ())
    })
}

pub fn load_all(app: &App) -> anyhow::Result<()> {
    let rows: Vec<String> = app.db.with(|c| {
        let mut st = c.prepare("SELECT config FROM instances ORDER BY id")?;
        let v = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(v)
    })?;
    let mut map = app.instances.write();
    for json in rows {
        match serde_json::from_str::<InstanceConfig>(&json) {
            Ok(cfg) => {
                let dir = app.data_dir.join("console").join(&cfg.id);
                map.insert(cfg.id.clone(), Arc::new(Instance::new(cfg, dir)));
            }
            Err(e) => tracing::error!("skipping unreadable instance config: {e}"),
        }
    }
    Ok(())
}

/// Pick a free management port from the configured range.
pub fn allocate_rpc_port(app: &App) -> Option<u16> {
    let used: Vec<u16> = app.instances.read().values().map(|i| i.cfg.read().rpc_port).collect();
    let (lo, hi) = app.cfg.rpc_port_range;
    (lo..=hi).find(|p| !used.contains(p) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
}

// ---------------------------------------------------------------------------------------------
// Start

fn read_properties(cfg: &InstanceConfig) -> PropertiesFile {
    std::fs::read(cfg.properties_path()).map(|b| PropertiesFile::parse(&decode_properties(&b))).unwrap_or_default()
}

/// vanilla Settings.loadFromFile: UTF-8, falling back to ISO-8859-1.
pub fn decode_properties(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

/// Make sure the management server is enabled on localhost with a valid secret.
/// Returns (port, secret).
pub fn ensure_management_config(cfg: &InstanceConfig) -> anyhow::Result<(u16, String)> {
    let path = cfg.properties_path();
    let mut p = read_properties(cfg);
    let mut secret = p.get("management-server-secret").unwrap_or("").to_string();
    if !(secret.len() == 40 && secret.bytes().all(|b| b.is_ascii_alphanumeric())) {
        secret = crate::props_schema::generate_secret();
    }
    let port = cfg.rpc_port.to_string();
    let want = [
        ("management-server-enabled", "true"),
        ("management-server-host", "127.0.0.1"),
        ("management-server-port", port.as_str()),
        ("management-server-secret", secret.as_str()),
        ("management-server-tls-enabled", "false"),
    ];
    let mut changed = false;
    for (k, v) in want {
        if p.get(k) != Some(v) {
            p.set(k, v);
            changed = true;
        }
    }
    if changed {
        crate::fsutil::write_atomic(&path, p.to_string_preserving().as_bytes())?;
    }
    Ok((cfg.rpc_port, secret))
}

fn eula_accepted(dir: &Path) -> bool {
    let Ok(b) = std::fs::read(dir.join("eula.txt")) else { return false };
    PropertiesFile::parse(&decode_properties(&b)).get("eula").is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

fn build_command(app: &App, cfg: &InstanceConfig) -> Result<(tokio::process::Command, bool), String> {
    let (prog, mut args): (String, Vec<String>) = match cfg.kind {
        Kind::Java => {
            let jar = cfg.jar_path();
            if !jar.is_file() {
                return Err(format!("server jar not found: {}", jar.display()));
            }
            let mut a = vec![format!("-Xms{}M", cfg.xms_mb), format!("-Xmx{}M", cfg.xmx_mb)];
            a.extend(cfg.jvm_args.iter().cloned());
            a.push("-jar".into());
            a.push(jar.to_string_lossy().into_owned());
            a.push("nogui".into());
            a.extend(cfg.server_args.iter().cloned());
            (cfg.java_path.clone(), a)
        }
        Kind::Rust => {
            let bin = cfg.binary_path();
            if bin.is_absolute() && !bin.is_file() {
                return Err(format!("mcrs binary not found: {}", bin.display()));
            }
            if bin.components().count() == 1 && !on_path(&bin) {
                let here = panel_exe_dir().map(|d| d.display().to_string()).unwrap_or_default();
                return Err(format!(
                    "mcrs binary `{}` not found next to the panel ({here}), in the instance directory, or on PATH; set an absolute path in the instance settings",
                    bin.display()
                ));
            }
            let mut a = cfg.engine_args.clone();
            if !cfg.has_explicit_vanilla_arg()
                && let Some(v) = cfg.vanilla_path()
            {
                if !v.exists() {
                    return Err(format!(
                        "vanilla data for mcrs not found: {} (set the server.jar path in the instance settings)",
                        v.display()
                    ));
                }
                a.push("--vanilla".into());
                a.push(v.to_string_lossy().into_owned());
            }
            a.extend(cfg.server_args.iter().cloned());
            (bin.to_string_lossy().into_owned(), a)
        }
    };
    let wants_limits = cfg.memory_limit_mb.is_some() || cfg.cpu_quota_percent.is_some();
    let mut scoped = false;
    let mut cmd = if wants_limits {
        if !app.caps.systemd_scope {
            return Err("memory/CPU limits are configured but cgroup control is unavailable (systemd-run --user --scope failed); remove the limits or run under a systemd user session".into());
        }
        scoped = true;
        let mut c = tokio::process::Command::new("systemd-run");
        c.args(["--user", "--scope", "--quiet", "--collect"]);
        c.arg(format!("--unit=mcrs-{}-{}", cfg.id, now()));
        if let Some(m) = cfg.memory_limit_mb {
            c.arg("-p").arg(format!("MemoryMax={m}M"));
            c.arg("-p").arg("MemorySwapMax=0");
        }
        if let Some(q) = cfg.cpu_quota_percent {
            c.arg("-p").arg(format!("CPUQuota={q}%"));
        }
        c.arg("--").arg(&prog);
        c.args(&args);
        c
    } else {
        let mut c = tokio::process::Command::new(&prog);
        c.args(std::mem::take(&mut args));
        c
    };
    cmd.current_dir(&cfg.dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(false).envs(&cfg.env);
    let nice = cfg.nice;
    let affinity = cfg.cpu_affinity.clone();
    // SAFETY: only async-signal-safe libc calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            libc::setpgid(0, 0);
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if let Some(n) = nice
                && libc::setpriority(libc::PRIO_PROCESS, 0, n) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if !affinity.is_empty() {
                let mut set: libc::cpu_set_t = std::mem::zeroed();
                for &c in &affinity {
                    libc::CPU_SET(c, &mut set);
                }
                if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok((cmd, scoped))
}

/// Start an instance. Caller must hold `inst.op`.
pub async fn start(app: &Arc<App>, inst: &Arc<Instance>) -> Result<(), String> {
    if inst.is_alive() {
        return Err("instance is already running".into());
    }
    let cfg = inst.cfg.read().clone();
    if !cfg.dir.is_dir() {
        return Err(format!("instance directory missing: {}", cfg.dir.display()));
    }
    if !eula_accepted(&cfg.dir) {
        return Err("the Minecraft EULA has not been accepted for this instance (eula.txt); accept it in the instance settings".into());
    }
    if cfg.manage_rpc {
        ensure_management_config(&cfg).map_err(|e| format!("cannot configure management server: {e}"))?;
    }
    let (mut cmd, scoped) = build_command(app, &cfg)?;
    let mut child = cmd.spawn().map_err(|e| {
        let msg = format!("failed to spawn: {e}");
        tracing::error!("{}: {msg}", cfg.id);
        inst.console.push("panel", &msg, false);
        msg
    })?;
    let pid = child.id();
    tracing::info!("{}: started {:?} kind={:?} pid={pid:?} dir={}", cfg.id, cfg.name, cfg.kind, cfg.dir.display());
    let generation = {
        let mut rt = inst.rt.lock();
        rt.generation += 1;
        rt.status = Status::Starting;
        rt.pid = pid;
        rt.started_at = Some(now());
        rt.ready_at = None;
        rt.stop_requested = false;
        rt.last_error = None;
        rt.next_restart_at = None;
        rt.rpc = "connecting".into();
        rt.extensions = if cfg.kind == Kind::Java { Some(false) } else { None };
        rt.wrapped_in_scope = scoped;
        rt.generation
    };
    *inst.game.lock() = GameMetrics::default();
    inst.console.push(
        "panel",
        &format!("Started {} (pid {})", if cfg.kind == Kind::Java { "Java server" } else { "mcrs" }, pid.unwrap_or(0)),
        false,
    );
    app.emit(Some(&cfg.id), "status", inst.summary());

    // stdin writer
    let (tx, mut rx) = mpsc::channel::<String>(64);
    if let Some(mut stdin) = child.stdin.take() {
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
    }
    inst.rt.lock().stdin = Some(tx);

    // stdout / stderr readers
    for (stream, reader) in [
        ("out", child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>)),
        ("err", child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>)),
    ] {
        let Some(reader) = reader else { continue };
        let (app2, inst2) = (app.clone(), inst.clone());
        tokio::spawn(async move {
            let mut r = BufReader::with_capacity(64 * 1024, reader);
            let mut buf = Vec::with_capacity(1024);
            loop {
                buf.clear();
                // Bounded line read: stop at newline or MAX_RAW_LINE bytes (the console keeps
                // at most MAX_LINE of it; entity-data replies need the whole line).
                match read_line_bounded(&mut r, &mut buf, crate::console::MAX_RAW_LINE).await {
                    Ok(0) => break,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&buf).into_owned();
                        handle_output_line(&app2, &inst2, stream, &text, generation);
                    }
                    Err(_) => break,
                }
            }
        });
    }

    // exit watcher
    {
        let (app2, inst2) = (app.clone(), inst.clone());
        tokio::spawn(async move {
            let status = child.wait().await;
            on_exit(&app2, &inst2, generation, status.ok()).await;
        });
    }

    // management connection
    if cfg.manage_rpc {
        let (app2, inst2) = (app.clone(), inst.clone());
        tokio::spawn(async move { rpc_loop(app2, inst2, generation).await });
    }

    // Java TPS probe
    if cfg.kind == Kind::Java && cfg.tps_probe_secs > 0 {
        let inst2 = inst.clone();
        let every = Duration::from_secs(cfg.tps_probe_secs.max(5) as u64);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let (gen_now, status) = {
                    let rt = inst2.rt.lock();
                    (rt.generation, rt.status)
                };
                if gen_now != generation || !matches!(status, Status::Running | Status::Starting) {
                    if gen_now != generation || !inst2.is_alive() {
                        break;
                    }
                    continue;
                }
                if status == Status::Running {
                    *inst2.probe_until.lock() = now_ms() + 3000;
                    let _ = inst2.send_stdin("tick query").await;
                }
            }
        });
    }
    Ok(())
}

async fn read_line_bounded<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R, buf: &mut Vec<u8>, max: usize) -> std::io::Result<usize> {
    let mut total = 0;
    loop {
        let avail = r.fill_buf().await?;
        if avail.is_empty() {
            return Ok(total);
        }
        let room = max.saturating_sub(buf.len());
        if let Some(i) = avail.iter().position(|&b| b == b'\n') {
            let take = i.min(room);
            buf.extend_from_slice(&avail[..take]);
            r.consume(i + 1);
            return Ok(total + i + 1);
        }
        let n = avail.len();
        buf.extend_from_slice(&avail[..n.min(room)]);
        r.consume(n);
        total += n;
        if buf.len() >= max {
            // Over-long line: deliver what we have, discard the rest until newline.
            loop {
                let avail = r.fill_buf().await?;
                if avail.is_empty() {
                    return Ok(total);
                }
                if let Some(i) = avail.iter().position(|&b| b == b'\n') {
                    r.consume(i + 1);
                    return Ok(total + i + 1);
                }
                let n = avail.len();
                r.consume(n);
                total += n;
            }
        }
    }
}

static TICK_RATE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"Target tick rate: ([0-9.,]+) per second").expect("static"));
static AVG_TICK: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^Average time per tick: ([0-9.,]+)ms").expect("static"));
static PERCENTILES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"Percentiles: P50: ([0-9.,]+)ms P95: ([0-9.,]+)ms P99: ([0-9.,]+)ms\. Sample: (\d+)").expect("static")
});
static DONE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"Done \([0-9.,]+s\)! For help").expect("static"));

/// vanilla StopCommand feedback (`commands.stop.stopping`): "Stopping the server" from the
/// console, "[<player>: Stopping the server]" when an operator runs it. Exact matches only, so
/// chat (`<name> …`) or `/say` (`[name] …`) cannot fake it.
fn is_stop_feedback(msg: &str) -> bool {
    const T: &str = "Stopping the server";
    // mcrs log format: "[HH:MM:SS]  INFO <message>".
    let msg = match msg.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((t, rest)) if t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit() || b == b':') => {
            rest.trim_start().strip_prefix("INFO ").unwrap_or(msg)
        }
        _ => msg,
    };
    if msg == T {
        return true;
    }
    msg.strip_prefix('[')
        .and_then(|r| r.strip_suffix(&format!(": {T}]")))
        .is_some_and(|n| (1..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

fn num(s: &str) -> Option<f64> {
    s.replace(',', ".").parse().ok()
}

/// Parse a console line for readiness and `tick query` results.
fn handle_output_line(app: &Arc<App>, inst: &Arc<Instance>, stream: &'static str, text: &str, generation: u64) {
    // 26.3 prefixes command feedback sent to the console with "System chat: ".
    let msg = message_part(text);
    let msg = msg.strip_prefix("System chat: ").unwrap_or(msg);
    let in_probe = now_ms() < *inst.probe_until.lock();
    let mut probe = false;
    if let Some(c) = TICK_RATE.captures(msg) {
        probe = in_probe;
        inst.game.lock().target_tps = c.get(1).and_then(|m| num(m.as_str()));
    } else if let Some(c) = AVG_TICK.captures(msg) {
        probe = in_probe;
        let avg = c.get(1).and_then(|m| num(m.as_str()));
        let mut g = inst.game.lock();
        g.mspt_avg = avg;
        // The tick loop never runs faster than the target rate; below it, rate = 1000 / mspt.
        let target = g.target_tps.unwrap_or(20.0);
        g.tps = avg.map(|a| if a <= 0.0 { target } else { (1000.0 / a).min(target) });
        g.source = "tick query".into();
        g.at = now_ms();
    } else if let Some(c) = PERCENTILES.captures(msg) {
        probe = in_probe;
        let mut g = inst.game.lock();
        g.mspt_p50 = c.get(1).and_then(|m| num(m.as_str()));
        g.mspt_p95 = c.get(2).and_then(|m| num(m.as_str()));
        g.mspt_p99 = c.get(3).and_then(|m| num(m.as_str()));
    } else if in_probe
        && (msg.starts_with("The game is running") || msg.starts_with("The game is frozen") || msg.starts_with("The game is sprinting"))
    {
        probe = true;
    }
    if stream == "out" && inst.raw_lines.receiver_count() > 0 {
        let _ = inst.raw_lines.send(Arc::from(text));
    }
    if now_ms() < *inst.data_probe_until.lock() && crate::java_console::is_entity_query_reply(msg) {
        probe = true;
    }
    if stream == "out" && is_stop_feedback(msg) {
        // `/stop` from the console, a player or RCON: a requested shutdown, not a crash.
        let mut rt = inst.rt.lock();
        if rt.generation == generation {
            rt.stop_requested = true;
        }
    }
    let line = inst.console.push(stream, text, probe);
    if DONE.is_match(msg) {
        let mut rt = inst.rt.lock();
        if rt.generation == generation && rt.status == Status::Starting {
            rt.status = Status::Running;
            rt.ready_at = Some(now());
            drop(rt);
            app.emit(Some(&inst.id()), "status", inst.summary());
        }
    }
    app.emit(Some(&inst.id()), "console", serde_json::to_value(&line).unwrap_or(Value::Null));
}

async fn on_exit(app: &Arc<App>, inst: &Arc<Instance>, generation: u64, status: Option<std::process::ExitStatus>) {
    use std::os::unix::process::ExitStatusExt;
    let (code, signal) = status.map(|s| (s.code(), s.signal())).unwrap_or((None, None));
    let cfg = inst.cfg.read().clone();
    let (crashed, delay, give_up) = {
        let mut rt = inst.rt.lock();
        if rt.generation != generation {
            return;
        }
        let uptime = rt.started_at.map(|s| now() - s).unwrap_or(0);
        let crashed = !rt.stop_requested && !app.shutting_down.load(std::sync::atomic::Ordering::SeqCst);
        rt.last_exit = Some(ExitInfo { code, signal, at: now(), crashed, uptime_secs: uptime });
        rt.pid = None;
        rt.stdin = None;
        rt.rpc = "disconnected".into();
        let mut delay = None;
        let mut give_up = false;
        if crashed {
            if uptime >= 600 {
                rt.consecutive_crashes = 0;
            }
            rt.consecutive_crashes += 1;
            if cfg.auto_restart && rt.consecutive_crashes <= cfg.max_consecutive_restarts {
                let exp = (rt.consecutive_crashes - 1).min(16);
                let d = (cfg.restart_backoff_initial_secs as u64).saturating_mul(1 << exp).min(cfg.restart_backoff_max_secs as u64);
                rt.status = Status::Backoff;
                rt.next_restart_at = Some(now() + d as i64);
                delay = Some(d);
            } else {
                rt.status = Status::Crashed;
                give_up = cfg.auto_restart;
            }
        } else {
            rt.status = Status::Stopped;
            rt.consecutive_crashes = 0;
        }
        (crashed, delay, give_up)
    };
    if let Some(c) = inst.rpc.lock().take() {
        c.close();
    }
    let how = match (code, signal) {
        (Some(c), _) => format!("exit code {c}"),
        (_, Some(s)) => format!("signal {s}"),
        _ => "unknown status".into(),
    };
    inst.console.push("panel", &format!("Process exited ({how}){}", if crashed { " — unexpected (crash)" } else { "" }), false);
    if crashed {
        tracing::warn!("{}: process exited unexpectedly ({how}); restart in {delay:?}s, gave up: {give_up}", cfg.id);
    } else {
        tracing::info!("{}: process exited ({how})", cfg.id);
    }
    app.emit(Some(&cfg.id), "status", inst.summary());
    if crashed {
        let diag = crate::diagnostics::diagnose_lines(&inst.console.tail_text(400));
        let hint = diag.first().map(|d| format!(" Likely cause: {}", d.title)).unwrap_or_default();
        let mut msg = format!("{} crashed ({how}).{hint}", cfg.name);
        if let Some(d) = delay {
            msg.push_str(&format!(" Restarting in {d}s."));
        } else if give_up {
            msg.push_str(" Auto-restart gave up after repeated crashes.");
        }
        if cfg.alerts.on_crash {
            crate::alerts::raise(app, Some(&cfg.id), "crash", "critical", &msg).await;
        }
    }
    if let Some(d) = delay {
        let (app2, inst2) = (app.clone(), inst.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(d)).await;
            let _g = inst2.op.lock().await;
            let still = {
                let rt = inst2.rt.lock();
                rt.generation == generation && rt.status == Status::Backoff
            };
            if still && !app2.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                inst2.console.push("panel", "Auto-restarting after crash", false);
                tracing::info!("{}: auto-restarting after crash", inst2.id());
                if let Err(e) = start_boxed(app2.clone(), inst2.clone()).await {
                    let mut rt = inst2.rt.lock();
                    rt.status = Status::Crashed;
                    rt.last_error = Some(e.clone());
                    drop(rt);
                    inst2.console.push("panel", &format!("Auto-restart failed: {e}"), false);
                    tracing::error!("{}: auto-restart failed: {e}", inst2.id());
                    app2.emit(Some(&inst2.id()), "status", inst2.summary());
                }
            }
        });
    }
}

/// Type-erased `start` (breaks the start → on_exit → start opaque-type cycle).
fn start_boxed(app: Arc<App>, inst: Arc<Instance>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>> {
    Box::pin(async move { start(&app, &inst).await })
}

async fn rpc_loop(app: Arc<App>, inst: Arc<Instance>, generation: u64) {
    let mut attempt = 0u32;
    loop {
        {
            let rt = inst.rt.lock();
            if rt.generation != generation || !matches!(rt.status, Status::Starting | Status::Running | Status::Stopping) {
                return;
            }
        }
        if inst.rpc_client().is_none() {
            let cfg = inst.cfg.read().clone();
            let secret = read_properties(&cfg).get("management-server-secret").unwrap_or("").to_string();
            let url = format!("ws://127.0.0.1:{}", cfg.rpc_port);
            match RpcClient::connect(&url, &secret, Duration::from_secs(10)).await {
                Ok(client) => {
                    attempt = 0;
                    *inst.rpc.lock() = Some(client.clone());
                    // The management port opens before the world is loaded: only report Running
                    // once the server says it has started (else wait for server/started or "Done").
                    let started = client
                        .call("minecraft:server/status", Value::Null)
                        .await
                        .ok()
                        .and_then(|v| v["started"].as_bool())
                        .unwrap_or(false);
                    {
                        let mut rt = inst.rt.lock();
                        rt.rpc = "connected".into();
                        if rt.status == Status::Starting && started {
                            rt.status = Status::Running;
                            rt.ready_at = Some(now());
                        }
                    }
                    app.emit(Some(&cfg.id), "status", inst.summary());
                    // Probe extensions on mcrs.
                    if cfg.kind == Kind::Rust {
                        let ext = match client.call("mcrs:metrics", Value::Null).await {
                            Ok(_) => Some(true),
                            Err(e) if e.is_method_not_found() => Some(false),
                            Err(_) => None,
                        };
                        inst.rt.lock().extensions = ext;
                    }
                    let mut sub = client.notifications.subscribe();
                    let (app2, inst2) = (app.clone(), inst.clone());
                    tokio::spawn(async move {
                        loop {
                            match sub.recv().await {
                                Ok(n) => crate::notifications::handle(&app2, &inst2, n).await,
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(_) => break,
                            }
                        }
                    });
                }
                Err(e) => {
                    attempt += 1;
                    let mut rt = inst.rt.lock();
                    // The server opens the management port only late in startup; don't alarm.
                    if rt.status != Status::Starting && attempt <= 3 {
                        tracing::warn!("{}: management connection failed (attempt {attempt}): {e}", cfg.id);
                    }
                    rt.rpc = if rt.status == Status::Starting { "waiting for server".into() } else { format!("error: {e}") };
                }
            }
        }
        // Still starting with a live connection (e.g. the started notification was missed).
        if let Some(c) = inst.rpc_client().filter(|_| inst.status() == Status::Starting)
            && c.call("minecraft:server/status", Value::Null).await.ok().and_then(|v| v["started"].as_bool()) == Some(true)
        {
            let mut rt = inst.rt.lock();
            if rt.generation == generation && rt.status == Status::Starting {
                rt.status = Status::Running;
                rt.ready_at = Some(now());
                drop(rt);
                app.emit(Some(&inst.id()), "status", inst.summary());
            }
        }
        let wait = if attempt > 10 { 10 } else { 2 };
        tokio::time::sleep(Duration::from_secs(wait)).await;
    }
}

// ---------------------------------------------------------------------------------------------
// Stop / kill

fn signal_group(pid: u32, sig: i32) {
    // The child is its own process-group leader (setpgid in pre_exec).
    // SAFETY: plain syscalls.
    unsafe {
        if libc::kill(-(pid as i32), sig) != 0 {
            libc::kill(pid as i32, sig);
        }
    }
}

async fn wait_exit(inst: &Instance, generation: u64, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        {
            let rt = inst.rt.lock();
            if rt.generation != generation || rt.pid.is_none() {
                return true;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Graceful stop: management `minecraft:server/stop` (or console `stop`), then SIGTERM, then
/// SIGKILL. Caller must hold `inst.op`.
pub async fn stop(app: &Arc<App>, inst: &Arc<Instance>) -> Result<String, String> {
    let (pid, generation, status) = {
        let mut rt = inst.rt.lock();
        if matches!(rt.status, Status::Backoff | Status::Crashed) && rt.pid.is_none() {
            rt.status = Status::Stopped;
            rt.next_restart_at = None;
            drop(rt);
            app.emit(Some(&inst.id()), "status", inst.summary());
            return Ok("cancelled pending restart".into());
        }
        (rt.pid, rt.generation, rt.status)
    };
    let Some(pid) = pid else { return Err("instance is not running".into()) };
    let (stop_t, term_t) = {
        let c = inst.cfg.read();
        (c.stop_timeout_secs as u64, c.term_timeout_secs as u64)
    };
    inst.rt.lock().stop_requested = true;
    if status == Status::Starting {
        // Neither `server/stop` nor a console `stop` works before the world is loaded (vanilla
        // answers the queued command with "An unexpected error occurred"): wait until ready.
        inst.console.push("panel", "Stop requested while starting; waiting for the server to finish starting", false);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(stop_t);
        while tokio::time::Instant::now() < deadline {
            let still_starting = {
                let rt = inst.rt.lock();
                rt.generation == generation && rt.pid.is_some() && rt.status == Status::Starting
            };
            if !still_starting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if wait_exit(inst, generation, Duration::ZERO).await {
            return Ok("exited while starting".into());
        }
    }
    inst.rt.lock().status = Status::Stopping;
    app.emit(Some(&inst.id()), "status", inst.summary());
    let mut method = "management protocol";
    let sent = match inst.rpc_client() {
        Some(c) => c.call("minecraft:server/stop", Value::Null).await.is_ok(),
        None => false,
    };
    if !sent {
        method = "console";
        inst.console.push("cmd", "> stop  (panel)", false);
        if inst.send_stdin("stop").await.is_err() {
            method = "signal";
        }
    }
    if method != "signal" && wait_exit(inst, generation, Duration::from_secs(stop_t)).await {
        tracing::info!("{}: stopped via {method}", inst.id());
        return Ok(format!("stopped via {method}"));
    }
    inst.console.push("panel", "Graceful stop timed out; sending SIGTERM", false);
    tracing::warn!("{}: graceful stop timed out after {stop_t}s; sending SIGTERM to pid {pid}", inst.id());
    signal_group(pid, libc::SIGTERM);
    if wait_exit(inst, generation, Duration::from_secs(term_t)).await {
        return Ok("stopped via SIGTERM after timeout".into());
    }
    inst.console.push("panel", "SIGTERM timed out; sending SIGKILL", false);
    tracing::warn!("{}: SIGTERM timed out after {term_t}s; sending SIGKILL to pid {pid}", inst.id());
    signal_group(pid, libc::SIGKILL);
    if wait_exit(inst, generation, Duration::from_secs(10)).await {
        Ok("killed (SIGKILL) after timeouts".into())
    } else {
        Err("process did not exit even after SIGKILL".into())
    }
}

pub async fn kill(app: &Arc<App>, inst: &Arc<Instance>) -> Result<(), String> {
    let (pid, generation) = {
        let mut rt = inst.rt.lock();
        rt.stop_requested = true;
        (rt.pid, rt.generation)
    };
    let Some(pid) = pid else { return Err("instance is not running".into()) };
    inst.console.push("panel", "Killing process (SIGKILL)", false);
    tracing::warn!("{}: kill requested; SIGKILL to pid {pid}", inst.id());
    signal_group(pid, libc::SIGKILL);
    if wait_exit(inst, generation, Duration::from_secs(10)).await {
        app.emit(Some(&inst.id()), "status", inst.summary());
        Ok(())
    } else {
        Err("process did not exit after SIGKILL".into())
    }
}

pub async fn restart(app: &Arc<App>, inst: &Arc<Instance>) -> Result<String, String> {
    let msg = if inst.is_alive() { stop(app, inst).await? } else { "was not running".into() };
    start(app, inst).await?;
    Ok(format!("{msg}; started"))
}

/// Check cgroup / systemd-run support once at startup.
pub fn detect_capabilities() -> crate::app::Capabilities {
    let mut caps = crate::app::Capabilities::default();
    let ok = std::process::Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect", "-p", "MemoryMax=64M", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    caps.systemd_scope = ok;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let ctrl = std::fs::read_to_string(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers"))
        .unwrap_or_default();
    caps.memory_controller = ctrl.split_whitespace().any(|c| c == "memory");
    caps.cpu_controller = ctrl.split_whitespace().any(|c| c == "cpu");
    if !ok {
        caps.notes.push(
            "systemd-run --user --scope is unavailable: memory and CPU-quota limits cannot be enforced (nice and CPU affinity still work)"
                .into(),
        );
    } else {
        if !caps.memory_controller {
            caps.notes.push("cgroup memory controller is not delegated to the user session: MemoryMax may not be enforced".into());
        }
        if !caps.cpu_controller {
            caps.notes.push("cgroup cpu controller is not delegated to the user session: CPUQuota may not be enforced".into());
        }
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_feedback_is_matched_exactly() {
        assert!(is_stop_feedback("Stopping the server"));
        assert!(is_stop_feedback("[Bot_0: Stopping the server]"));
        assert!(is_stop_feedback("[19:43:32]  INFO Stopping the server"));
        assert!(is_stop_feedback(message_part("[19:43:32] [Server thread/INFO]: [Admin: Stopping the server]")));
        assert!(!is_stop_feedback("<Bot0> Stopping the server"));
        assert!(!is_stop_feedback("[Bot0] Stopping the server"));
        assert!(!is_stop_feedback("[19:43:32]  INFO <Bot0> Stopping the server"));
        assert!(!is_stop_feedback("[a b: Stopping the server]"));
        assert!(!is_stop_feedback("Stopping server"));
    }

    #[test]
    fn binary_resolution_order() {
        let exe = tempfile::tempdir().unwrap();
        let inst = tempfile::tempdir().unwrap();
        // Nothing anywhere: left bare for the PATH search.
        assert_eq!(resolve_binary("mcrs", inst.path(), Some(exe.path())), PathBuf::from("mcrs"));
        std::fs::write(inst.path().join("mcrs"), b"x").unwrap();
        assert_eq!(resolve_binary("mcrs", inst.path(), Some(exe.path())), inst.path().join("mcrs"));
        std::fs::write(exe.path().join("mcrs"), b"x").unwrap();
        assert_eq!(resolve_binary("mcrs", inst.path(), Some(exe.path())), exe.path().join("mcrs"));
        assert_eq!(resolve_binary("/opt/mcrs", inst.path(), Some(exe.path())), PathBuf::from("/opt/mcrs"));
        assert_eq!(resolve_binary("bin/mcrs", inst.path(), Some(exe.path())), inst.path().join("bin/mcrs"));
    }

    #[test]
    fn vanilla_arg() {
        let inst = tempfile::tempdir().unwrap();
        let mut cfg = InstanceConfig { kind: Kind::Rust, dir: inst.path().to_path_buf(), ..Default::default() };
        assert_eq!(cfg.vanilla_path(), None);
        std::fs::write(inst.path().join("server.jar"), b"PK").unwrap();
        assert_eq!(cfg.vanilla_path(), Some(inst.path().join("server.jar")));
        cfg.vanilla_jar = "/data/26.3.jar".into();
        assert_eq!(cfg.vanilla_path(), Some(PathBuf::from("/data/26.3.jar")));
        assert!(!cfg.has_explicit_vanilla_arg());
        cfg.engine_args = vec!["--vanilla".into(), "x.jar".into()];
        assert!(cfg.has_explicit_vanilla_arg());
    }
}
