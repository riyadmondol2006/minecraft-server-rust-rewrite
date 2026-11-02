//! Shared harness for agent A2's server-level tests: launch the official server / mcrs in a temp
//! directory under `run/gameplay-a2/`, drive the console, keep chunks loaded with a watcher
//! client. Ports 25800-25819.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play;

pub fn vanilla_jar() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    p.is_file().then(|| p.canonicalize().unwrap())
}

pub fn run_dir() -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-a2");
    std::fs::create_dir_all(&base).unwrap();
    base
}

pub const PROPS: &str = "online-mode=false\nwhite-list=false\nenforce-secure-profile=false\nview-distance=4\nsimulation-distance=4\n\
level-seed=4242\nlevel-type=minecraft\\:flat\ngenerate-structures=false\nspawn-protection=0\ndifficulty=normal\n";

pub struct Server {
    pub name: &'static str,
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    /// every line seen (for panic / error scans)
    pub log: Vec<String>,
}

impl Server {
    pub fn start(name: &'static str, mut cmd: Command, dir: &Path, port: u16) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(dir.join("server.properties"), format!("{PROPS}server-port={port}\n")).unwrap();
        std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
        let mut child =
            cmd.current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("spawn server");
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx2.send(format!("[stderr] {l}"));
            }
        });
        let mut s = Server { name, child, stdin, lines: rx, log: Vec::new() };
        s.wait_for("Done (", Duration::from_secs(240));
        s
    }
    pub fn vanilla(dir: &Path, port: u16) -> Option<Server> {
        let jar = vanilla_jar()?;
        let mut c = Command::new("java");
        c.arg("-Xmx1G").arg("-jar").arg(&jar).arg("nogui");
        Some(Server::start("vanilla", c, dir, port))
    }
    pub fn mcrs(dir: &Path, port: u16) -> Option<Server> {
        let jar = vanilla_jar()?;
        let mut c = Command::new(env!("CARGO_BIN_EXE_mcrs"));
        c.arg("--vanilla").arg(&jar).arg("--threads").arg("2");
        Some(Server::start("mcrs", c, dir, port))
    }
    fn recv(&mut self, t: Duration) -> Option<String> {
        let l = self.lines.recv_timeout(t).ok()?;
        if std::env::var_os("A2_DEBUG").is_some() {
            eprintln!("[{}] {l}", self.name);
        }
        self.log.push(l.clone());
        Some(l)
    }
    pub fn wait_for(&mut self, needle: &str, timeout: Duration) -> String {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Some(l) = self.recv(Duration::from_millis(100))
                && l.contains(needle)
            {
                return l;
            }
        }
        panic!("{}: timed out waiting for {needle:?}", self.name);
    }
    pub fn drain(&mut self) {
        while self.recv(Duration::from_millis(1)).is_some() {}
    }
    pub fn console(&mut self, cmd: &str) {
        writeln!(self.stdin, "{cmd}").unwrap();
        self.stdin.flush().unwrap();
    }
    /// Console commands with a short pause after each.
    pub fn script(&mut self, cmds: &[&str]) {
        for c in cmds {
            self.console(c);
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    /// Run a `data get` query; the value text after the feedback prefix (`<none>` when no entity).
    pub fn query(&mut self, cmd: &str) -> String {
        self.drain();
        self.console(cmd);
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Some(l) = self.recv(Duration::from_millis(100)) {
                if let Some(i) = l.find("has the following entity data: ") {
                    return l[i + "has the following entity data: ".len()..].trim().to_owned();
                }
                if let Some(i) = l.find("has the following block data: ") {
                    return l[i + "has the following block data: ".len()..].trim().to_owned();
                }
                if let Some(i) = l.find("commands.data.get[") {
                    let rest = &l[i + "commands.data.get[".len()..];
                    let rest = rest.strip_suffix(']').unwrap_or(rest);
                    let mut parts = rest.splitn(3, ", ");
                    let _ = (parts.next(), parts.next());
                    return parts.next().unwrap_or("").trim().to_owned();
                }
                if l.contains("No entity was found")
                    || l.contains("Found no elements")
                    || l.contains("commands.data.get.invalid")
                    || l.contains("argument.entity.notfound")
                {
                    return "<none>".into();
                }
            }
        }
        panic!("{}: no answer to {cmd:?}", self.name);
    }
    /// Lines that indicate a crash or an internal error.
    pub fn problems(&self) -> Vec<String> {
        self.log.iter().filter(|l| l.contains("panicked") || l.contains("RUST_BACKTRACE") || l.contains(" ERROR ")).cloned().collect()
    }
    pub fn stop(&mut self) {
        self.console("stop");
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
            self.drain();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Parse an SNBT list/number answer into doubles (`[1.0d, 2.5d]`, `20.0f`, `1b`).
pub fn numbers(s: &str) -> Vec<f64> {
    s.trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .filter_map(|p| {
            let p = p.trim().trim_end_matches(['d', 'f', 'b', 's', 'L', 'D', 'F', 'B', 'S']);
            p.parse::<f64>().ok()
        })
        .collect()
}

/// A watcher client that keeps the spawn area loaded until dropped.
pub struct Watcher {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    pub fn join(port: u16) -> Watcher {
        let mut log = SessionLog::default();
        let mut c = Client::join("127.0.0.1", port, "Watcher", &mut log).expect("watcher join");
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let handle = std::thread::spawn(move || {
            while !s2.load(Ordering::Relaxed) {
                if c.play_for(Duration::from_millis(50), &mut log).is_err() {
                    break;
                }
                let _ = c.send(&play::ClientTickEnd {});
                log.packets.clear();
            }
        });
        Watcher { stop, handle: Some(handle) }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
