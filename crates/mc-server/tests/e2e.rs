//! End-to-end tests: run the real `mcrs` binary and drive it with the protocol test client.
//! Needs the user's official `server.jar` at the repository root (vanilla data source); skipped
//! otherwise. Ports 25611-25615 / 25711-25715 (protocol/server agent range).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::{self, Clientbound as Cb};
use mc_protocol::types::{BlockPos, Direction, Hand, ItemStack};

const SECRET: &str = "e2eSecretE2eSecretE2eSecretE2eSecret1234";

fn vanilla_jar() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    p.is_file().then(|| p.canonicalize().unwrap())
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    port: u16,
}

impl Server {
    fn start(dir: &Path, port: u16, mgmt: u16, jar: &Path) -> Server {
        Self::start_with(dir, port, mgmt, jar, "", &[])
    }
    fn start_with(dir: &Path, port: u16, mgmt: u16, jar: &Path, extra: &str, env: &[(&str, String)]) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        if !dir.join("server.properties").exists() {
            let online = if extra.contains("online-mode=true") { "" } else { "online-mode=false\n" };
            let extra = &extra.replace("level-type=noise\n", "");
            std::fs::write(
                dir.join("server.properties"),
                format!(
                    "{extra}{online}server-port={port}\nwhite-list=false\nview-distance=4\nsimulation-distance=4\n\
                     level-seed=42\nlevel-type=minecraft\\:flat\nmotd=mcrs e2e\nspawn-protection=0\nmanagement-server-enabled=true\n\
                     management-server-host=127.0.0.1\nmanagement-server-port={mgmt}\nmanagement-server-tls-enabled=false\n\
                     management-server-secret={SECRET}\nenforce-secure-profile=false\n"
                ),
            )
            .unwrap();
        }
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcrs"));
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .arg("--vanilla")
            .arg(jar)
            .arg("--threads")
            .arg("4")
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
        let s = Server { child, stdin, lines: rx, port };
        s.wait_for("Done (", Duration::from_secs(60));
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
    fn stop(mut self) {
        self.console("stop");
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if let Ok(Some(st)) = self.child.try_wait() {
                assert!(st.success(), "mcrs exited with {st}");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        panic!("mcrs did not stop within 30 s");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn join(port: u16, name: &str) -> (Client, SessionLog) {
    let mut log = SessionLog { keep_packets: true, ..Default::default() };
    let c = Client::join("127.0.0.1", port, name, &mut log).unwrap_or_else(|e| panic!("{name} join failed: {e}"));
    (c, log)
}

fn tick(c: &mut Client, log: &mut SessionLog, ms: u64) {
    c.play_for(Duration::from_millis(ms), log).expect("play");
    assert!(log.disconnect.is_none(), "unexpected disconnect: {:?}", log.disconnect);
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
            let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("ws timeout").unwrap().unwrap();
            if let Message::Text(t) = m {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v.get("id") == Some(&serde_json::json!(7)) {
                    return v;
                }
            }
        }
    })
}

fn ws_unauthorized(port: u16) -> bool {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut req = format!("ws://127.0.0.1:{port}").into_client_request().unwrap();
        req.headers_mut().insert("Authorization", "Bearer wrong".parse().unwrap());
        tokio_tungstenite::connect_async(req).await.is_err()
    })
}

fn has<F: Fn(&Cb) -> bool>(log: &SessionLog, f: F) -> bool {
    log.packets.iter().any(f)
}

#[test]
fn e2e_join_play_persist() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25611, 25711);
    let mut srv = Server::start(dir.path(), port, mgmt, &jar);
    // vanilla PlayerSpawnFinder spreads new players over `respawn_radius` (default 10) blocks;
    // the reach checks below need everyone on the spawn block
    srv.console("gamerule respawn_radius 0");
    srv.wait_for("is now set to", Duration::from_secs(10));

    // status + ping
    let (status, _rtt) = Client::status("127.0.0.1", port).expect("status");
    assert_eq!(status["version"]["protocol"], 777);
    assert_eq!(status["description"], "mcrs e2e");

    // legacy (1.6) server list ping
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(&[0xFE, 0x01]).unwrap();
    let mut buf = Vec::new();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = s.read_to_end(&mut buf);
    assert_eq!(buf[0], 0xFF);
    let utf16: Vec<u16> = buf[3..].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16_lossy(&utf16);
    assert!(text.starts_with("§1\x00127\x0026.3\x00mcrs e2e\x00"), "legacy ping: {text:?}");

    // two players
    let (mut alice, mut la) = join(port, "Alice");
    tick(&mut alice, &mut la, 1500);
    assert!(la.chunks.len() >= 50, "alice got {} chunks", la.chunks.len());
    assert!(la.teleports >= 1 && la.chunk_batches >= 1);
    let (mut bob, mut lb) = join(port, "Bob");
    tick(&mut bob, &mut lb, 1000);
    tick(&mut alice, &mut la, 500);
    let bob_id = lb.login.as_ref().unwrap().player_id;
    let alice_id = la.login.as_ref().unwrap().player_id;
    assert!(has(&la, |p| matches!(p, Cb::AddEntity(e) if e.id == bob_id)), "alice should see bob spawn");
    assert!(has(&lb, |p| matches!(p, Cb::AddEntity(e) if e.id == alice_id)), "bob should see alice");
    assert!(has(&la, |p| matches!(p, Cb::PlayerInfoUpdate(u) if u.entries.iter().any(|e| e.name == "Bob"))));
    assert!(has(&la, |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("Bob joined the game"))));

    // op from console, then creative
    srv.console("op Alice");
    tick(&mut alice, &mut la, 500);
    assert!(has(&la, |p| matches!(p, Cb::EntityEvent(e) if e.entity_id == alice_id && e.event == 28)));
    alice.command("gamemode creative").unwrap();
    tick(&mut alice, &mut la, 500);
    assert!(has(&la, |p| matches!(p, Cb::GameEvent(g) if g.event == 3 && g.param == 1.0)));
    assert!(has(&la, |p| matches!(p, Cb::PlayerAbilities(a) if a.instabuild)));

    // place a stone block (creative inventory) and see it from Bob's side
    let stone_item = mc_data::registries::ITEM.id_of("minecraft:stone").unwrap() as i32;
    let stone_state = mc_data::BlockState::parse("minecraft:stone").unwrap().0 as i32;
    alice.send(&play::SetCreativeModeSlot { slot: 36, item: ItemStack::new(stone_item, 1) }).unwrap();
    alice.send(&play::SetCarriedItem { slot: 0 }).unwrap();
    let place = |c: &mut Client, x: i32, z: i32, seq: i32| {
        c.send(&play::UseItemOn {
            hand: Hand::Main,
            hit: play::BlockHit {
                pos: BlockPos::new(x, -61, z),
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: false,
                world_border: false,
            },
            sequence: seq,
        })
        .unwrap();
    };
    place(&mut alice, 2, 2, 1);
    tick(&mut alice, &mut la, 400);
    tick(&mut bob, &mut lb, 400);
    let at = |p: &Cb, x: i32, y: i32, z: i32, s: i32| matches!(p, Cb::BlockUpdate(b) if b.pos == BlockPos::new(x, y, z) && b.state == s);
    assert!(has(&lb, |p| at(p, 2, -60, 2, stone_state)), "bob should see the placed stone");
    assert!(has(&la, |p| matches!(p, Cb::BlockChangedAck(a) if a.sequence >= 1)));

    // break it (creative = instant)
    alice
        .send(&play::PlayerAction {
            action: play::player_action::START_DESTROY_BLOCK,
            pos: BlockPos::new(2, -60, 2),
            direction: 1,
            sequence: 2,
        })
        .unwrap();
    tick(&mut alice, &mut la, 400);
    tick(&mut bob, &mut lb, 400);
    assert!(has(&lb, |p| at(p, 2, -60, 2, 0)), "bob should see the block removed");
    assert!(has(&lb, |p| matches!(p, Cb::LevelEvent(e) if e.kind == 2001)));

    // chat + /list
    alice.chat("hello world").unwrap();
    tick(&mut bob, &mut lb, 500);
    assert!(has(&lb, |p| matches!(p, Cb::DisguisedChat(c) if c.message.to_plain() == "hello world")), "bob should get chat");
    alice.command("list").unwrap();
    tick(&mut alice, &mut la, 400);
    assert!(has(
        &la,
        |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("Alice, Bob") || s.content.to_plain().contains("Bob, Alice"))
    ));
    // non-op cannot stop the server
    bob.command("stop").unwrap();
    tick(&mut bob, &mut lb, 300);
    assert!(has(&lb, |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("command.unknown.command"))));

    // survival digging (Bob, bare hand): dirt hardness 0.5 → 1/0.5/30 per tick → needs ≥ 10 ticks
    let dirt = mc_data::BlockState::parse("minecraft:dirt").unwrap().0 as i32;
    let grass = mc_data::BlockState::parse("minecraft:grass_block").unwrap().0 as i32;
    let dig = |c: &mut Client, action: i32, x: i32, z: i32, seq: i32| {
        c.send(&play::PlayerAction { action, pos: BlockPos::new(x, -61, z), direction: 1, sequence: seq }).unwrap();
    };
    // too fast: vanilla acks the sequence (the client rolls back its prediction) and keeps mining
    // in the background (ServerPlayerGameMode delayed destroy). 26.3 evaluates that delayed
    // destroy as speed × (start tick + 1) (vanilla quirk, docs/qa-findings.md QA-4): for a
    // freshly joined player the early STOP never applies, for one online for seconds (Bob) it
    // applies on the next tick — both verified against server.jar
    // (qa_regressions::vanilla_probe_delayed_destroy). So the check uses a fresh player.
    let (mut carol, mut lc) = join(port, "Carol");
    tick(&mut carol, &mut lc, 300);
    dig(&mut carol, play::player_action::START_DESTROY_BLOCK, 1, -1, 10);
    dig(&mut carol, play::player_action::STOP_DESTROY_BLOCK, 1, -1, 11);
    tick(&mut carol, &mut lc, 400);
    assert!(!has(&lc, |p| at(p, 1, -61, -1, 0)), "a too-fast survival break must not apply immediately");
    assert!(has(&lc, |p| matches!(p, Cb::BlockChangedAck(a) if a.sequence >= 11)));
    drop(carol);
    tick(&mut bob, &mut lb, 300);
    let _ = grass;
    // grass (hardness 0.6): hold for ~1 s then stop → broken, Alice sees air
    let _ = dirt;
    dig(&mut bob, play::player_action::START_DESTROY_BLOCK, 1, -1, 12);
    tick(&mut bob, &mut lb, 1100);
    dig(&mut bob, play::player_action::STOP_DESTROY_BLOCK, 1, -1, 13);
    tick(&mut bob, &mut lb, 300);
    tick(&mut alice, &mut la, 300);
    assert!(has(&la, |p| at(p, 1, -61, -1, 0)), "timed survival break should succeed");

    // movement: Bob walks, Alice sees relative moves (or a position sync) for Bob
    la.packets.clear();
    for step in 1..=10 {
        bob.send(&play::MovePlayerPos { x: 0.5 + step as f64 * 0.2, y: -60.0, z: 0.5, flags: 1 }).unwrap();
        // like a real client: one position per client tick
        bob.send(&play::ClientTickEnd {}).unwrap();
        tick(&mut bob, &mut lb, 60);
    }
    tick(&mut alice, &mut la, 400);
    assert!(
        has(&la, |p| matches!(p, Cb::MoveEntityPos(m) if m.id == bob_id)
            || matches!(p, Cb::MoveEntityPosRot(m) if m.id == bob_id)
            || matches!(p, Cb::EntityPositionSync(m) if m.id == bob_id)),
        "alice should see bob move"
    );

    // management protocol
    assert!(ws_unauthorized(mgmt), "wrong secret must be rejected");
    let players = ws_call(mgmt, "minecraft:players", serde_json::json!([]));
    let names: Vec<String> = players["result"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_owned()).collect();
    assert!(names.contains(&"Alice".into()) && names.contains(&"Bob".into()), "{players}");
    let metrics = ws_call(mgmt, "mcrs:metrics", serde_json::json!([]));
    assert!(metrics["result"]["tps"].as_f64().unwrap() > 15.0, "{metrics}");
    assert!(metrics["result"]["mspt"]["p99"].is_number());
    let status = ws_call(mgmt, "minecraft:server/status", serde_json::json!([]));
    assert_eq!(status["result"]["version"]["protocol"], 777);
    let bad = ws_call(mgmt, "minecraft:nope", serde_json::json!([]));
    assert_eq!(bad["error"]["code"], -32601);
    let started = ws_call(
        mgmt,
        "mcrs:pregen/start",
        serde_json::json!({ "dimension": "minecraft:overworld", "center_x": 40, "center_z": 40, "radius_chunks": 3 }),
    );
    let pid = started["result"]["id"].as_u64().expect("pregen id");
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let st = ws_call(mgmt, "mcrs:pregen/status", serde_json::json!({ "id": pid }));
        if st["result"]["state"] == "done" {
            assert_eq!(st["result"]["done"], 49);
            assert_eq!(st["result"]["total"], 49);
            break;
        }
        assert!(Instant::now() < end, "pregen did not finish: {st}");
        tick(&mut alice, &mut la, 200);
        tick(&mut bob, &mut lb, 100);
    }

    // a block that must survive a restart (within vanilla reach: creative 5 + 1 buffer)
    place(&mut alice, 3, 3, 3);
    tick(&mut alice, &mut la, 300);
    tick(&mut bob, &mut lb, 300);
    assert!(has(&lb, |p| at(p, 3, -60, 3, stone_state)));
    // out of reach: rejected like vanilla (eye→block distance 6.5 > 6)
    place(&mut alice, 5, 5, 4);
    tick(&mut alice, &mut la, 300);
    tick(&mut bob, &mut lb, 300);
    assert!(!has(&lb, |p| at(p, 5, -60, 5, stone_state)), "out-of-reach placement must be refused");

    // keep-alive (15 s interval)
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(17) {
        tick(&mut alice, &mut la, 500);
        tick(&mut bob, &mut lb, 500);
    }
    assert!(la.keep_alives >= 1 && lb.keep_alives >= 1, "keepalives {} {}", la.keep_alives, lb.keep_alives);

    // duplicate login kicks the old connection
    let (mut alice2, mut la2) = join(port, "Alice");
    tick(&mut alice2, &mut la2, 500);
    let _ = alice.play_for(Duration::from_millis(500), &mut la);
    assert!(la.disconnect.as_deref().is_some_and(|d| d.contains("logged in from another location")), "{:?}", la.disconnect);
    drop(alice);
    drop(alice2);
    drop(bob);
    std::thread::sleep(Duration::from_millis(500));
    srv.stop();

    // persisted files in the vanilla 26.3 layout
    let world = dir.path().join("world");
    assert!(world.join("level.dat").is_file());
    assert!(world.join("data/minecraft/world_clocks.dat").is_file());
    assert!(world.join("dimensions/minecraft/overworld/region/r.0.0.mca").is_file());
    let alice_uuid = mc_protocol::profile::offline_uuid("Alice");
    assert!(world.join(format!("players/data/{alice_uuid}.dat")).is_file());
    let ops = std::fs::read_to_string(dir.path().join("ops.json")).unwrap();
    assert!(ops.contains("Alice"));

    // restart: Alice keeps creative mode, the placed block is still there
    let srv = Server::start(dir.path(), port, mgmt, &jar);
    let (mut alice, mut la) = join(port, "Alice");
    let (mut bob, mut lb) = join(port, "Bob");
    tick(&mut alice, &mut la, 1500);
    tick(&mut bob, &mut lb, 500);
    assert_eq!(la.login.as_ref().unwrap().spawn.game_mode, 1, "creative mode should persist");
    alice
        .send(&play::PlayerAction {
            action: play::player_action::START_DESTROY_BLOCK,
            pos: BlockPos::new(3, -60, 3),
            direction: 1,
            sequence: 1,
        })
        .unwrap();
    tick(&mut alice, &mut la, 400);
    tick(&mut bob, &mut lb, 400);
    assert!(has(&lb, |p| at(p, 3, -60, 3, 0)), "the stone placed before the restart should have been there");
    drop(alice);
    drop(bob);
    let _ = srv.port;
    srv.stop();
}

/// Tiny HTTP server standing in for sessionserver.mojang.com: answers `hasJoined` only for the
/// server-id hash the client registered (so the server's hash computation is checked too).
fn mock_session(port: u16, expected: std::sync::Arc<std::sync::Mutex<Option<String>>>) {
    let l = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut s = s;
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let line = req.lines().next().unwrap_or("").to_owned();
            let want = expected.lock().unwrap().clone().unwrap_or_default();
            let ok = line.contains("/session/minecraft/hasJoined")
                && line.contains("username=Online")
                && line.contains(&format!("serverId={want}"));
            let resp = if ok {
                let body = r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Online","properties":[{"name":"textures","value":"dGV4dHVyZXM=","signature":"c2lnbmF0dXJl"}]}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_owned()
            };
            let _ = s.write_all(resp.as_bytes());
        }
    });
}

#[test]
fn e2e_online_mode_encryption() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt, sess) = (25612, 25712, 25715);
    let expected = std::sync::Arc::new(std::sync::Mutex::new(None));
    mock_session(sess, expected.clone());
    let srv = Server::start_with(
        dir.path(),
        port,
        mgmt,
        &jar,
        "online-mode=true\nnetwork-compression-threshold=64\n",
        &[("MCRS_SESSION_HOST", format!("http://127.0.0.1:{sess}"))],
    );
    // valid session: encrypted + compressed join all the way into play
    let mut log = SessionLog::default();
    let e2 = expected.clone();
    let mut c = Client::join_online("127.0.0.1", port, "Online", &mut log, &mut |h| {
        *e2.lock().unwrap() = Some(h.to_owned());
    })
    .expect("online join");
    let p = log.profile.clone().expect("login_finished");
    assert_eq!(p.id.to_string(), "069a79f4-44e9-4726-a5be-fca90e38aaf5");
    assert_eq!(p.properties.len(), 1, "textures property from the session server");
    c.play_for(Duration::from_millis(1500), &mut log).unwrap();
    assert!(log.chunks.len() >= 50, "encrypted chunks: {}", log.chunks.len());
    assert!(log.decode_errors.is_empty(), "{:?}", log.decode_errors);
    drop(c);
    // invalid session (the mock expects a different hash) → unverified_username
    let mut log = SessionLog::default();
    let e3 = expected.clone();
    let r = Client::join_online("127.0.0.1", port, "Online", &mut log, &mut |_h| {
        *e3.lock().unwrap() = Some("not-the-hash".into());
    });
    assert!(r.is_err());
    assert!(log.disconnect.as_deref().is_some_and(|d| d.contains("Failed to verify username")), "{:?}", log.disconnect);
    srv.stop();
}

#[test]
fn e2e_noise_world() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25613, 25713);
    // default level-type (minecraft:normal) → vanilla noise generator
    std::fs::write(
        dir.path().join("server.properties"),
        format!(
            "online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=3\nlevel-seed=12345\n\
             management-server-enabled=true\nmanagement-server-host=127.0.0.1\nmanagement-server-port={mgmt}\n\
             management-server-tls-enabled=false\nmanagement-server-secret={SECRET}\n"
        ),
    )
    .unwrap();
    let srv = Server::start(dir.path(), port, mgmt, &jar);
    let (mut c, mut log) = join(port, "Noise");
    tick(&mut c, &mut log, 4000);
    let login = log.login.clone().unwrap();
    assert!(!login.spawn.is_flat);
    assert_eq!(login.spawn.sea_level, 63);
    let tp = log.packets.iter().find_map(|p| match p {
        Cb::PlayerPosition(t) => Some(t.change.pos),
        _ => None,
    });
    let y = tp.expect("teleport").y;
    assert!(y > 63.0, "spawn should be on dry land above sea level, got y={y}");
    assert!(log.chunks.len() >= 40, "chunks {}", log.chunks.len());
    let m = ws_call(mgmt, "mcrs:metrics", serde_json::json!([]));
    assert!(m["result"]["chunk_gen"]["completed_total"].as_u64().unwrap() >= 40, "{m}");
    drop(c);
    srv.stop();
    // the complete pipeline: chunks around the player are saved full and lit; the rings around
    // them at their intermediate status (vanilla can resume them)
    let level_dat = mc_anvil::read_gzip_nbt(dir.path().join("world/level.dat")).unwrap();
    let spawn = level_dat
        .get("Data")
        .and_then(|d| d.as_compound())
        .and_then(|d| d.get("spawn"))
        .and_then(|s| s.as_compound())
        .and_then(|s| s.get("pos"))
        .and_then(|p| p.as_int_array())
        .unwrap()
        .to_vec();
    let (cx, cz) = (spawn[0] >> 4, spawn[2] >> 4);
    let region = dir.path().join(format!("world/dimensions/minecraft/overworld/region/r.{}.{}.mca", cx >> 5, cz >> 5));
    let mut rf = mc_anvil::RegionFile::open_read_only(&region).expect("region file");
    let nbt = rf.read_nbt(cx, cz).unwrap().expect("spawn chunk saved");
    assert_eq!(nbt.get("Status").and_then(|s| s.as_str()), Some("minecraft:full"));
    assert_eq!(nbt.get("isLightOn"), Some(&mc_nbt::Tag::Byte(1)));
    let gen_settings = std::fs::read(dir.path().join("world/data/minecraft/world_gen_settings.dat")).unwrap();
    assert!(!gen_settings.is_empty());
}
