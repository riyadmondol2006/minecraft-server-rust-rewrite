//! Regression tests for bugs found by the real-user QA soak (docs/qa-findings.md). They run the
//! real `mcrs` binary like `e2e.rs`; need the official `server.jar` at the repository root
//! (vanilla data source) and are skipped without it. Ports 25730-25739 (bench/QA range).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};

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
    fn start(dir: &Path, port: u16, jar: &Path) -> Server {
        Self::start_impl(dir, port, jar, false)
    }

    /// `java`: run the official server instead (differential probes; libraries are extracted by
    /// the bundler into `dir` on first start).
    fn start_impl(dir: &Path, port: u16, jar: &Path, java: bool) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        if !dir.join("server.properties").exists() {
            std::fs::write(
                dir.join("server.properties"),
                format!(
                    "online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=4\nsimulation-distance=4\n\
                     level-seed=42\nlevel-type=minecraft\\:flat\nspawn-protection=0\nmanagement-server-enabled=false\n\
                     enforce-secure-profile=false\n"
                ),
            )
            .unwrap();
            std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
        }
        let mut cmd = if java {
            let mut c = Command::new("java");
            c.args(["-Xmx1500M", "-jar"]).arg(jar).arg("nogui");
            c
        } else {
            let mut c = Command::new(env!("CARGO_BIN_EXE_mcrs"));
            c.arg("--vanilla").arg(jar).arg("--threads").arg("2");
            c
        };
        let mut child =
            cmd.current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("spawn mcrs");
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                println!("[mcrs] {l}");
                let _ = tx.send(l);
            }
        });
        let s = Server { child, stdin, lines: rx };
        s.wait_for("Done (", Duration::from_secs(if java { 180 } else { 60 })).expect("server start");
        s
    }
    fn wait_for(&self, needle: &str, timeout: Duration) -> Option<String> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(200))
                && l.contains(needle)
            {
                return Some(l);
            }
        }
        None
    }
    fn console(&mut self, cmd: &str) {
        writeln!(self.stdin, "{cmd}").unwrap();
        self.stdin.flush().unwrap();
    }
    /// SIGKILL (no shutdown save), like a crash or the OOM killer.
    fn kill9(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// QA-1: vanilla `ChunkMap.saveChunksEagerly` writes a modified chunk within a tick or two (then at
/// most every 10 s), so a crash loses seconds of block changes. mcrs only saved dirty chunks at
/// the 5-minute autosave, losing every change since then on kill -9.
#[test]
fn qa1_block_changes_survive_kill9_within_seconds() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: server.jar not found at the repository root");
        return;
    };
    let dir = tempdir("qa1");
    let port = 25730;
    let mut s = Server::start(&dir, port, &jar);
    // a player keeps the spawn chunks loaded
    let mut log = SessionLog::default();
    let mut c = Client::join("127.0.0.1", port, "QaOne", &mut log).expect("join");
    // new chunks are saved eagerly right away and then have a 10 s cooldown (vanilla
    // nextChunkSaveTime); change the block once that window has passed
    c.play_for(Duration::from_secs(12), &mut log).expect("play");
    s.console("setblock 3 -60 3 minecraft:diamond_block");
    s.wait_for("Changed the block", Duration::from_secs(10)).expect("setblock reply");
    // well inside vanilla's eager-save window, far below the 5-minute autosave
    c.play_for(Duration::from_secs(3), &mut log).expect("play");
    s.kill9();
    drop(c);

    let mut s = Server::start(&dir, port, &jar);
    let mut log = SessionLog::default();
    let mut c = Client::join("127.0.0.1", port, "QaOne", &mut log).expect("rejoin");
    c.play_for(Duration::from_secs(2), &mut log).expect("play");
    s.console("execute if block 3 -60 3 minecraft:diamond_block");
    let found = s.wait_for("Test ", Duration::from_secs(10)).filter(|l| l.contains("Test passed"));
    s.console("stop");
    let _ = s.wait_for("Stopping the server", Duration::from_secs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(found.is_some(), "the block placed 3 s before kill -9 was lost (no eager chunk save)");
}

/// Read play packets for `ms`, answering keep-alives and teleports but never sending
/// `player_loaded`; returns the last teleport target.
fn pump_without_loaded(c: &mut Client, ms: u64, last_tp: &mut Option<(f64, f64, f64)>) {
    use mc_protocol::packets::play::{self, Clientbound as Cb};
    c.set_timeout(Some(Duration::from_millis(50)));
    let end = Instant::now() + Duration::from_millis(ms);
    let mut next_tick = Instant::now();
    while Instant::now() < end {
        if Instant::now() >= next_tick {
            c.send(&play::ClientTickEnd {}).unwrap();
            next_tick += Duration::from_millis(50);
        }
        let Some((id, body)) = c.recv().expect("recv") else { continue };
        match Cb::decode(id, &body) {
            Ok(Cb::KeepAlive(k)) => c.send(&play::KeepAlivePlay { id: k.id }).unwrap(),
            Ok(Cb::PingPlay(p)) => c.send(&play::PongPlay { id: p.id }).unwrap(),
            Ok(Cb::ChunkBatchFinished(_)) => c.send(&play::ChunkBatchReceived { desired_chunks_per_tick: 64.0 }).unwrap(),
            Ok(Cb::PlayerPosition(t)) => {
                let p = t.change.pos;
                c.send(&play::AcceptTeleportation { id: t.teleport_id, x: p.x, y: p.y, z: p.z, y_rot: 0.0, x_rot: 0.0 }).unwrap();
                *last_tp = Some((p.x, p.y, p.z));
            }
            Ok(Cb::Disconnect(d)) => panic!("disconnected: {}", d.reason.to_plain()),
            _ => {}
        }
    }
}

/// QA-2: vanilla treats a client as loaded 60 ticks after joining (and after respawning) even if
/// it never sends `player_loaded` (ServerGamePacketListenerImpl.tickClientLoadTimeout). mcrs
/// waited forever, silently ignoring every movement (and attack) of such a client.
#[test]
fn qa2_movement_accepted_after_client_load_timeout() {
    use mc_protocol::packets::play;
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: server.jar not found at the repository root");
        return;
    };
    let dir = tempdir("qa2");
    let port = 25731;
    let mut s = Server::start(&dir, port, &jar);
    let mut log = SessionLog::default();
    let mut c = Client::join("127.0.0.1", port, "QaTwo", &mut log).expect("join");
    let mut tp = None;
    // 4 s > the 60-tick timeout, no player_loaded
    pump_without_loaded(&mut c, 4000, &mut tp);
    let (x, y, z) = tp.expect("spawn teleport");
    c.send(&play::MovePlayerPos { x: x + 0.5, y, z, flags: 1 }).unwrap();
    c.send(&play::ClientTickEnd {}).unwrap();
    pump_without_loaded(&mut c, 500, &mut tp);
    // Read the server-side position directly. (A `tp @s ~ ~ ~` probe is answered, like vanilla,
    // with a *relative* teleport whose position fields are deltas, so it cannot be read as absolute.)
    s.console("data get entity QaTwo Pos[0]");
    let line = s.wait_for("has the following entity data", Duration::from_secs(10)).expect("data get reply");
    pump_without_loaded(&mut c, 200, &mut tp);
    s.console("stop");
    let _ = s.wait_for("Stopping the server", Duration::from_secs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    let nx: f64 = line.rsplit(' ').next().unwrap().trim().trim_end_matches('d').parse().expect("Pos[0] value");
    assert!((nx - (x + 0.5)).abs() < 1e-6, "server ignored the movement: x {nx} (moved to {})", x + 0.5);
}

/// QA-3: vanilla places a new player (and one respawning without a bed) at a random safe column
/// within the `respawn_radius` game rule (default 10) of the world spawn (PlayerSpawnFinder);
/// mcrs put everyone on the spawn block itself.
#[test]
fn qa3_new_players_spread_within_respawn_radius() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: server.jar not found at the repository root");
        return;
    };
    let dir = tempdir("qa3");
    let port = 25732;
    let mut s = Server::start(&dir, port, &jar);
    // the first player loads the spawn area (mcrs skips candidates in unloaded chunks)
    let mut log0 = SessionLog::default();
    let mut c0 = Client::join("127.0.0.1", port, "QaThree0", &mut log0).expect("join");
    c0.play_for(Duration::from_secs(2), &mut log0).expect("play");
    let _ = s.wait_for("QaThree0[", Duration::from_secs(5));
    let mut spots = Vec::new();
    let mut clients = Vec::new();
    for k in 1..=6 {
        let name = format!("QaThree{k}");
        let mut log = SessionLog::default();
        let c = Client::join("127.0.0.1", port, &name, &mut log).expect("join");
        let line = s.wait_for(&format!("{name}["), Duration::from_secs(10)).expect("login line");
        // "... logged in with entity id N at (x, y, z)"
        let at = line.rsplit_once(" at (").map(|x| x.1.trim_end_matches(')').to_owned()).expect("position");
        let v: Vec<f64> = at.split(',').map(|t| t.trim().parse().unwrap()).collect();
        spots.push((v[0], v[1], v[2]));
        clients.push(c);
    }
    s.console("stop");
    let _ = s.wait_for("Stopping the server", Duration::from_secs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    // flat world: spawn (0, -60, 0); every column is a valid candidate
    for &(x, y, z) in &spots {
        assert!(x.abs() <= 10.5 && z.abs() <= 10.5, "outside respawn_radius: {spots:?}");
        assert!((y - -60.0).abs() < 1e-9, "not on the surface: {spots:?}");
    }
    let distinct: std::collections::HashSet<(i64, i64)> = spots.iter().map(|p| (p.0 as i64, p.2 as i64)).collect();
    assert!(distinct.len() >= 3, "players were not spread around the spawn: {spots:?}");
}

/// QA-4: vanilla 26.3 `ServerPlayerGameMode.tick` passes `delayedTickStart` where
/// `incrementDestroyProgress` expects the ticks spent, so a STOP_DESTROY_BLOCK that arrives too
/// early completes only if speed × (start tick + 1) ≥ 1. A freshly joined player that stops
/// digging stone by hand (speed 1/1.5/100 per tick) right away never breaks it; mcrs "fixed" the
/// formula and broke the block after ~150 ticks. Both directions (fresh: never; online for
/// seconds: at once) were confirmed against server.jar with `vanilla_probe_delayed_destroy`.
#[test]
fn qa4_delayed_destroy_uses_vanilla_start_tick_quirk() {
    use mc_protocol::packets::play;
    use mc_protocol::types::BlockPos;
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: server.jar not found at the repository root");
        return;
    };
    let dir = tempdir("qa4");
    let port = 25733;
    let mut s = Server::start(&dir, port, &jar);
    let mut log = SessionLog::default();
    let mut c = Client::join("127.0.0.1", port, "QaFour", &mut log).expect("join");
    c.play_for(Duration::from_millis(1500), &mut log).expect("play");
    s.console("setblock 1 -60 1 minecraft:stone");
    s.wait_for("Changed the block", Duration::from_secs(10)).expect("setblock");
    c.play_for(Duration::from_millis(300), &mut log).expect("play");
    let pos = BlockPos { x: 1, y: -60, z: 1 };
    c.send(&play::PlayerAction { action: play::player_action::START_DESTROY_BLOCK, pos, direction: 1, sequence: 1 }).unwrap();
    c.send(&play::PlayerAction { action: play::player_action::STOP_DESTROY_BLOCK, pos, direction: 1, sequence: 2 }).unwrap();
    // 10 s ≫ the 150 ticks the corrected formula needs
    c.play_for(Duration::from_secs(10), &mut log).expect("play");
    s.console("execute if block 1 -60 1 minecraft:stone");
    let still = s.wait_for("Test ", Duration::from_secs(10)).filter(|l| l.contains("Test passed"));
    s.console("stop");
    let _ = s.wait_for("Stopping the server", Duration::from_secs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(still.is_some(), "stone broke: the delayed destroy did not follow vanilla's start-tick quirk");
}

/// Open socket file descriptors of a process (Linux).
#[cfg(target_os = "linux")]
fn socket_fds(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .map(|d| d.flatten().filter(|e| std::fs::read_link(e.path()).is_ok_and(|l| l.to_string_lossy().starts_with("socket:"))).count())
        .unwrap_or(0)
}

/// QA-5: the play-phase writer task kept a sender of its own channel, so when a client left
/// while nothing was queued for it, the task (socket write half, buffers, fd) never ended — one
/// leaked socket per quiet disconnect (CLOSE_WAIT), RSS growing with every session.
#[cfg(target_os = "linux")]
#[test]
fn qa5_sockets_released_after_clients_leave() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: server.jar not found at the repository root");
        return;
    };
    let dir = tempdir("qa5");
    let port = 25737;
    let mut s = Server::start(&dir, port, &jar);
    let pid = s.child.id();
    std::thread::sleep(Duration::from_millis(500));
    let before = socket_fds(pid);
    for round in 0..3 {
        let mut clients = Vec::new();
        for k in 0..6 {
            let mut log = SessionLog::default();
            let mut c = Client::join("127.0.0.1", port, &format!("QaFive{round}x{k}"), &mut log).expect("join");
            c.play_for(Duration::from_millis(300), &mut log).expect("play");
            clients.push(c);
        }
        // everyone leaves at the same moment: nothing is sent to the last ones afterwards
        drop(clients);
        std::thread::sleep(Duration::from_secs(2));
    }
    let after = socket_fds(pid);
    s.console("stop");
    let _ = s.wait_for("Stopping the server", Duration::from_secs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(after <= before, "socket fds grew from {before} to {after} after 18 sessions ended");
}

/// Spawn position from the first `player_position` of a session.
fn spawn_pos(log: &SessionLog) -> (i32, i32, i32) {
    use mc_protocol::packets::play::Clientbound as Cb;
    log.packets
        .iter()
        .find_map(|p| match p {
            Cb::PlayerPosition(t) => Some((t.change.pos.x.floor() as i32, t.change.pos.y.floor() as i32, t.change.pos.z.floor() as i32)),
            _ => None,
        })
        .expect("spawn teleport")
}

/// START + immediate STOP on the grass block east-below the player; returns (broken within
/// 400 ms, broken after 3 s).
fn early_stop_probe(s: &mut Server, c: &mut Client, log: &mut SessionLog, tag: &str) -> (bool, bool) {
    use mc_protocol::packets::play;
    use mc_protocol::types::BlockPos;
    let (x, y, z) = spawn_pos(log);
    let pos = BlockPos { x: x + 1, y: y - 1, z };
    c.send(&play::PlayerAction { action: play::player_action::START_DESTROY_BLOCK, pos, direction: 1, sequence: 100 }).unwrap();
    c.send(&play::PlayerAction { action: play::player_action::STOP_DESTROY_BLOCK, pos, direction: 1, sequence: 101 }).unwrap();
    c.play_for(Duration::from_millis(400), log).expect("play");
    let probe = |s: &mut Server| {
        s.console(&format!("execute if block {} {} {} minecraft:grass_block", pos.x, pos.y, pos.z));
        s.wait_for("Test ", Duration::from_secs(10)).is_some_and(|l| l.contains("Test failed"))
    };
    let early = probe(s);
    c.play_for(Duration::from_secs(3), log).expect("play");
    let late = probe(s);
    eprintln!("[{tag}] early STOP at {pos:?}: broken within 400 ms = {early}, after 3 s = {late}");
    (early, late)
}

/// Differential probe (run with `--ignored --nocapture`): the same early-STOP digging against the
/// official server and mcrs, for a player online ~4 s and a freshly joined one. Prints both.
#[test]
#[ignore]
fn vanilla_probe_delayed_destroy() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: server.jar not found at the repository root");
        return;
    };
    let mut results = Vec::new();
    for (java, port) in [(true, 25734), (false, 25735)] {
        let tag = if java { "java" } else { "mcrs" };
        let dir = tempdir(&format!("probe-{tag}"));
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=4\nsimulation-distance=4\nlevel-seed=42\n\
             level-type=minecraft\\:flat\nspawn-protection=0\nmanagement-server-enabled=false\nenforce-secure-profile=false\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
        let mut s = Server::start_impl(&dir, port, &jar, java);
        let mut la = SessionLog { keep_packets: true, ..Default::default() };
        let mut a = Client::join("127.0.0.1", port, "Settled", &mut la).expect("join");
        a.play_for(Duration::from_secs(4), &mut la).expect("play");
        let settled = early_stop_probe(&mut s, &mut a, &mut la, &format!("{tag} settled (~80 ticks)"));
        let mut lf = SessionLog { keep_packets: true, ..Default::default() };
        let mut f = Client::join("127.0.0.1", port, "Fresh", &mut lf).expect("join");
        f.play_for(Duration::from_millis(300), &mut lf).expect("play");
        let fresh = early_stop_probe(&mut s, &mut f, &mut lf, &format!("{tag} fresh (~6 ticks)"));
        s.console("stop");
        let _ = s.wait_for("Stopping", Duration::from_secs(20));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
        results.push((tag, settled, fresh));
    }
    eprintln!("RESULTS (early broken, broken after 3 s): {results:?}");
}

fn tempdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mcrs-qa-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
