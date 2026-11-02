//! Differential per-tick trajectory test against the official 26.3 server (agent A; opt-in:
//! launches Java). `cargo test -p mc-server --test physics_diff -- --ignored --nocapture`
//!
//! Both servers get the same superflat world, a watcher client keeping the area loaded, frozen
//! ticks, and the same console script: summon NoAI mobs / an item / an arrow with fixed motion
//! (NBT summons skip `finalizeSpawn`, so nothing random is involved), then `tick step 1` and read
//! `Pos` / `Motion` back with `data get entity` after every tick, plus a `/damage … at` knockback
//! and the fall damage of the landing mob. Every value must match exactly. Ports 25810/25811.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play;

fn vanilla_jar() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    p.is_file().then(|| p.canonicalize().unwrap())
}

const PROPS: &str = "online-mode=false\nwhite-list=false\nenforce-secure-profile=false\nview-distance=4\nsimulation-distance=4\n\
level-seed=4242\nlevel-type=minecraft\\:flat\ngenerate-structures=false\nspawn-protection=0\ndifficulty=normal\n";

struct Server {
    name: &'static str,
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Server {
    fn start(name: &'static str, mut cmd: Command, dir: &Path, port: u16) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(dir.join("server.properties"), format!("{PROPS}server-port={port}\n")).unwrap();
        std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
        let mut child = cmd.current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn server");
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        let s = Server { name, child, stdin, lines: rx };
        s.wait_for("Done (", Duration::from_secs(240));
        s
    }
    fn wait_for(&self, needle: &str, timeout: Duration) -> String {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(100))
                && l.contains(needle)
            {
                return l;
            }
        }
        panic!("{}: timed out waiting for {needle:?}", self.name);
    }
    fn drain(&self) {
        while let Ok(l) = self.lines.try_recv() {
            if std::env::var_os("PHYS_DEBUG").is_some() {
                eprintln!("[{}] {l}", self.name);
            }
        }
    }
    fn console(&mut self, cmd: &str) {
        writeln!(self.stdin, "{cmd}").unwrap();
        self.stdin.flush().unwrap();
    }
    /// Run a `data get` style query and return the text after the vanilla feedback prefix.
    fn query(&mut self, cmd: &str) -> String {
        self.drain();
        self.console(cmd);
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(100)) {
                if std::env::var_os("PHYS_DEBUG").is_some() {
                    eprintln!("[{}] {l}", self.name);
                }
                if let Some(i) = l.find("has the following entity data: ") {
                    return l[i + "has the following entity data: ".len()..].trim().to_owned();
                }
                // mcrs (agent C) prints the untranslated key: commands.data.get[<path>, <name>, <value>]
                if let Some(i) = l.find("commands.data.get[") {
                    let rest = &l[i + "commands.data.get[".len()..];
                    let rest = rest.strip_suffix(']').unwrap_or(rest);
                    let mut parts = rest.splitn(3, ", ");
                    let _ = (parts.next(), parts.next());
                    return parts.next().unwrap_or("").trim().to_owned();
                }
                if l.contains("No entity was found") || l.contains("Found no elements") {
                    return "<none>".into();
                }
            }
        }
        panic!("{}: no answer to {cmd:?}", self.name);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Parse an SNBT list/number answer into doubles (`[1.0d, 2.5d]`, `20.0f`, `1b`).
fn numbers(s: &str) -> Vec<f64> {
    s.trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .filter_map(|p| {
            let p = p.trim().trim_end_matches(['d', 'f', 'b', 's', 'L', 'D', 'F', 'B', 'S']);
            p.parse::<f64>().ok()
        })
        .collect()
}

/// A watcher client that keeps the spawn area loaded until dropped.
struct Watcher {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    fn join(port: u16) -> Watcher {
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

/// The scripted scenario on one server; returns every recorded answer, labelled.
fn scenario(s: &mut Server) -> Vec<(String, Vec<f64>)> {
    for c in [
        "gamerule spawn_mobs false",
        "gamemode creative Watcher",
        "tick freeze",
        // a falling zombie with a sideways push (lands, takes fall damage, slides with friction)
        "summon minecraft:zombie 30.5 -52.0 30.5 {NoAI:1b,Tags:[\"a\"],Motion:[0.2d,0.4d,-0.1d]}",
        // a standing zombie that gets knocked back from (33.5, -60, 30.5)
        "summon minecraft:zombie 34.5 -60.0 30.5 {NoAI:1b,Tags:[\"b\"]}",
        // an item and an arrow in flight
        "summon minecraft:item 30.5 -55.0 36.5 {Item:{id:\"minecraft:stone\",count:1},Tags:[\"c\"],PickupDelay:32767s,Motion:[0.1d,0.3d,0.05d]}",
        "summon minecraft:arrow 36.5 -55.0 36.5 {Tags:[\"d\"],Motion:[0.3d,0.4d,0.6d]}",
    ] {
        s.console(c);
        std::thread::sleep(Duration::from_millis(150));
    }
    std::thread::sleep(Duration::from_millis(500));
    let mut out = Vec::new();
    for step in 0..40 {
        if step == 3 {
            s.console("damage @e[tag=b,limit=1] 1 minecraft:mob_attack at 33.5 -60.0 30.5");
            std::thread::sleep(Duration::from_millis(150));
        }
        s.console("tick step 1");
        std::thread::sleep(Duration::from_millis(250));
        for tag in ["a", "b", "c", "d"] {
            for key in ["Pos", "Motion"] {
                let r = s.query(&format!("data get entity @e[tag={tag},limit=1] {key}"));
                out.push((format!("t{step} {tag} {key} {r}"), numbers(&r)));
            }
        }
    }
    for (tag, key) in [("a", "Health"), ("a", "Fire"), ("a", "HurtTime"), ("a", "OnGround"), ("b", "Health"), ("b", "Fire"), ("b", "HurtTime")] {
        let r = s.query(&format!("data get entity @e[tag={tag},limit=1] {key}"));
        out.push((format!("end {tag} {key} {r}"), numbers(&r)));
    }
    out
}

#[test]
#[ignore = "launches the official server (Java); run with --ignored"]
fn trajectories_match_vanilla() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-a");
    std::fs::create_dir_all(&base).unwrap();
    let vdir = tempfile::tempdir_in(&base).unwrap();
    let mdir = tempfile::tempdir_in(&base).unwrap();
    let mut java = Command::new("java");
    java.arg("-Xmx1G").arg("-jar").arg(&jar).arg("nogui");
    let mut vanilla = Server::start("vanilla", java, vdir.path(), 25810);
    let mut mcrs_cmd = Command::new(env!("CARGO_BIN_EXE_mcrs"));
    mcrs_cmd.arg("--vanilla").arg(&jar).arg("--threads").arg("2");
    let mut mcrs = Server::start("mcrs", mcrs_cmd, mdir.path(), 25811);
    let _wv = Watcher::join(25810);
    let _wm = Watcher::join(25811);
    std::thread::sleep(Duration::from_secs(3));
    let v = scenario(&mut vanilla);
    let m = scenario(&mut mcrs);
    let mut mismatches = 0;
    for (a, b) in v.iter().zip(m.iter()) {
        if a.1 != b.1 {
            mismatches += 1;
            if mismatches <= 40 {
                eprintln!("MISMATCH\n  vanilla: {}\n  mcrs:    {}", a.0, b.0);
            }
        }
    }
    eprintln!("{} values compared, {mismatches} mismatches", v.len());
    vanilla.console("stop");
    mcrs.console("stop");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(v.len(), m.len());
    assert_eq!(mismatches, 0, "per-tick trajectories differ from vanilla");
}
