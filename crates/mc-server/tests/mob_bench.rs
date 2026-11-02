//! MSPT benchmark (agent A; opt-in): 500 zombies pathfinding towards a survival player at night
//! on a superflat world, measured with `/tick query` after a warm-up, on mcrs and (if
//! `server.jar` is present) on the official server with the same script.
//!
//! `cargo test -p mc-server --test mob_bench -- --ignored --nocapture` (the workspace test
//! profile builds with opt-level 2; a `--release` run uses fat LTO).
//! Ports 25816/25817.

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

struct Server {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Server {
    fn start(mut cmd: Command, dir: &Path, port: u16) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "online-mode=false\nserver-port={port}\nwhite-list=false\nenforce-secure-profile=false\nview-distance=6\nsimulation-distance=6\n\
                 level-seed=4242\nlevel-type=minecraft\\:flat\ngenerate-structures=false\nspawn-protection=0\ndifficulty=normal\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
        let mut child = cmd.current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn");
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        let s = Server { child, stdin, lines: rx };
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
        panic!("timed out waiting for {needle:?}");
    }
    fn console(&mut self, cmd: &str) {
        writeln!(self.stdin, "{cmd}").unwrap();
        self.stdin.flush().unwrap();
    }
    /// `/tick query` → the average milliseconds per tick
    fn mspt(&mut self) -> f64 {
        while self.lines.try_recv().is_ok() {}
        self.console("tick query");
        let l = self.wait_for("Average time per tick", Duration::from_secs(10));
        let i = l.find("Average time per tick: ").unwrap() + "Average time per tick: ".len();
        l[i..].trim_start().split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap().parse().unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Watcher {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    fn join(port: u16) -> Watcher {
        let mut log = SessionLog::default();
        let mut c = Client::join("127.0.0.1", port, "Bait", &mut log).expect("join");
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

fn run(name: &str, cmd: Command, port: u16) -> (f64, f64) {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-a");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let mut s = Server::start(cmd, dir.path(), port);
    let _w = Watcher::join(port);
    std::thread::sleep(Duration::from_secs(3));
    for c in [
        "gamerule spawn_mobs false",
        "gamerule max_entity_cramming 0",
        "time set 18000",
        "effect give Bait minecraft:resistance infinite 255 true",
    ] {
        s.console(c);
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(2));
    let idle = s.mspt();
    // 500 zombies on a ring 12..30 blocks around the world spawn
    let mut n = 0;
    'outer: for ring in 0..20 {
        let r = 12.0 + ring as f64;
        for k in 0..25 {
            let a = k as f64 / 25.0 * std::f64::consts::TAU + ring as f64 * 0.37;
            s.console(&format!("summon minecraft:zombie {:.1} -60 {:.1}", r * a.cos(), r * a.sin()));
            n += 1;
            if n == 500 {
                break 'outer;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // warm up 30 s, then average the last 100 ticks (tick query's window)
    std::thread::sleep(Duration::from_secs(30));
    let busy = s.mspt();
    // sanity: the bait is alive (zombies kept chasing) and all zombies exist
    while s.lines.try_recv().is_ok() {}
    s.console("data get entity Bait Health");
    // vanilla: "Bait has the following entity data: 20.0f"; mcrs: "commands.data.get[Health, …]"
    let health = s.wait_for("Bait", Duration::from_secs(10));
    s.console("kill @e[type=minecraft:zombie]");
    let killed = s.wait_for("Killed", Duration::from_secs(10));
    eprintln!("BENCH {name}: idle {idle:.2} ms/tick, 500 pathfinding zombies {busy:.2} ms/tick | {} | {}", health.trim(), killed.trim());
    s.console("stop");
    std::thread::sleep(Duration::from_secs(3));
    (idle, busy)
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn mspt_500_pathfinding_zombies() {
    let jar = vanilla_jar();
    let mut mcrs = Command::new(env!("CARGO_BIN_EXE_mcrs"));
    if let Some(j) = &jar {
        mcrs.arg("--vanilla").arg(j);
    }
    mcrs.arg("--threads").arg("4");
    let (_, m) = run("mcrs", mcrs, 25816);
    if let Some(j) = jar {
        let mut java = Command::new("java");
        java.arg("-Xmx2G").arg("-jar").arg(&j).arg("nogui");
        let (_, v) = run("vanilla", java, 25817);
        eprintln!("BENCH ratio vanilla/mcrs: {:.2}x", v / m.max(0.001));
    }
    assert!(m < 50.0, "mcrs keeps 20 TPS with 500 pathfinding zombies ({m:.2} ms/tick)");
}
