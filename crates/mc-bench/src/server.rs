//! Server drivers: prepare an isolated server directory, start the official server or mcrs
//! (pinned with taskset, memory-limited through a systemd user scope when available), follow its
//! console, issue console commands, wait for readiness through the Management Protocol, stop.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use parking_lot_free::Mutex;
use regex::Regex;
use serde::Serialize;

use crate::mgmt::Mgmt;
use crate::results::Impl;

/// std Mutex wrapper without poisoning noise.
mod parking_lot_free {
    pub struct Mutex<T>(std::sync::Mutex<T>);
    impl<T> Mutex<T> {
        pub fn new(v: T) -> Self {
            Mutex(std::sync::Mutex::new(v))
        }
        pub fn lock(&self) -> std::sync::MutexGuard<'_, T> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }
    }
}

#[derive(Clone, Debug)]
pub struct ServerOpts {
    pub imp: Impl,
    pub dir: PathBuf,
    pub mgmt_port: u16,
    pub secret: String,
    /// server.properties entries (identical for both implementations except ports).
    pub props: BTreeMap<String, String>,
    pub cpus: Option<String>,
    pub memory_max: Option<String>,
    pub use_scope: bool,
    pub java: String,
    pub java_args: Vec<String>,
    pub server_jar: PathBuf,
    /// Directory holding the bundler's extracted `libraries/` and `versions/` (symlinked).
    pub java_cache: Option<PathBuf>,
    pub mcrs_bin: PathBuf,
    pub mcrs_threads: Option<usize>,
}

/// Properties written for every benchmark server (both implementations).
pub fn base_properties(seed: &str, view: u32, sim: u32, port: u16, mgmt_port: u16, secret: &str) -> BTreeMap<String, String> {
    let mut p = BTreeMap::new();
    for (k, v) in [
        ("online-mode", "false"),
        ("white-list", "false"),
        ("enforce-whitelist", "false"),
        ("level-name", "world"),
        ("level-type", "minecraft:normal"),
        ("gamemode", "creative"),
        ("allow-flight", "true"),
        ("spawn-protection", "0"),
        ("max-players", "1000"),
        ("pause-when-empty-seconds", "0"),
        ("management-server-enabled", "true"),
        ("management-server-host", "127.0.0.1"),
        ("management-server-tls-enabled", "false"),
        ("enable-status", "true"),
        ("server-ip", "127.0.0.1"),
        ("player-idle-timeout", "0"),
    ] {
        p.insert(k.into(), v.into());
    }
    p.insert("level-seed".into(), seed.into());
    p.insert("view-distance".into(), view.to_string());
    p.insert("simulation-distance".into(), sim.to_string());
    p.insert("server-port".into(), port.to_string());
    p.insert("management-server-port".into(), mgmt_port.to_string());
    p.insert("management-server-secret".into(), secret.into());
    p
}

/// java.util.Properties escaping for keys/values we write (':' '=' '\\' and leading spaces).
fn escape_prop(s: &str) -> String {
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' => o.push_str("\\\\"),
            ':' => o.push_str("\\:"),
            '=' => o.push_str("\\="),
            ' ' if i == 0 => o.push_str("\\ "),
            c => o.push(c),
        }
    }
    o
}

pub fn write_properties(path: &Path, props: &BTreeMap<String, String>) -> Result<()> {
    let mut s = String::from("#Minecraft server properties (written by mcrs-bench)\n");
    for (k, v) in props {
        s.push_str(&format!("{}={}\n", escape_prop(k), escape_prop(v)));
    }
    std::fs::write(path, s)?;
    Ok(())
}

struct Lines {
    v: Mutex<Vec<(Instant, String)>>,
    notify: tokio::sync::Notify,
    closed: AtomicBool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReadyTimes {
    /// Spawn → "Done (" console line.
    pub done_line_s: Option<f64>,
    /// Spawn → Management Protocol reports `started: true`.
    pub mgmt_started_s: f64,
}

pub struct Server {
    child: Child,
    pub pid: u32,
    stdin: Option<ChildStdin>,
    lines: Arc<Lines>,
    pub t_spawn: Instant,
    pub cmdline: Vec<String>,
    pub opts: ServerOpts,
    pub mgmt: Option<Mgmt>,
    exited: bool,
}

/// Check that `systemd-run --user --scope` with memory limits works here.
pub fn scope_available() -> bool {
    Command::new("systemd-run")
        .args(["--user", "--scope", "-q", "-p", "MemoryMax=64M", "-p", "MemorySwapMax=0", "--", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Run the official jar once so its bundler extracts `libraries/` and `versions/` into `cache`.
pub fn prepare_java_cache(java: &str, server_jar: &Path, cache: &Path) -> Result<()> {
    if cache.join("libraries").is_dir() && cache.join("versions").is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(cache)?;
    let out = Command::new(java)
        .args(["-jar"])
        .arg(server_jar)
        .arg("--help")
        .current_dir(cache)
        .output()
        .context("running java to extract the bundler libraries")?;
    if !cache.join("libraries").is_dir() {
        bail!("bundler extraction failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

impl Server {
    /// Create (or reuse) the instance directory and write configuration files.
    pub fn prepare(opts: &ServerOpts, fresh: bool) -> Result<()> {
        if fresh && opts.dir.exists() {
            std::fs::remove_dir_all(&opts.dir).with_context(|| format!("removing {}", opts.dir.display()))?;
        }
        std::fs::create_dir_all(&opts.dir)?;
        std::fs::write(opts.dir.join("eula.txt"), "eula=true\n")?;
        write_properties(&opts.dir.join("server.properties"), &opts.props)?;
        if opts.imp == Impl::Java
            && let Some(cache) = &opts.java_cache
        {
            for d in ["libraries", "versions"] {
                let link = opts.dir.join(d);
                if !link.exists() {
                    std::os::unix::fs::symlink(cache.join(d), &link)?;
                }
            }
        }
        Ok(())
    }

    pub fn command_line(opts: &ServerOpts, unit: &str) -> Vec<String> {
        let mut c: Vec<String> = Vec::new();
        if opts.use_scope {
            c.extend(["systemd-run", "--user", "--scope", "-q", "--collect"].map(String::from));
            c.push(format!("--unit={unit}"));
            if let Some(m) = &opts.memory_max {
                c.extend(["-p".into(), format!("MemoryMax={m}"), "-p".into(), "MemorySwapMax=0".into()]);
            }
            c.push("--".into());
        }
        if let Some(cpus) = &opts.cpus {
            c.extend(["taskset".into(), "-c".into(), cpus.clone()]);
        }
        match opts.imp {
            Impl::Java => {
                c.push(opts.java.clone());
                c.extend(opts.java_args.iter().cloned());
                c.push("-jar".into());
                c.push(opts.server_jar.to_string_lossy().into_owned());
                c.push("nogui".into());
            }
            Impl::Rust => {
                c.push(opts.mcrs_bin.to_string_lossy().into_owned());
                c.push("--nogui".into());
                c.push("--universe".into());
                c.push(opts.dir.to_string_lossy().into_owned());
                c.push("--vanilla".into());
                c.push(opts.server_jar.to_string_lossy().into_owned());
                if let Some(t) = opts.mcrs_threads {
                    c.push("--threads".into());
                    c.push(t.to_string());
                }
            }
        }
        c
    }

    /// Spawn the server. Console output is appended to `log_path` with timestamps.
    pub fn start(opts: &ServerOpts, log_path: &Path) -> Result<Server> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let unit = format!("mcrs-bench-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let cmdline = Self::command_line(opts, &unit);
        let mut cmd = Command::new(&cmdline[0]);
        cmd.args(&cmdline[1..]).current_dir(&opts.dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if opts.imp == Impl::Rust {
            cmd.env("MCRS_LOG", "info");
        }
        let t_spawn = Instant::now();
        let mut child = cmd.spawn().with_context(|| format!("spawning {:?}", cmdline))?;
        let pid = child.id();
        let lines = Arc::new(Lines { v: Mutex::new(Vec::new()), notify: tokio::sync::Notify::new(), closed: AtomicBool::new(false) });
        let log = Arc::new(Mutex::new(std::fs::File::create(log_path)?));
        {
            let mut f = log.lock();
            writeln!(f, "# cmdline: {}", shell_join(&cmdline))?;
            writeln!(f, "# cwd: {}", opts.dir.display())?;
        }
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;
        let mut open = 2;
        for (stream, tag) in [(Box::new(stdout) as Box<dyn std::io::Read + Send>, ""), (Box::new(stderr), "[stderr] ")] {
            let lines = lines.clone();
            let log = log.clone();
            let last = open == 1;
            open -= 1;
            std::thread::spawn(move || {
                let r = BufReader::new(stream);
                for line in r.lines() {
                    let Ok(line) = line else { break };
                    let now = Instant::now();
                    let _ = writeln!(log.lock(), "{:>10.3} {tag}{line}", now.duration_since(t_spawn).as_secs_f64());
                    let mut v = lines.v.lock();
                    if v.len() < 2_000_000 {
                        v.push((now, format!("{tag}{line}")));
                    }
                    drop(v);
                    lines.notify.notify_waiters();
                }
                if last {
                    lines.closed.store(true, Ordering::Relaxed);
                }
                lines.notify.notify_waiters();
            });
        }
        let stdin = child.stdin.take();
        Ok(Server { child, pid, stdin, lines, t_spawn, cmdline, opts: opts.clone(), mgmt: None, exited: false })
    }

    pub fn line_count(&self) -> usize {
        self.lines.v.lock().len()
    }

    /// Wait for a console line matching `re` at index ≥ `from`.
    pub async fn wait_line(&self, re: &Regex, from: usize, timeout: Duration) -> Option<(usize, Instant, String)> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut idx = from;
        loop {
            let notified = self.lines.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let v = self.lines.v.lock();
                while idx < v.len() {
                    if re.is_match(&v[idx].1) {
                        return Some((idx, v[idx].0, v[idx].1.clone()));
                    }
                    idx += 1;
                }
            }
            if self.lines.closed.load(Ordering::Relaxed) {
                return None;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }

    pub fn lines_since(&self, from: usize) -> Vec<String> {
        self.lines.v.lock().iter().skip(from).map(|(_, l)| l.clone()).collect()
    }

    pub fn send(&mut self, line: &str) -> Result<()> {
        let s = self.stdin.as_mut().ok_or_else(|| anyhow!("stdin closed"))?;
        s.write_all(line.as_bytes())?;
        s.write_all(b"\n")?;
        s.flush()?;
        Ok(())
    }

    /// Send a console command and wait for a reply line; returns (send → reply time, line).
    pub async fn command(&mut self, cmd: &str, reply: &Regex, timeout: Duration) -> Result<(Duration, String)> {
        let from = self.line_count();
        let t = Instant::now();
        self.send(cmd)?;
        match self.wait_line(reply, from, timeout).await {
            Some((_, at, line)) => Ok((at.saturating_duration_since(t), line)),
            None => bail!("no reply to `{cmd}` matching /{}/ within {timeout:?}", reply.as_str()),
        }
    }

    /// Wait until the Management Protocol reports the server as started.
    pub async fn wait_ready(&mut self, timeout: Duration) -> Result<ReadyTimes> {
        let deadline = Instant::now() + timeout;
        let done_re = Regex::new(r"Done \([0-9.,]+s\)!").expect("static regex");
        loop {
            if let Some(status) = self.child.try_wait()? {
                bail!("server exited during startup ({status}); see console log");
            }
            if Instant::now() > deadline {
                bail!("server not ready within {timeout:?}");
            }
            if self.mgmt.is_none() {
                self.mgmt = Mgmt::connect(self.opts.mgmt_port, &self.opts.secret).await.ok();
            }
            if let Some(m) = self.mgmt.as_mut() {
                match m.started().await {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => self.mgmt = None,
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mgmt_started_s = self.t_spawn.elapsed().as_secs_f64();
        let done_line_s =
            self.wait_line(&done_re, 0, Duration::from_secs(5)).await.map(|(_, t, _)| t.duration_since(self.t_spawn).as_secs_f64());
        Ok(ReadyTimes { done_line_s, mgmt_started_s })
    }

    pub async fn rpc(&mut self, method: &str, params: Option<serde_json::Value>) -> Result<serde_json::Value> {
        if self.mgmt.is_none() {
            self.mgmt = Some(Mgmt::connect(self.opts.mgmt_port, &self.opts.secret).await?);
        }
        let m = self.mgmt.as_mut().expect("set above");
        match m.call(method, params, Duration::from_secs(30)).await {
            Ok(v) => Ok(v),
            Err(e) => {
                self.mgmt = None;
                Err(e)
            }
        }
    }

    /// Console `stop`, wait for exit; SIGKILL after `timeout`. Returns seconds until exit.
    pub async fn stop(&mut self, timeout: Duration) -> Result<f64> {
        if self.exited {
            return Ok(0.0);
        }
        self.mgmt = None;
        let t = Instant::now();
        let _ = self.send("stop");
        loop {
            if self.child.try_wait()?.is_some() {
                self.exited = true;
                return Ok(t.elapsed().as_secs_f64());
            }
            if t.elapsed() > timeout {
                self.kill();
                bail!("server did not stop within {timeout:?}; killed");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn kill(&mut self) {
        if self.exited {
            return;
        }
        // SAFETY: plain kill(2) on our own child's pid.
        unsafe {
            libc::kill(self.pid as i32, libc::SIGKILL);
        }
        let _ = self.child.wait();
        self.exited = true;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
    }
}

pub fn shell_join(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,@+".contains(c)) {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Random 40-character alphanumeric management secret (vanilla `SecurityConfig.isValid`).
pub fn random_secret() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
        ^ (std::process::id() as u64).rotate_left(32);
    (0..40)
        .map(|_| {
            // xorshift64*
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            CHARS[(seed.wrapping_mul(0x2545F4914F6CDD1D) >> 58) as usize % CHARS.len()] as char
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_is_valid_for_vanilla() {
        let s = random_secret();
        assert_eq!(s.len(), 40);
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn properties_escape_like_java() {
        assert_eq!(escape_prop("minecraft:normal"), "minecraft\\:normal");
        assert_eq!(escape_prop("a=b"), "a\\=b");
        assert_eq!(escape_prop(" x"), "\\ x");
    }
}
