//! End-to-end tests of the world pipeline (agent D, ports 25860–25879): the real `mcrs` binary
//! and the protocol test client on a default noise world.
//!
//! * `noise_world_structures_and_light`: two players join a seed-12345 world (vanilla spawn
//!   search), chunks arrive lit, a village is visible (its bell block entity is in the chunk
//!   packets), and a torch placed with `/setblock` reaches the *other* client as a
//!   `light_update` with the torch's block light.
//! * `pregen_10k_keeps_tps` (ignored): `mcrs:pregen/start` over 101×101 = 10,201 chunks while a
//!   player is online; reports chunks/s, MSPT p99, TPS and RSS from `mcrs:metrics` / `/proc`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::Clientbound as Cb;

const SECRET: &str = "worldPipelineSecretWorldPipelineSecret12";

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
    fn start(dir: &Path, port: u16, mgmt: u16, jar: &Path, extra: &str, threads: usize) -> Server {
        std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
        Self::start_keep_toml(dir, port, mgmt, jar, extra, threads)
    }
    fn start_keep_toml(dir: &Path, port: u16, mgmt: u16, jar: &Path, extra: &str, threads: usize) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "{extra}online-mode=false\nserver-port={port}\nwhite-list=false\nspawn-protection=0\n\
                 management-server-enabled=true\nmanagement-server-host=127.0.0.1\nmanagement-server-port={mgmt}\n\
                 management-server-tls-enabled=false\nmanagement-server-secret={SECRET}\n"
            ),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_mcrs"))
            .arg("--vanilla")
            .arg(jar)
            .arg("--threads")
            .arg(threads.to_string())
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
        s.wait_for("Done (", Duration::from_secs(300));
        s
    }
    fn wait_for(&self, needle: &str, timeout: Duration) -> String {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(200))
                && l.contains(needle)
            {
                return l;
            }
        }
        panic!("timed out waiting for log line containing {needle:?}");
    }
    fn console(&mut self, cmd: &str) {
        writeln!(self.stdin, "{cmd}").unwrap();
        self.stdin.flush().unwrap();
    }
    fn pid(&self) -> u32 {
        self.child.id()
    }
    fn stop(mut self) {
        self.console("stop");
        // a stop saves every loaded chunk (view distance 64: ~18,000)
        let end = Instant::now() + Duration::from_secs(600);
        while Instant::now() < end {
            if let Ok(Some(st)) = self.child.try_wait() {
                assert!(st.success(), "mcrs exited with {st}");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        panic!("mcrs did not stop within 600 s");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn join(port: u16, name: &str) -> (Client, SessionLog) {
    let mut log = SessionLog { keep_packets: true, keep_chunks: true, ..Default::default() };
    let c = Client::join("127.0.0.1", port, name, &mut log).unwrap_or_else(|e| panic!("{name} join failed: {e}"));
    (c, log)
}

fn play(c: &mut (Client, SessionLog), ms: u64) {
    c.0.play_for(Duration::from_millis(ms), &mut c.1).expect("play");
    assert!(c.1.disconnect.is_none(), "unexpected disconnect: {:?}", c.1.disconnect);
}

fn ws_call(port: u16, method: &str, params: serde_json::Value) -> serde_json::Value {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut req = format!("ws://127.0.0.1:{port}").into_client_request().unwrap();
        req.headers_mut().insert("Authorization", format!("Bearer {SECRET}").parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let msg = serde_json::json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        ws.send(Message::Text(msg.to_string().into())).await.unwrap();
        loop {
            let m = tokio::time::timeout(Duration::from_secs(20), ws.next()).await.expect("ws timeout").unwrap().unwrap();
            if let Message::Text(t) = m {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v.get("id") == Some(&serde_json::json!(7)) {
                    return v;
                }
            }
        }
    })
}

fn rss_mib(pid: u32) -> f64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

/// Light layer value at local (x, y, z) of a 2048-byte nibble array.
fn nibble(a: &[u8], x: i32, y: i32, z: i32) -> u8 {
    let i = ((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize;
    (a[i >> 1] >> ((i & 1) * 4)) & 15
}

#[test]
fn noise_world_structures_and_light() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25860, 25861);
    let mut srv = Server::start(dir.path(), port, mgmt, &jar, "level-seed=12345\nview-distance=4\nsimulation-distance=4\n", 4);
    let mut alice = join(port, "Alice");
    let mut bob = join(port, "Bob");
    for _ in 0..20 {
        play(&mut alice, 250);
        play(&mut bob, 250);
    }
    assert!(alice.1.chunks.len() >= 60, "alice got {} chunks", alice.1.chunks.len());
    let login = alice.1.login.clone().unwrap();
    assert!(!login.spawn.is_flat);
    // every chunk packet carries engine light: sky layers for the open sky
    for ch in alice.1.chunk_packets.values() {
        assert!(!ch.light.sky_updates.is_empty(), "chunk {},{} without sky light", ch.x, ch.z);
    }

    // a village (seed 12345 village_plains around chunks -12..-9, -56..-50): its bell
    srv.console("op Alice");
    // management API teleport (independent of the command engine)
    for name in ["Alice", "Bob"] {
        let r = ws_call(mgmt, "mcrs:players/teleport", serde_json::json!({ "player": name, "x": -168.0, "y": 120.0, "z": -848.0 }));
        assert!(r.get("error").is_none(), "teleport {name}: {r}");
    }
    let bell = mc_data::registries::BLOCK_ENTITY_TYPE.id_of("minecraft:bell").unwrap() as i32;
    let mut seen_bell = false;
    for _ in 0..120 {
        play(&mut alice, 250);
        play(&mut bob, 250);
        if alice.1.chunk_packets.values().any(|c| c.block_entities.iter().any(|b| b.kind == bell)) {
            seen_bell = true;
            break;
        }
    }
    assert!(seen_bell, "the plains village's bell arrives in the chunk packets ({} chunks)", alice.1.chunks.len());

    // torch: Bob receives the light update of the chunk with the torch's block light (14)
    let (tx, ty, tz) = (-168, 200, -848);
    bob.1.packets.clear();
    srv.console(&format!("setblock {tx} {ty} {tz} minecraft:torch"));
    let mut got = None;
    for _ in 0..40 {
        play(&mut alice, 100);
        play(&mut bob, 100);
        got = bob.1.packets.iter().find_map(|p| match p {
            Cb::LightUpdate(l) if l.x == tx >> 4 && l.z == tz >> 4 && !l.light.block_updates.is_empty() => Some(l.clone()),
            _ => None,
        });
        if got.is_some() {
            break;
        }
    }
    let l = got.expect("Bob received a light_update for the torch chunk");
    // light section index of the torch = section - (min section - 1)
    let idx = ((ty >> 4) - (-64 >> 4) + 1) as usize;
    let k = (0..=idx).filter(|&i| l.light.block_y_mask.get(i)).count();
    assert!(l.light.block_y_mask.get(idx), "torch section in the block mask");
    assert_eq!(nibble(&l.light.block_updates[k - 1], tx, ty, tz), 14, "block light at the torch");
    drop(alice);
    drop(bob);
    srv.stop();
    let region = dir.path().join("world/dimensions/minecraft/overworld/region");
    assert!(std::fs::read_dir(&region).unwrap().count() > 0);
}

#[test]
#[ignore]
fn pregen_10k_keeps_tps() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let radius: i64 = std::env::var("MCRS_PREGEN_RADIUS").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
    let threads: usize = std::env::var("MCRS_PREGEN_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-d");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let (port, mgmt) = (25862, 25863);
    let srv = Server::start(dir.path(), port, mgmt, &jar, "level-seed=987654321\nview-distance=8\nsimulation-distance=6\n", threads);
    let mut p = join(port, "Watcher");
    play(&mut p, 2000);
    let r = ws_call(
        mgmt,
        "mcrs:pregen/start",
        serde_json::json!([{ "dimension": "minecraft:overworld", "center_x": 300, "center_z": 300, "radius_chunks": radius }]),
    );
    let id = r["result"]["id"].as_u64().expect("task id");
    let started = Instant::now();
    let mut peak_rss = 0f64;
    let mut worst_p99 = 0f64;
    let mut tps_min = f64::MAX;
    loop {
        play(&mut p, 1000);
        let m = ws_call(mgmt, "mcrs:metrics", serde_json::json!([]));
        let mspt = &m["result"]["mspt"];
        worst_p99 = worst_p99.max(mspt["p99"].as_f64().unwrap_or(0.0));
        tps_min = tps_min.min(m["result"]["tps"].as_f64().unwrap_or(20.0));
        peak_rss = peak_rss.max(rss_mib(srv.pid()));
        let st = ws_call(mgmt, "mcrs:pregen/status", serde_json::json!([{ "id": id }]));
        let s = &st["result"];
        if s["state"] == "done" {
            let secs = started.elapsed().as_secs_f64();
            let total = s["total"].as_u64().unwrap();
            println!(
                "PREGEN {total} chunks in {secs:.1}s = {:.0} chunks/s ({threads} threads); MSPT p99 (worst 1-min window) {worst_p99:.2} ms; \
                 min TPS {tps_min:.2}; peak RSS {peak_rss:.0} MiB; final metrics {}",
                total as f64 / secs,
                m["result"]
            );
            assert!(tps_min >= 19.5, "TPS dropped to {tps_min}");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(3600), "pregen did not finish: {s}");
    }
    drop(p);
    srv.stop();
}

/// Chunks in vanilla's `ChunkTrackingView` of view distance `v` (with the neighbour ring).
fn tracking_view_size(v: i32) -> usize {
    let mut n = 0;
    for dx in -(v + 1)..=(v + 1) {
        for dz in -(v + 1)..=(v + 1) {
            let (a, b) = (((dx as i64).abs() - 2).max(0), ((dz as i64).abs() - 2).max(0));
            if a * a + b * b < (v as i64) * (v as i64) {
                n += 1;
            }
        }
    }
    n
}

/// View distance 64 (mcrs.toml `limits.view-distance-cap = 64`, client requests 64): time until
/// the whole tracking view has arrived, MSPT and RSS per loaded chunk.
#[test]
#[ignore]
fn view_distance_64() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-d");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    std::fs::write(dir.path().join("mcrs.toml"), "[skins]\nenabled = false\n[limits]\nview-distance-cap = 64\n").unwrap();
    let (port, mgmt) = (25866, 25867);
    let srv = {
        // Server::start writes its own mcrs.toml; write ours again after it starts is too late,
        // so start with the extra keys in server.properties and the cap in mcrs.toml below.
        std::fs::write(dir.path().join("eula.txt"), "eula=true\n").unwrap();
        Server::start_keep_toml(dir.path(), port, mgmt, &jar, "level-seed=12345\nview-distance=64\nsimulation-distance=8\n", 8)
    };
    let mut p = join(port, "Far");
    p.1.keep_chunks = false;
    p.0.send(&mc_protocol::packets::play::ClientInformationPlay {
        info: mc_protocol::packets::config::ClientInformation { view_distance: 64, allows_listing: true, ..Default::default() },
    })
    .unwrap();
    let want = tracking_view_size(64);
    let started = Instant::now();
    let mut worst_p99 = 0f64;
    let mut peak_rss = 0f64;
    loop {
        play(&mut p, 1000);
        let m = ws_call(mgmt, "mcrs:metrics", serde_json::json!([]));
        worst_p99 = worst_p99.max(m["result"]["mspt"]["p99"].as_f64().unwrap_or(0.0));
        peak_rss = peak_rss.max(rss_mib(srv.pid()));
        let got = p.1.chunks.len();
        if got >= want {
            let loaded: u64 = m["result"]["loaded_chunks"]["minecraft:overworld"].as_u64().unwrap_or(0);
            println!(
                "VIEW64 {got} chunks (tracking view {want}) in {:.1}s; MSPT p99 (worst window) {worst_p99:.2} ms, TPS {}; \
                 RSS {:.0} MiB (peak {peak_rss:.0}) with {loaded} full chunks loaded = {:.1} KiB per loaded chunk (whole process)",
                started.elapsed().as_secs_f64(),
                m["result"]["tps"],
                rss_mib(srv.pid()),
                rss_mib(srv.pid()) * 1024.0 / loaded.max(1) as f64
            );
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(1800), "only {got}/{want} chunks");
    }
    drop(p);
    srv.stop();
}
