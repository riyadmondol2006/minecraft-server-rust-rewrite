//! End-to-end tests of the skins integration (`/skin`, refresh sequence, `mcrs:skins/*`) and the
//! player-management RPC (`mcrs:players/*`) against the real `mcrs` binary.
//! Needs the official `server.jar` at the repository root (skipped otherwise).
//! Ports 25780-25789 (skins/admin integration range).
//!
//! The offline tests use the `collection` provider with pre-signed property files, so no network
//! is needed. `skins_login_fetches_real_mojang_skin` talks to Mojang and is `#[ignore]`d.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine;
use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::{self, Clientbound as Cb};
use serde_json::{Value, json};

const SECRET: &str = "skinsAdminSecretSkinsAdminSecret12345678";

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
    fn start(dir: &Path, port: u16, mgmt: u16, jar: &Path, mcrs_toml: &str) -> Server {
        Self::start_with(dir, port, mgmt, jar, mcrs_toml, false)
    }
    fn start_with(dir: &Path, port: u16, mgmt: u16, jar: &Path, mcrs_toml: &str, online_mode: bool) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(dir.join("mcrs.toml"), mcrs_toml).unwrap();
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "online-mode={online_mode}\nserver-port={port}\nwhite-list=false\nview-distance=4\nsimulation-distance=4\n\
                 level-seed=42\nlevel-type=minecraft\\:flat\nspawn-protection=0\nmanagement-server-enabled=true\n\
                 management-server-host=127.0.0.1\nmanagement-server-port={mgmt}\nmanagement-server-tls-enabled=false\n\
                 management-server-secret={SECRET}\nenforce-secure-profile=false\n"
            ),
        )
        .unwrap();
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

/// Play both clients until `cond` holds on `log_of_interest` (or panic after `secs`).
fn until(clients: &mut [(&mut Client, &mut SessionLog)], secs: u64, what: &str, cond: impl Fn(&[&SessionLog]) -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        for (c, l) in clients.iter_mut() {
            tick(c, l, 150);
        }
        let logs: Vec<&SessionLog> = clients.iter().map(|(_, l)| &**l).collect();
        if cond(&logs) {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for: {what}");
    }
}

fn ws_call(port: u16, method: &str, params: Value) -> Value {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut req = format!("ws://127.0.0.1:{port}").into_client_request().unwrap();
        req.headers_mut().insert("Authorization", format!("Bearer {SECRET}").parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let msg = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        ws.send(Message::Text(msg.to_string().into())).await.unwrap();
        loop {
            let m = tokio::time::timeout(Duration::from_secs(20), ws.next()).await.expect("ws timeout").unwrap().unwrap();
            if let Message::Text(t) = m {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v.get("id") == Some(&json!(7)) {
                    return v;
                }
            }
        }
    })
}

fn ok(v: &Value) -> &Value {
    assert!(v.get("error").is_none(), "unexpected error: {v}");
    &v["result"]
}

fn err(v: &Value) -> (i64, String) {
    let e = v.get("error").unwrap_or_else(|| panic!("expected an error: {v}"));
    (e["code"].as_i64().unwrap(), e["data"].to_string())
}

fn has<F: Fn(&Cb) -> bool>(log: &SessionLog, f: F) -> bool {
    log.packets.iter().any(f)
}

/// `textures` property value of `name` in the last ADD_PLAYER entry `log` received.
fn textures_seen(log: &SessionLog, name: &str) -> Option<Option<(String, Option<String>)>> {
    log.packets.iter().rev().find_map(|p| match p {
        Cb::PlayerInfoUpdate(u) if u.actions & play::info_action::ADD_PLAYER != 0 => u
            .entries
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.properties.iter().find(|p| p.name == "textures").map(|p| (p.value.clone(), p.signature.clone()))),
        _ => None,
    })
}

/// A fake (but well-formed) textures value; the test client does not verify signatures.
fn textures_value(tag: &str) -> String {
    let j = json!({
        "timestamp": 1_700_000_000_000i64, "profileId": "00000000000000000000000000000000", "profileName": tag,
        "textures": { "SKIN": { "url": format!("https://textures.minecraft.net/texture/{tag}") } }
    });
    base64::engine::general_purpose::STANDARD.encode(j.to_string())
}

fn write_presigned(dir: &Path, id: &str) -> String {
    let d = dir.join("skinrestorer/signed");
    std::fs::create_dir_all(&d).unwrap();
    let v = textures_value(id);
    std::fs::write(d.join(format!("{id}.json")), json!({ "value": v, "signature": format!("sig-{id}") }).to_string()).unwrap();
    v
}

fn collection_toml(enabled: bool) -> String {
    format!(
        "[skins]\nenabled = {enabled}\n[skins.join.auto_fetch]\nproviders = [\"collection\"]\n\
         [skins.providers.mojang]\nenabled = false\n[skins.providers.collection]\nenabled = true\ndirectory = \"signed\"\n"
    )
}

#[test]
fn skins_join_set_refresh_and_master_switch() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25780, 25781);
    let alice_v = write_presigned(dir.path(), "Alice");
    let bob_v = write_presigned(dir.path(), "Bob");
    let knight_v = write_presigned(dir.path(), "knight");
    let srv =
        Server::start(dir.path(), port, mgmt, &jar, &format!("# engine\n[limits]\nview-distance-cap = 16\n\n{}", collection_toml(true)));

    // (a) login auto-fetch (collection provider, by player name) → ADD_PLAYER carries the signed textures
    let (mut alice, mut la) = join(port, "Alice");
    tick(&mut alice, &mut la, 800);
    assert_eq!(textures_seen(&la, "Alice"), Some(Some((alice_v.clone(), Some("sig-Alice".into())))));
    let alice_uuid = mc_protocol::profile::offline_uuid("Alice");
    let file = dir.path().join(format!("world/skinrestorer/{alice_uuid}.json"));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("skin file saved")).unwrap();
    assert_eq!(saved["provider"], "collection");
    assert_eq!(saved["argument"], "Alice");
    assert!(saved.get("originalValue").is_none(), "offline profile had no textures: {saved}");

    let (mut bob, mut lb) = join(port, "Bob");
    let alice_eid = la.login.as_ref().unwrap().player_id;
    until(&mut [(&mut alice, &mut la), (&mut bob, &mut lb)], 15, "bob tracks alice", |l| {
        has(l[1], |p| matches!(p, Cb::AddEntity(e) if e.id == alice_eid))
    });
    assert_eq!(textures_seen(&lb, "Alice"), Some(Some((alice_v.clone(), Some("sig-Alice".into())))));
    assert_eq!(textures_seen(&lb, "Bob"), Some(Some((bob_v.clone(), Some("sig-Bob".into())))));

    // (the /skin command tree itself is checked by unit tests: the test client does not decode
    //  ClientboundCommandsPacket nodes)

    // (b) /skin set collection knight → loading, ok, live refresh for the observer and for Alice
    let (la0, lb0) = (la.packets.len(), lb.packets.len());
    alice.command("skin set collection knight").unwrap();
    until(&mut [(&mut alice, &mut la), (&mut bob, &mut lb)], 15, "skin change", |l| {
        has(l[0], |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain() == "Skin changed"))
            && l[1].packets[lb0..].iter().any(|p| matches!(p, Cb::AddEntity(e) if e.id == alice_eid))
    });
    let new_a = &la.packets[la0..];
    let new_b = &lb.packets[lb0..];
    assert!(new_a.iter().any(|p| matches!(p, Cb::SystemChat(s) if s.content.to_plain() == "Loading skin...")));
    // observer: remove + add tab entry with the new skin, then entity removed and re-spawned
    let rm = new_b.iter().position(|p| matches!(p, Cb::PlayerInfoRemove(r) if r.ids == vec![alice_uuid])).expect("info remove");
    let add = new_b
        .iter()
        .position(|p| matches!(p, Cb::PlayerInfoUpdate(u) if u.entries.iter().any(|e| e.name == "Alice" && e.properties.iter().any(|p| p.value == knight_v))))
        .expect("info add with knight skin");
    let gone = new_b.iter().position(|p| matches!(p, Cb::RemoveEntities(r) if r.ids.contains(&alice_eid))).expect("entity removed");
    let back = new_b.iter().rposition(|p| matches!(p, Cb::AddEntity(e) if e.id == alice_eid)).expect("entity re-added");
    assert!(rm < add && add < gone && gone < back, "order rm={rm} add={add} gone={gone} back={back}");
    // the player itself: respawn (keep data 3) into the same dimension, then a position resync
    let resp = new_a
        .iter()
        .position(|p| matches!(p, Cb::Respawn(r) if r.data_to_keep == 3 && r.spawn.dimension == "minecraft:overworld"))
        .expect("respawn");
    assert!(new_a[resp..].iter().any(|p| matches!(p, Cb::PlayerPosition(_))));
    assert!(new_a[resp..].iter().any(|p| matches!(p, Cb::ContainerSetContent(_))));
    assert_eq!(textures_seen(&la, "Alice").unwrap().unwrap().0, knight_v);

    // RPC view of the saved skin
    let got = ws_call(mgmt, "mcrs:skins/get", json!({ "player": "Alice" }));
    let got = ok(&got);
    assert_eq!(got["provider"], "collection");
    assert_eq!(got["argument"], "knight");
    assert_eq!(got["textures"]["skin_url"], "https://textures.minecraft.net/texture/knight");
    let list = ws_call(mgmt, "mcrs:skins/list", json!({}));
    assert_eq!(ok(&list)["skins"].as_array().unwrap().len(), 2);

    // non-op cannot target others; unknown provider is a usage error
    bob.command("skin set collection knight Alice").unwrap();
    alice.command("skin set nosuch x").unwrap();
    until(&mut [(&mut alice, &mut la), (&mut bob, &mut lb)], 10, "errors", |l| {
        has(l[1], |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("command.unknown.argument")))
            && has(l[0], |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("unknown skin provider 'nosuch'")))
    });

    // RPC set (offline target saved) and reset
    let r = ws_call(mgmt, "mcrs:skins/set", json!({ "player": "Carol", "provider": "collection", "argument": "knight" }));
    assert_eq!(ok(&r)["changed"], true);
    assert_eq!(ok(&r)["skin"]["argument"], "knight");
    let r = ws_call(mgmt, "mcrs:skins/set", json!({ "player": "Alice", "provider": "collection" }));
    assert_eq!(err(&r).0, -32602, "missing argument");
    let r = ws_call(mgmt, "mcrs:skins/set", json!({ "player": "Alice", "provider": "collection", "argument": "x", "variant": "fat" }));
    assert_eq!(err(&r).0, -32602, "bad variant");
    let r = ws_call(mgmt, "mcrs:skins/reset", json!({ "player": "Carol" }));
    assert_eq!(ok(&r)["changed"], true);
    let r = ws_call(mgmt, "mcrs:skins/reset", json!({ "player": "Carol" }));
    assert_eq!(ok(&r)["changed"], false);

    // config: invalid values are rejected with field errors and nothing changes
    let cfg = ws_call(mgmt, "mcrs:skins/config", json!({}));
    let mut c = ok(&cfg)["config"].clone();
    assert_eq!(c["enabled"], true);
    c["command"]["permission_level"] = json!(99);
    let r = ws_call(mgmt, "mcrs:skins/config/set", json!({ "config": c }));
    let (code, data) = err(&r);
    assert_eq!(code, -32602);
    assert!(data.contains("command.permission_level"), "{data}");

    // (d) enabled=false restores the original textures of online players (none: offline mode)
    let (la0, lb0) = (la.packets.len(), lb.packets.len());
    c["command"]["permission_level"] = json!(0);
    c["enabled"] = json!(false);
    let r = ws_call(mgmt, "mcrs:skins/config/set", json!({ "config": c }));
    assert_eq!(ok(&r)["config"]["enabled"], false);
    until(&mut [(&mut alice, &mut la), (&mut bob, &mut lb)], 10, "textures restored", |l| {
        l[1].packets[lb0..]
            .iter()
            .any(|p| matches!(p, Cb::PlayerInfoUpdate(u) if u.entries.iter().any(|e| e.name == "Alice" && e.properties.is_empty())))
            && l[0].packets[la0..].iter().any(|p| matches!(p, Cb::Respawn(_)))
    });
    assert_eq!(textures_seen(&lb, "Bob"), Some(None), "bob's own skin was removed as well");
    // persisted, engine settings kept, skin files kept
    let toml = std::fs::read_to_string(dir.path().join("mcrs.toml")).unwrap();
    assert!(toml.starts_with("# engine\n[limits]\nview-distance-cap = 16\n"), "{toml}");
    let back: toml::Table = toml::from_str(&toml).unwrap();
    assert_eq!(back["skins"]["enabled"].as_bool(), Some(false));
    assert!(file.is_file());
    // disabled: /skin set refuses, re-enabling via console reload re-applies the saved skin
    alice.command("skin set collection knight").unwrap();
    until(&mut [(&mut alice, &mut la)], 10, "disabled message", |l| {
        has(l[0], |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("skin restoring is inactive")))
    });
    std::fs::write(dir.path().join("mcrs.toml"), collection_toml(true)).unwrap();
    let mut srv = srv;
    let lb0 = lb.packets.len();
    srv.console("skin config reload");
    srv.wait_for("Config has been reloaded", Duration::from_secs(10));
    until(&mut [(&mut alice, &mut la), (&mut bob, &mut lb)], 10, "skin re-applied", |l| {
        l[1].packets[lb0..].iter().any(|p| {
            matches!(p, Cb::PlayerInfoUpdate(u) if u.entries.iter().any(|e| e.name == "Alice" && e.properties.iter().any(|p| p.value == knight_v)))
        })
    });

    // disconnect evicts; the file stays and is applied again on the next join
    drop(alice);
    std::thread::sleep(Duration::from_millis(500));
    let (mut alice2, mut la2) = join(port, "Alice");
    tick(&mut alice2, &mut la2, 600);
    assert_eq!(textures_seen(&la2, "Alice").unwrap().unwrap().0, knight_v);
    drop(bob);
    drop(alice2);
    srv.stop();
}

#[test]
fn skins_disabled_join_has_no_textures() {
    let Some(jar) = vanilla_jar() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25782, 25783);
    write_presigned(dir.path(), "Dave");
    let srv = Server::start(dir.path(), port, mgmt, &jar, &collection_toml(false));
    let (mut dave, mut ld) = join(port, "Dave");
    tick(&mut dave, &mut ld, 800);
    assert_eq!(textures_seen(&ld, "Dave"), Some(None), "no skin fetched while disabled");
    assert!(!dir.path().join("world/skinrestorer").exists(), "nothing saved while disabled");
    // /skin is hidden from a level-0 player while... still listed (command config enabled) but refuses
    dave.command("skin set collection Dave").unwrap();
    tick(&mut dave, &mut ld, 500);
    assert!(has(&ld, |p| matches!(p, Cb::SystemChat(s) if s.content.to_plain().contains("skin restoring is inactive"))));
    drop(dave);
    srv.stop();
}

/// One open management connection collecting notifications.
fn ws_listen(port: u16, method: &'static str, secs: u64) -> std::thread::JoinHandle<Vec<Value>> {
    std::thread::spawn(move || {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut req = format!("ws://127.0.0.1:{port}").into_client_request().unwrap();
            req.headers_mut().insert("Authorization", format!("Bearer {SECRET}").parse().unwrap());
            let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
            let mut got = Vec::new();
            let end = tokio::time::Instant::now() + Duration::from_secs(secs);
            while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, ws.next()).await {
                if let Message::Text(t) = m {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["method"] == method {
                        got.push(v);
                    }
                }
            }
            got
        })
    })
}

#[test]
fn players_rpc_methods() {
    let Some(jar) = vanilla_jar() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25784, 25785);
    let mut srv = Server::start(dir.path(), port, mgmt, &jar, "[skins]\nenabled = false\n");
    let listener = ws_listen(mgmt, "mcrs:notification/players/updated", 6);
    let (mut carol, mut lc) = join(port, "Carol");
    let (mut erin, mut le) = join(port, "Erin");
    tick(&mut carol, &mut lc, 600);
    tick(&mut erin, &mut le, 300);
    let call = |m: &str, p: Value| ws_call(mgmt, m, p);

    // details
    let all = call("mcrs:players/details", json!({}));
    let all = ok(&all).as_array().unwrap().clone();
    assert_eq!(all.len(), 2);
    let d = call("mcrs:players/details", json!({ "player": "carol" }));
    let d = &ok(&d)[0];
    assert_eq!(d["name"], "Carol");
    assert_eq!(d["uuid"], mc_protocol::profile::offline_uuid("Carol").to_string());
    assert_eq!(d["game_mode"], "survival");
    assert_eq!(d["dimension"], "minecraft:overworld");
    assert_eq!(d["health"], 20.0);
    assert_eq!(d["max_health"], 20.0);
    assert_eq!(d["food"], 20);
    // gameplay-A: xp / effects / spawn / last death are modelled now; ender chests are not
    assert_eq!(d["xp_level"], 0, "{d}");
    assert_eq!(d["effects"], json!([]), "{d}");
    assert!(d["ender_chest"].is_null() && d["unsupported"].as_array().unwrap().contains(&json!("ender_chest")), "{d}");
    assert_eq!(err(&call("mcrs:players/details", json!({ "player": "Nobody" }))).0, -32602);

    // teleport: coordinates + rotation, to a player, to spawn; validation
    let r = call("mcrs:players/teleport", json!({ "player": "Carol", "x": 10.5, "y": -50, "z": -3.25, "yaw": 90, "pitch": 100 }));
    ok(&r);
    tick(&mut carol, &mut lc, 300);
    assert!(has(
        &lc,
        |p| matches!(p, Cb::PlayerPosition(t) if t.change.pos.x == 10.5 && t.change.pos.z == -3.25 && t.change.y_rot == 90.0 && t.change.x_rot == 90.0)
    ));
    let d = call("mcrs:players/details", json!({ "player": "Carol" }));
    assert_eq!(ok(&d)[0]["pos"]["x"], 10.5);
    ok(&call("mcrs:players/teleport", json!({ "player": "Erin", "to_player": "Carol" })));
    tick(&mut erin, &mut le, 300);
    assert!(has(&le, |p| matches!(p, Cb::PlayerPosition(t) if t.change.pos.x == 10.5)));
    ok(&call("mcrs:players/teleport", json!({ "player": "Erin", "spawn": true })));
    for bad in [
        json!({ "x": 1, "y": 2, "z": 3 }),
        json!({ "player": "Carol", "x": 1, "y": 2 }),
        json!({ "player": "Carol", "x": 1, "y": 2, "z": 4.0E7 }),
        json!({ "player": "Carol", "x": "a", "y": 2, "z": 3 }),
        json!({ "player": "Carol", "x": 1, "y": 2, "z": 3, "dimension": "minecraft:nowhere" }),
        json!({ "player": "Carol", "to_player": "Nobody" }),
    ] {
        assert_eq!(err(&call("mcrs:players/teleport", bad.clone())).0, -32602, "{bad}");
    }
    // across dimensions: overworld -> nether -> overworld (same path as `/execute in .. run tp`)
    let dim_of = |name: &str| ok(&call("mcrs:players/details", json!({ "player": name })))[0]["dimension"].clone();
    ok(&call("mcrs:players/teleport", json!({ "player": "Carol", "x": 8.5, "y": 70, "z": 8.5, "dimension": "the_nether" })));
    tick(&mut carol, &mut lc, 500);
    assert!(has(&lc, |p| matches!(p, Cb::Respawn(r) if r.spawn.dimension == "minecraft:the_nether")));
    assert_eq!(dim_of("Carol"), "minecraft:the_nether");
    assert_eq!(ok(&call("mcrs:players/details", json!({ "player": "Carol" })))[0]["pos"]["x"], 8.5);
    let n = lc.packets.len();
    ok(&call("mcrs:players/teleport", json!({ "player": "Carol", "x": 10.5, "y": -50, "z": -3.25, "dimension": "minecraft:overworld" })));
    tick(&mut carol, &mut lc, 500);
    assert!(lc.packets[n..].iter().any(|p| matches!(p, Cb::Respawn(r) if r.spawn.dimension == "minecraft:overworld")));
    assert_eq!(dim_of("Carol"), "minecraft:overworld");

    // heal / feed send health updates
    let n = lc.packets.len();
    ok(&call("mcrs:players/heal", json!({ "player": "Carol" })));
    ok(&call("mcrs:players/feed", json!({ "player": "Carol" })));
    tick(&mut carol, &mut lc, 300);
    assert!(lc.packets[n..].iter().any(|p| matches!(p, Cb::SetHealth(h) if h.health == 20.0 && h.food == 20 && h.saturation == 20.0)));

    // game mode
    let r = call("mcrs:players/gamemode", json!({ "player": "Carol", "mode": "creative" }));
    assert_eq!(ok(&r)["changed"], true);
    assert_eq!(ok(&call("mcrs:players/gamemode", json!({ "player": "Carol", "mode": "creative" })))["changed"], false);
    assert_eq!(err(&call("mcrs:players/gamemode", json!({ "player": "Carol", "mode": "god" }))).0, -32602);
    tick(&mut carol, &mut lc, 300);
    assert!(has(&lc, |p| matches!(p, Cb::GameEvent(g) if g.event == 3 && g.param == 1.0)));

    // give / clear
    let diamond = mc_data::registries::ITEM.id_of("minecraft:diamond").unwrap() as i32;
    let r = call("mcrs:players/give", json!({ "player": "Carol", "item": "diamond", "count": 70 }));
    assert_eq!(ok(&r)["count"], 70);
    tick(&mut carol, &mut lc, 300);
    assert!(has(&lc, |p| matches!(p, Cb::ContainerSetSlot(s) if s.slot == 36 && s.item.item == diamond && s.item.count == 64)));
    assert!(has(&lc, |p| matches!(p, Cb::ContainerSetSlot(s) if s.slot == 37 && s.item.item == diamond && s.item.count == 6)));
    let d = call("mcrs:players/details", json!({ "player": "Carol" }));
    let inv = ok(&d)[0]["inventory"].as_array().unwrap().clone();
    assert!(inv.contains(&json!({ "slot": 0, "id": "minecraft:diamond", "count": 64, "components": [], "removed_components": [] })));
    assert_eq!(err(&call("mcrs:players/give", json!({ "player": "Carol", "item": "diamond", "count": 6401 }))).0, -32602);
    assert_eq!(err(&call("mcrs:players/give", json!({ "player": "Carol", "item": "nope" }))).0, -32602);
    assert_eq!(err(&call("mcrs:players/give", json!({ "player": "Carol", "item": "diamond", "count": 0 }))).0, -32602);
    let r = call("mcrs:players/clear", json!({ "player": "Carol", "item": "minecraft:diamond", "max_count": 10 }));
    assert_eq!(ok(&r)["count"], 10);
    let r = call("mcrs:players/clear", json!({ "player": "Carol", "item": "diamond", "max_count": 0 }));
    assert_eq!(ok(&r)["count"], 60, "max_count 0 only counts");
    assert_eq!(ok(&call("mcrs:players/clear", json!({ "player": "Carol" })))["count"], 60);
    assert_eq!(err(&call("mcrs:players/clear", json!({ "player": "Carol" }))).0, -32602, "nothing left");
    assert_eq!(err(&call("mcrs:players/clear", json!({ "player": "Carol", "max_count": -1 }))).0, -32602);

    // message
    ok(&call("mcrs:players/message", json!({ "player": "Carol", "text": "hello from the panel" })));
    assert_eq!(err(&call("mcrs:players/message", json!({ "player": "Carol", "text": "a\nb" }))).0, -32602);
    assert_eq!(err(&call("mcrs:players/message", json!({ "player": "Carol", "text": "  " }))).0, -32602);
    tick(&mut carol, &mut lc, 300);
    assert!(has(
        &lc,
        |p| matches!(p, Cb::DisguisedChat(c) if c.message.to_plain() == "hello from the panel" && c.chat_type.name.to_plain() == "Server")
    ));

    // effects / xp / spawn point / kill (gameplay-A: combat/admin.rs, vanilla command semantics)
    ok(&call(
        "mcrs:players/effects/give",
        json!({ "player": "Carol", "effect": "minecraft:speed", "seconds": 10, "amplifier": 1, "particles": false }),
    ));
    assert_eq!(err(&call("mcrs:players/effects/give", json!({ "player": "Carol", "effect": "minecraft:nope" }))).0, -32602);
    let d = call("mcrs:players/details", json!({ "player": "Carol" }));
    assert_eq!(ok(&d)[0]["effects"][0]["effect"], "minecraft:speed");
    ok(&call("mcrs:players/effects/clear", json!({ "player": "Carol" })));
    assert_eq!(err(&call("mcrs:players/effects/clear", json!({ "player": "Carol" }))).0, -32602, "nothing left to clear");
    ok(&call("mcrs:players/xp", json!({ "player": "Carol", "mode": "add", "amount": 5, "unit": "levels" })));
    assert_eq!(ok(&call("mcrs:players/details", json!({ "player": "Carol" })))[0]["xp_level"], 5);
    ok(&call("mcrs:players/spawnpoint", json!({ "player": "Carol", "dimension": "minecraft:overworld", "x": 0, "y": 0, "z": 0 })));
    assert_eq!(ok(&call("mcrs:players/details", json!({ "player": "Carol" })))[0]["spawn"]["y"], 0);
    tick(&mut carol, &mut lc, 300);
    assert!(has(&lc, |p| matches!(p, Cb::Unhandled(_))) || lc.count("play", "minecraft:update_mob_effect") > 0);
    ok(&call("mcrs:players/kill", json!({ "player": "Carol" })));
    tick(&mut carol, &mut lc, 300);
    assert!(has(&lc, |p| matches!(p, Cb::SetHealth(h) if h.health == 0.0)), "killed");
    assert_eq!(err(&call("mcrs:players/frobnicate", json!({}))).0, -32601);

    // console parity commands
    srv.console("give Carol minecraft:stone 3");
    srv.wait_for("Gave 3", Duration::from_secs(5));
    srv.console("clear Carol minecraft:stone");
    srv.wait_for("Removed 3 item(s) from player Carol", Duration::from_secs(5));
    srv.console("kill Carol");
    srv.wait_for("Killed Carol", Duration::from_secs(5));
    srv.console("tell Carol psst");
    tick(&mut carol, &mut lc, 300);
    assert!(has(&lc, |p| matches!(p, Cb::DisguisedChat(c) if c.message.to_plain() == "psst")));

    // throttled live-table notification arrived while the listener was connected
    let notes = listener.join().unwrap();
    assert!(!notes.is_empty(), "no players/updated notification");
    let last = notes.last().unwrap();
    let players = last["params"][0].as_array().unwrap();
    assert!(players.iter().any(|p| p["name"] == "Carol"), "{last}");
    drop(carol);
    drop(erin);
    srv.stop();
}

/// Needs network: with the default config (`enabled = "auto"`) an offline-mode login of a real
/// account name gets that player's original signed Mojang skin; switching the master control live
/// restores the own (no) textures and brings the skin back.
#[test]
#[ignore]
fn skins_login_fetches_real_mojang_skin() {
    let Some(jar) = vanilla_jar() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25786, 25787);
    let srv = Server::start(dir.path(), port, mgmt, &jar, "");
    let cfg = ok(&ws_call(mgmt, "mcrs:skins/config", json!({}))).clone();
    assert_eq!(cfg["config"]["enabled"], "auto", "{cfg}");
    assert_eq!(cfg["config"]["join"]["auto_fetch"]["providers"], json!(["mojang"]));
    assert_eq!(cfg["config"]["join"]["refresh_skin"], true);
    assert_eq!((cfg["effective"]["active"].clone(), cfg["effective"]["online_mode"].clone()), (json!(true), json!(false)), "{cfg}");
    assert!(cfg["effective"]["reason"].as_str().unwrap().contains("online-mode is off"), "{cfg}");
    let t = Instant::now();
    let (mut c, mut log) = join(port, "Notch");
    let login = t.elapsed();
    // The login waits only briefly for Mojang; a slower answer arrives as a live refresh
    // (PlayerInfoUpdate with ADD_PLAYER again).
    until(&mut [(&mut c, &mut log)], 25, "Notch's textures", |l| textures_seen(l[0], "Notch").is_some_and(|t| t.is_some()));
    let (value, sig) = textures_seen(&log, "Notch").expect("ADD_PLAYER for Notch").expect("textures property");
    let sig = sig.expect("signed");
    assert!(base64::engine::general_purpose::STANDARD.decode(&sig).unwrap().len() == 512, "Yggdrasil RSA-4096 signature");
    let decoded = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(&value).unwrap()).unwrap();
    assert!(decoded.contains("textures.minecraft.net"), "{decoded}");
    assert!(decoded.contains("\"profileName\" : \"Notch\"") || decoded.contains("\"profileName\":\"Notch\""), "{decoded}");
    let got = ws_call(mgmt, "mcrs:skins/get", json!({ "player": "Notch" }));
    assert_eq!(ok(&got)["provider"], "mojang");
    assert_eq!(ok(&got)["argument"], "Notch");
    eprintln!("login (connect -> play) took {login:?}");
    assert!(login < Duration::from_secs(3), "the login must not wait for Mojang: {login:?}");

    // live: Off -> own (offline: no) textures back at once, saved skin kept
    let mut c2 = cfg["config"].clone();
    c2["enabled"] = json!(false);
    let r = ok(&ws_call(mgmt, "mcrs:skins/config/set", json!({ "config": c2 }))).clone();
    assert_eq!(r["effective"]["active"], false, "{r}");
    until(&mut [(&mut c, &mut log)], 10, "textures removed", |l| textures_seen(l[0], "Notch") == Some(None));
    // live: back to Auto -> active again, the saved skin is re-applied
    c2["enabled"] = json!("auto");
    let r = ok(&ws_call(mgmt, "mcrs:skins/config/set", json!({ "config": c2 }))).clone();
    assert_eq!(r["effective"]["active"], true, "{r}");
    until(&mut [(&mut c, &mut log)], 10, "textures back", |l| {
        textures_seen(l[0], "Notch") == Some(Some((value.clone(), Some(sig.clone()))))
    });
    let toml = std::fs::read_to_string(dir.path().join("mcrs.toml")).unwrap();
    assert!(toml.contains("enabled = \"auto\""), "{toml}");
    drop(c);
    srv.stop();
}

/// `online-mode=true` + `enabled = "auto"`: skin restoring is inactive (Mojang provides the skins);
/// the effective state and its reason are reported, and forcing it on works live. (A login needs
/// Mojang authentication and cannot be tested here; the untouched-profile rule is covered by
/// mc-skins' `auto_follows_online_mode`.)
#[test]
fn skins_auto_inactive_in_online_mode() {
    let Some(jar) = vanilla_jar() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (port, mgmt) = (25788, 25789);
    let srv = Server::start_with(dir.path(), port, mgmt, &jar, "# engine\n", true);
    let cfg = ok(&ws_call(mgmt, "mcrs:skins/config", json!({}))).clone();
    assert_eq!(cfg["config"]["enabled"], "auto", "{cfg}");
    assert_eq!(
        cfg["effective"],
        json!({
            "active": false, "configured": "auto", "online_mode": true,
            "reason": "Inactive because online-mode is on (Mojang already provides the players' skins)"
        })
    );
    let mut c = cfg["config"].clone();
    c["enabled"] = json!(true);
    let r = ok(&ws_call(mgmt, "mcrs:skins/config/set", json!({ "config": c.clone() }))).clone();
    assert_eq!((r["config"]["enabled"].clone(), r["effective"]["active"].clone()), (json!(true), json!(true)), "{r}");
    c["enabled"] = json!("auto");
    let r = ok(&ws_call(mgmt, "mcrs:skins/config/set", json!({ "config": c }))).clone();
    assert_eq!(r["effective"]["active"], false, "{r}");
    srv.stop();
}
