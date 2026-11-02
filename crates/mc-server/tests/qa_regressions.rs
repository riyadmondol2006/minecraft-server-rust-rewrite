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
        let mut child = Command::new(env!("CARGO_BIN_EXE_mcrs"))
            .arg("--vanilla")
            .arg(jar)
            .arg("--threads")
            .arg("2")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn mcrs");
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
        s.wait_for("Done (", Duration::from_secs(60)).expect("server start");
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
    s.console("execute as QaTwo at @s run tp @s ~ ~ ~");
    tp = None;
    pump_without_loaded(&mut c, 2000, &mut tp);
    s.console("stop");
    let _ = s.wait_for("Stopping the server", Duration::from_secs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    let (nx, _, _) = tp.expect("teleport reply to the execute/tp probe");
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
/// formula and broke the block after ~150 ticks.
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

fn tempdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mcrs-qa-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
