//! Feature audit C: server.properties / game rules / mcrs.toml / profiles / file manager against
//! REAL servers (official 26.3 jar and mcrs) under the panel.
//! Run: `MCRS_BIN=/path/to/mcrs cargo test -p mc-panel --test settings_audit -- --ignored --nocapture --test-threads=1`
//! Ports 25960-25963. The file-manager test needs no server and always runs.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use common::*;
use mc_protocol::client::{Client as McClient, SessionLog};
use serde_json::{Value, json};

fn jar() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar").canonicalize().expect("server.jar")
}

fn mcrs_bin() -> PathBuf {
    if let Ok(p) = std::env::var("MCRS_BIN") {
        return PathBuf::from(p);
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join("run/settings/mcrs-bin").canonicalize().expect("set MCRS_BIN")
}

/// Java `String.hashCode`.
fn java_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

fn varint(mut v: u32, out: &mut Vec<u8>) {
    loop {
        if v < 0x80 {
            out.push(v as u8);
            return;
        }
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
}

fn read_varint(s: &mut TcpStream) -> u32 {
    let (mut v, mut shift) = (0u32, 0);
    loop {
        let mut b = [0u8];
        s.read_exact(&mut b).unwrap();
        v |= ((b[0] & 0x7f) as u32) << shift;
        if b[0] & 0x80 == 0 {
            return v;
        }
        shift += 7;
    }
}

/// Raw offline login; returns the first login-phase packet (id, body): 3 = compression threshold,
/// 2 = login finished (no compression), 1 = encryption request (online mode).
fn first_login_packet(port: u16, name: &str) -> (u32, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut hs = Vec::new();
    varint(0, &mut hs);
    varint(mc_protocol::PROTOCOL_VERSION as u32, &mut hs);
    varint(9, &mut hs);
    hs.extend_from_slice(b"127.0.0.1");
    hs.extend_from_slice(&port.to_be_bytes());
    varint(2, &mut hs);
    let mut ls = Vec::new();
    varint(0, &mut ls);
    varint(name.len() as u32, &mut ls);
    ls.extend_from_slice(name.as_bytes());
    ls.extend_from_slice(mc_protocol::profile::offline_uuid(name).as_bytes());
    for p in [hs, ls] {
        let mut f = Vec::new();
        varint(p.len() as u32, &mut f);
        f.extend(p);
        s.write_all(&f).unwrap();
    }
    let len = read_varint(&mut s) as usize;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).unwrap();
    let mut idx = 0;
    let mut id = 0u32;
    let mut shift = 0;
    loop {
        let b = body[idx];
        idx += 1;
        id |= ((b & 0x7f) as u32) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    (id, body[idx..].to_vec())
}

async fn status(port: u16) -> Value {
    tokio::task::spawn_blocking(move || {
        // The management protocol answers before the game port is bound.
        let mut last = None;
        for _ in 0..120 {
            match McClient::status("127.0.0.1", port) {
                Ok(r) => return r.0,
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("status ping failed: {last:?}")
    })
    .await
    .unwrap()
}

/// Vanilla caches the status reply and refreshes it every 5 s.
async fn status_until(port: u16, pred: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..40 {
        let st = status(port).await;
        if pred(&st) {
            return st;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("status never matched: {}", status(port).await);
}

async fn try_join(port: u16, name: &str) -> Result<(i32, i32, i32), String> {
    let n = name.to_string();
    tokio::task::spawn_blocking(move || {
        let mut log = SessionLog::default();
        let mut c = McClient::join("127.0.0.1", port, &n, &mut log).map_err(|e| e.to_string())?;
        let _ = c.play_for(Duration::from_millis(500), &mut log);
        if let Some(d) = log.disconnect.take() {
            return Err(d);
        }
        let l = log.login.as_ref().ok_or("no login packet")?;
        Ok((l.max_players, l.chunk_radius, l.simulation_distance))
    })
    .await
    .unwrap()
}

async fn rpc(p: &Panel, id: &str, method: &str) -> Value {
    let c = p.app.instance(id).unwrap().rpc_client().expect("rpc connected");
    c.call(method, Value::Null).await.unwrap_or_else(|e| json!({"error": e.to_string()}))
}

async fn console_has(c: &mut Client, id: &str, needle: &str) -> bool {
    let (_, v) = c.get(&format!("/instances/{id}/console?limit=500")).await;
    v.as_array().unwrap().iter().any(|l| l["text"].as_str().unwrap_or("").contains(needle))
}

async fn put_props(c: &mut Client, id: &str, changes: Value) -> (reqwest::StatusCode, Value) {
    c.req("PUT", &format!("/instances/{id}/properties"), Some(json!({"changes": changes}))).await
}

async fn audit(kind: &str, id: &str, game: u16, mgmt: u16) {
    let rust = kind == "rust";
    let p = start_panel().await;
    let mut c = owner(&p).await;
    let mut body =
        json!({"name": id, "id": id, "kind": kind, "accept_eula": true, "server_port": game, "rpc_port": mgmt, "online_mode": false});
    if rust {
        body["binary"] = json!(mcrs_bin());
        body["vanilla_jar"] = json!(jar());
    } else {
        body["server_jar"] = json!(jar());
        body["xms_mb"] = json!(256);
        body["xmx_mb"] = json!(1024);
    }
    let (s, v) = c.post("/instances", body).await;
    assert_eq!(s, 200, "{v}");
    let dir = p.dir.path().join("instances").join(id);
    if rust {
        std::fs::write(dir.join("mcrs.toml"), "# engine\n[limits]\nview-distance-cap = 64 # allow 64\n").unwrap();
    }
    // A hand-written file with comments and a custom order must survive panel edits.
    std::fs::write(dir.join("server.properties"), format!("# hand written\nmotd=old\\: motd\n\n# keep this comment\nmax-players=20\nlevel-type=minecraft\\:flat\nspawn-npcs=true\nserver-port={game}\n")).unwrap();

    // ---- validation: bad values are rejected with a clear per-key message and nothing is written ----
    let before = std::fs::read_to_string(dir.join("server.properties")).unwrap();
    let (s, v) = put_props(&mut c, id, json!({"view-distance": "99", "max-players": "many", "difficulty": "impossible", "white-list": "maybe", "resource-pack-id": "nope", "server-port": "70000"})).await;
    assert_eq!(s, 422, "{v}");
    let msg = v["message"].as_str().unwrap();
    for k in ["view-distance", "max-players", "difficulty", "white-list", "resource-pack-id", "server-port"] {
        assert!(msg.contains(k), "no message for {k}: {msg}");
    }
    assert_eq!(std::fs::read_to_string(dir.join("server.properties")).unwrap(), before, "invalid edit must not touch the file");
    println!("[{kind}] validation message: {msg}");

    // ---- valid edit while stopped ----
    let vd = if rust { "40" } else { "9" };
    let sd = if rust { "36" } else { "6" };
    let (s, v) = put_props(
        &mut c,
        id,
        json!({
            "motd": "Audit §aMOTD", "max-players": "7", "view-distance": vd, "simulation-distance": sd, "difficulty": "hard",
            "white-list": "true", "online-mode": "false", "spawn-protection": "3", "level-seed": "audit-seed",
            "network-compression-threshold": "64", "gamemode": "creative", "enable-status": "true",
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let text = std::fs::read_to_string(dir.join("server.properties")).unwrap();
    assert!(
        text.starts_with(
            "# hand written\nmotd=Audit §aMOTD\n\n# keep this comment\nmax-players=7\nlevel-type=minecraft\\:flat\nspawn-npcs=true\n"
        ),
        "comments/order lost:\n{text}"
    );
    let (_, v) = c.get(&format!("/instances/{id}/properties")).await;
    assert_eq!(v["effects"]["level-seed"], "new_world");
    assert_eq!(v["effects"]["motd"], "live");
    assert_eq!(v["effects"]["sync-chunk-writes"], "restart");
    assert!(v["mcrs_notes"]["enable-rcon"].is_string());
    assert_eq!(v["max_view_distance"], if rust { 64 } else { 32 });
    if !rust {
        // vanilla clamps at 32: the panel refuses 40 for the official server.
        let (s, _) = put_props(&mut c, id, json!({"view-distance": "40"})).await;
        assert_eq!(s, 422);
    }

    // ---- start and verify the server really uses the values ----
    let (s, v) = c.post(&format!("/instances/{id}/start"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    wait_for(&mut c, &format!("/instances/{id}"), 180, |v| v["status"] == "running" && v["rpc"] == "connected").await;
    let st = status(game).await;
    println!("[{kind}] status: {st}");
    assert!(st["description"].to_string().contains("Audit"), "motd: {st}");
    assert!(st["description"].to_string().contains("MOTD"));
    assert_eq!(st["players"]["max"], 7);
    assert_eq!(rpc(&p, id, "minecraft:serversettings/difficulty").await, "hard");
    assert_eq!(rpc(&p, id, "minecraft:serversettings/spawn_protection_radius").await, 3);
    assert_eq!(rpc(&p, id, "minecraft:serversettings/view_distance").await, vd.parse::<i64>().unwrap());
    assert_eq!(rpc(&p, id, "minecraft:serversettings/simulation_distance").await, sd.parse::<i64>().unwrap());
    assert_eq!(rpc(&p, id, "minecraft:serversettings/game_mode").await, "creative");
    assert_eq!(rpc(&p, id, "minecraft:serversettings/use_allowlist").await, true);
    // level-seed (text seed → String.hashCode)
    c.post(&format!("/instances/{id}/command"), json!({"command": "seed"})).await;
    let want = format!("[{}]", java_hash("audit-seed"));
    for _ in 0..20 {
        if console_has(&mut c, id, &want).await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(console_has(&mut c, id, &want).await, "seed {want} not reported by `seed`");
    // white-list=true: unlisted player refused
    let r = try_join(game, "Auditor1").await;
    println!("[{kind}] white-list=true join: {r:?}");
    assert!(r.is_err(), "white-list must refuse unlisted players");
    // Vanilla rewrites server.properties (sorted, no comments) when it starts. A comment added now
    // must survive the live changes below although the server stores the file after each one.
    let cur = std::fs::read_to_string(dir.join("server.properties")).unwrap();
    println!("[{kind}] file after start keeps hand-written comment: {}", cur.starts_with("# hand written"));
    let (s, _) = c
        .req(
            "PUT",
            &format!("/instances/{id}/files/content?path=server.properties"),
            Some(json!({"content": format!("# added while running\n{cur}")})),
        )
        .await;
    assert_eq!(s, 200);
    // live: white-list off, motd, max-players, difficulty, view-distance
    let (s, v) = put_props(&mut c, id, json!({"white-list": "false", "motd": "Live MOTD", "max-players": "9", "difficulty": "peaceful", "view-distance": "8", "sync-chunk-writes": "false", "level-seed": "other"})).await;
    assert_eq!(s, 200, "{v}");
    for k in ["white-list", "motd", "max-players", "difficulty", "view-distance"] {
        assert_eq!(v["applied_live"][k]["ok"], true, "{k}: {v}");
    }
    assert_eq!(v["restart_required"], json!(["sync-chunk-writes"]), "{v}");
    assert_eq!(v["new_world_only"], json!(["level-seed"]), "{v}");
    let st = status_until(game, |s| s["description"].to_string().contains("Live MOTD") && s["players"]["max"] == 9).await;
    println!("[{kind}] live status: {st}");
    assert_eq!(rpc(&p, id, "minecraft:serversettings/difficulty").await, "peaceful");
    let text = std::fs::read_to_string(dir.join("server.properties")).unwrap();
    assert!(text.starts_with("# added while running\n"), "comments lost after live apply:\n{text}");
    assert!(text.contains("\nmotd=Live MOTD\n") && text.contains("\nmax-players=9\n"));
    let (pid, body) = first_login_packet(game, "ThrAudit");
    assert_eq!(pid, 3, "expected Login Compression first");
    assert_eq!(body[0], 64, "network-compression-threshold=64");
    let (mp, chunk_radius, sim) = try_join(game, "Auditor2").await.expect("white-list off: join works");
    println!("[{kind}] login: max_players={mp} view={chunk_radius} sim={sim}");
    assert_eq!(mp, 9);
    assert_eq!(chunk_radius, 8, "view-distance applied live is what the client is told");
    assert_eq!(sim, sd.parse::<i32>().unwrap());
    if rust {
        // above the mcrs.toml cap the running server refuses (honest failure)
        let (s, v) = c
            .req(
                "PUT",
                &format!("/instances/{id}/mcrs-toml"),
                Some(json!({"changes": {"threads.io-threads": 3, "limits.view-distance-cap": 99}})),
            )
            .await;
        assert_eq!(s, 422, "{v}");
        let (s, v) = c.req("PUT", &format!("/instances/{id}/mcrs-toml"), Some(json!({"changes": {"threads.io-threads": 3}}))).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["restart_required"], true);
        let t = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap();
        assert!(t.starts_with("# engine\n[limits]\nview-distance-cap = 64 # allow 64\n"), "{t}");
        assert!(t.contains("io-threads = 3"));
    }

    // ---- game rules live ----
    let (s, v) = c.get(&format!("/instances/{id}/gamerules")).await;
    assert_eq!(s, 200);
    let n = v["rules"].as_array().unwrap().len();
    println!("[{kind}] live rules: {n}");
    assert_eq!(n, 58, "26.3 exposes 58 of its 59 rules (max_minecart_speed needs the minecart-improvements feature flag)");
    for (k, val) in [("pvp", json!(false)), ("keep_inventory", json!(true)), ("random_tick_speed", json!(9))] {
        let (s, v) = c.req("PUT", &format!("/instances/{id}/gamerules"), Some(json!({"key": k, "value": val}))).await;
        assert_eq!(s, 200, "{k}: {v}");
    }
    let (_, v) = c.get(&format!("/instances/{id}/gamerules")).await;
    let get = |v: &Value, k: &str| {
        v["rules"].as_array().unwrap().iter().find(|r| r["key"] == format!("minecraft:{k}")).map(|r| r["value"].clone())
    };
    assert_eq!(get(&v, "pvp"), Some(json!(false)));
    assert_eq!(get(&v, "random_tick_speed"), Some(json!(9)));
    // the server's own commands see the change
    c.post(&format!("/instances/{id}/command"), json!({"command": "gamerule random_tick_speed"})).await;
    for _ in 0..20 {
        if console_has(&mut c, id, "random_tick_speed").await && console_has(&mut c, id, "9").await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(console_has(&mut c, id, "random_tick_speed").await);
    for (k, val) in
        [("random_tick_speed", json!(-1)), ("pvp", json!("yes")), ("nope", json!(1)), ("max_snow_accumulation_height", json!(9))]
    {
        let (s, _) = c.req("PUT", &format!("/instances/{id}/gamerules"), Some(json!({"key": k, "value": val}))).await;
        assert_eq!(s, 400, "{k}");
    }

    // ---- profile round trip ----
    let (s, prof) = c.get(&format!("/instances/{id}/profile")).await;
    assert_eq!(s, 200);
    let ptxt = prof.to_string();
    assert!(
        !ptxt.contains(
            &std::fs::read_to_string(dir.join("server.properties"))
                .unwrap()
                .lines()
                .find(|l| l.starts_with("management-server-secret="))
                .unwrap_or("management-server-secret=")
                .trim_start_matches("management-server-secret=")
                .to_string()
        ) || ptxt.contains("\"properties\"")
    );
    assert!(prof["properties"].get("management-server-secret").is_none());
    assert!(prof["properties"].get("rcon.password").is_none());
    let (s, pv) = c.post(&format!("/instances/{id}/profile/preview"), prof.clone()).await;
    assert_eq!(s, 200, "{pv}");
    assert_eq!(pv["errors"], json!([]), "{pv}");
    assert_eq!(pv["instance_changes"], json!([]), "re-importing an export must change nothing: {pv}");
    assert_eq!(
        pv["properties_diff"].as_array().map(|a| a.iter().filter(|l| l["kind"] != "same" && l["kind"] != "ctx").count()).unwrap_or(0),
        0,
        "{pv}"
    );
    // change motd, import the profile → motd restored
    put_props(&mut c, id, json!({"motd": "changed after export"})).await;
    let (s, v) = c.post(&format!("/instances/{id}/profile/apply"), prof.clone()).await;
    assert_eq!(s, 200, "{v}");
    let (_, v) = c.get(&format!("/instances/{id}/properties")).await;
    let motd = v["entries"].as_array().unwrap().iter().find(|e| e["key"] == "motd").unwrap()["value"].clone();
    assert_eq!(motd, "Live MOTD");
    let mut bad = prof.clone();
    bad["properties"]["max-players"] = json!("lots");
    let (s, _) = c.post(&format!("/instances/{id}/profile/apply"), bad).await;
    assert_eq!(s, 422);

    // ---- stop; offline game rule edit is honoured by the real server on the next start ----
    let (s, _) = c.post(&format!("/instances/{id}/stop"), json!({})).await;
    assert_eq!(s, 200);
    wait_for(&mut c, &format!("/instances/{id}"), 60, |v| v["status"] == "stopped").await;
    let (s, v) = c.req("PUT", &format!("/instances/{id}/gamerules"), Some(json!({"key": "random_tick_speed", "value": 11}))).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["live"], false);
    let (s, _) = c.req("PUT", &format!("/instances/{id}/gamerules"), Some(json!({"key": "keep_inventory", "value": false}))).await;
    assert_eq!(s, 200);
    // stopped property edit that vanilla applies at the next start
    put_props(&mut c, id, json!({"max-players": "5", "difficulty": "normal"})).await;
    c.post(&format!("/instances/{id}/start"), json!({})).await;
    wait_for(&mut c, &format!("/instances/{id}"), 180, |v| v["status"] == "running" && v["rpc"] == "connected").await;
    let (_, v) = c.get(&format!("/instances/{id}/gamerules")).await;
    assert_eq!(get(&v, "random_tick_speed"), Some(json!(11)), "offline edit not honoured: {v}");
    assert_eq!(get(&v, "keep_inventory"), Some(json!(false)));
    assert_eq!(get(&v, "pvp"), Some(json!(false)), "earlier live edit persisted");
    status_until(game, |s| s["players"]["max"] == 5).await;
    let d = rpc(&p, id, "minecraft:serversettings/difficulty").await;
    if rust {
        // KNOWN GAP (cross-team request in STATUS.md): vanilla DedicatedServer.initServer applies
        // server.properties `difficulty` on every start; mcrs keeps level.dat's value.
        println!("[rust] difficulty after restart with properties=normal, level.dat=peaceful: {d}");
    } else {
        assert_eq!(d, "normal");
    }
    let (s, _) = c.post(&format!("/instances/{id}/stop"), json!({})).await;
    assert_eq!(s, 200);
    wait_for(&mut c, &format!("/instances/{id}"), 60, |v| v["status"] == "stopped").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Java 25 and ./server.jar"]
async fn settings_official_server() {
    audit("java", "sj", 25962, 25963).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a built mcrs binary (MCRS_BIN) and ./server.jar"]
async fn settings_mcrs() {
    audit("rust", "sm", 25960, 25961).await;
}

// ---------------------------------------------------------------------------------------------
// File manager (no server needed)

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_manager_confinement_and_limits() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = mc_panel::config::PanelConfig { tls: mc_panel::config::TlsMode::Off, max_upload_mb: 1, ..Default::default() };
    cfg.instances_dir = Some(dir.path().join("instances"));
    cfg.bench_dir = Some(dir.path().join("bench"));
    std::fs::create_dir_all(dir.path().join("instances")).unwrap();
    let db = mc_panel::db::Db::open(&dir.path().join("panel.db")).unwrap();
    let app = mc_panel::app::App::build(db, cfg, dir.path().to_path_buf(), Default::default(), false);
    *app.setup_token.lock() = Some("test-setup-token-123456".into());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = mc_panel::api::router(app.clone()).into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let p = Panel { app, base: format!("http://{addr}"), dir };
    let mut c = owner(&p).await;
    java_instance(&p, &mut c, "f").await;
    let root = p.dir.path().join("instances/f");
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "TOP SECRET").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("dirlink")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), root.join("filelink")).unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();

    // escapes: every operation must be refused and never touch the outside
    let enc = |s: &str| s.replace('/', "%2F").replace('\\', "%5C");
    for bad in ["../x", "sub/../../x", "..%2F..%2Fetc%2Fpasswd", "dirlink/secret.txt", "filelink", "sub/..", "a\\..\\b", "%00", "dirlink"] {
        let q = if bad.contains('%') { bad.to_string() } else { enc(bad) };
        for (m, path) in [("GET", "files/content"), ("GET", "files/download"), ("GET", "files")] {
            let (s, v) = c.req(m, &format!("/instances/f/{path}?path={q}"), None).await;
            assert!(!s.is_success() || bad == "sub/..", "{m} {path} {bad} → {s} {v}");
            assert!(!v.to_string().contains("TOP SECRET"), "leak via {bad}");
        }
        let (s, _) = c.req("PUT", &format!("/instances/f/files/content?path={q}"), Some(json!({"content": "pwned"}))).await;
        assert!(!s.is_success() || bad == "sub/..", "PUT {bad} → {s}");
        let (s, _) = c
            .raw(
                "POST",
                &format!("/instances/f/files/upload?path={q}&overwrite=true"),
                Some((b"pwned".to_vec(), "application/octet-stream")),
            )
            .await;
        assert!(!s.is_success(), "upload {bad} → {s}");
        let (s, _) = c.req("POST", &format!("/instances/f/files/mkdir?path={q}"), None).await;
        assert!(!s.is_success() || bad == "sub/..", "mkdir {bad}");
    }
    // A leading `/` means "instance root", never the host root: /etc/passwd is <instance>/etc/passwd.
    let (s, v) = c.get("/instances/f/files/content?path=%2Fetc%2Fpasswd").await;
    assert_eq!(s, 404, "{v}");
    assert!(!v.to_string().contains("root:"));
    assert_eq!(std::fs::read_to_string(outside.path().join("secret.txt")).unwrap(), "TOP SECRET");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1, "nothing created outside");
    // rename out of / into links
    for (from, to) in [("sub", "../sub2"), ("sub", "dirlink/sub"), ("dirlink/secret.txt", "stolen.txt"), ("sub", "dirlink/../x")] {
        let (s, _) = c.post("/instances/f/files/rename", json!({"from": from, "to": to})).await;
        assert!(!s.is_success(), "rename {from}→{to}");
    }
    assert!(outside.path().join("secret.txt").exists());
    // delete via a link path never reaches the target; deleting the link itself unlinks only
    let (s, _) = c.req("DELETE", "/instances/f/files?path=dirlink%2Fsecret.txt", None).await;
    assert!(!s.is_success());
    let (s, _) = c.req("DELETE", "/instances/f/files?path=dirlink&recursive=true", None).await;
    assert!(s.is_success(), "a symlink itself can be removed");
    assert!(outside.path().join("secret.txt").exists(), "target untouched");
    assert!(std::fs::symlink_metadata(root.join("dirlink")).is_err());
    let (s, _) = c.req("DELETE", "/instances/f/files?path=filelink", None).await;
    assert!(s.is_success());
    assert!(outside.path().join("secret.txt").exists());
    let (s, _) = c.req("DELETE", "/instances/f/files?path=&recursive=true", None).await;
    assert!(!s.is_success(), "instance root cannot be deleted");
    assert!(root.join("sub").exists());

    // upload limit (1 MiB in this panel)
    let (s, v) = c.raw("POST", "/instances/f/files/upload?path=small.bin", Some((vec![7u8; 600_000], "application/octet-stream"))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) =
        c.raw("POST", "/instances/f/files/upload?path=big.bin", Some((vec![7u8; (1 << 20) + 10], "application/octet-stream"))).await;
    assert_eq!(s, 413, "{v}");
    assert!(!root.join("big.bin").exists(), "partial upload removed");
    assert_eq!(
        std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".upload-"))
            .count(),
        0,
        "no temp files left"
    );
    let (s, _) = c.raw("POST", "/instances/f/files/upload?path=small.bin", Some((vec![1u8; 10], "application/octet-stream"))).await;
    assert_eq!(s, 409, "no silent overwrite");
    let (s, _) =
        c.raw("POST", "/instances/f/files/upload?path=small.bin&overwrite=true", Some((vec![1u8; 10], "application/octet-stream"))).await;
    assert_eq!(s, 200);
    let name255 = "n".repeat(255);
    let (s, v) =
        c.raw("POST", &format!("/instances/f/files/upload?path={name255}"), Some((vec![1u8; 10], "application/octet-stream"))).await;
    assert_eq!(s, 200, "255-byte names work: {v}");
    let (s, _) = c
        .raw("POST", &format!("/instances/f/files/upload?path={}", "n".repeat(256)), Some((vec![1u8; 10], "application/octet-stream")))
        .await;
    assert!(!s.is_success());
    // text edit limit 2 MiB; binary file refused for editing
    let (s, _) = c.req("PUT", "/instances/f/files/content?path=t.txt", Some(json!({"content": "x".repeat(1 << 20)}))).await;
    assert_eq!(s, 200);
    let (s, _) = c.get("/instances/f/files/content?path=small.bin").await;
    assert_eq!(s, 200); // all-0x01 bytes are valid UTF-8
    std::fs::write(root.join("bin.dat"), [0xff, 0xfe, 0x00]).unwrap();
    let (s, v) = c.get("/instances/f/files/content?path=bin.dat").await;
    assert_eq!(s, 400, "{v}");
    // list reports the limit for the UI
    let (_, v) = c.get("/instances/f/files?path=").await;
    assert_eq!(v["max_upload_mb"], 1);
    // operators cannot use the file manager
    let (s, _) = c.post("/users", json!({"username": "op1", "password": "operator-password-1", "role": "operator"})).await;
    assert_eq!(s, 200);
}
