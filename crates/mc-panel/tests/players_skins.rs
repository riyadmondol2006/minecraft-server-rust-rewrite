//! HTTP tests of the player-management and skins APIs that need no Minecraft server: RBAC,
//! CSRF, validation (injection attempts), audit entries, `mcrs.toml` `[skins]` editing while
//! stopped, and the texture-fetch allow-list (SSRF).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use serde_json::{Value, json};

async fn rust_instance(p: &Panel, c: &mut Client, id: &str) {
    // These tests never start the server; a file with a zip signature satisfies the
    // "vanilla_jar must be the official server.jar (a zip)" check at creation.
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let jar = std::env::temp_dir().join(format!("mcrs-test-vanilla-{}-{id}-{n}.jar", std::process::id()));
    std::fs::write(&jar, b"PK\x03\x04placeholder").unwrap();
    let (s, v) = c
        .post(
            "/instances",
            json!({"name": id, "id": id, "kind": "rust", "binary": "mcrs", "accept_eula": true, "server_port": 25671, "online_mode": false, "vanilla_jar": jar}),
        )
        .await;
    let _ = std::fs::remove_file(&jar);
    assert_eq!(s, 200, "{v}");
    let _ = p;
}

/// Owner + an operator and a viewer granted on `inst`, and an operator without a grant.
async fn users(p: &Panel, o: &mut Client, inst: &str) -> (Client, Client, Client) {
    let mut mk = async |name: &str, pw: &str, role: &str, grant: Option<&str>| {
        let (s, v) = o.post("/users", json!({"username": name, "password": pw, "role": role})).await;
        assert_eq!(s, 200, "{v}");
        if let Some(g) = grant {
            let (s, _) = o.req("PUT", &format!("/users/{}/access", v["id"]), Some(json!({inst: g}))).await;
            assert_eq!(s, 200);
        }
        let mut c = Client::new(&p.base);
        let (s, v) = c.login(name, pw).await;
        assert_eq!(s, 200, "{v}");
        c
    };
    let op = mk("olly", "operator-password", "operator", Some("operator")).await;
    let vi = mk("vic", "viewer-password1", "viewer", Some("viewer")).await;
    let stranger = mk("sam", "operator-password2", "operator", None).await;
    (op, vi, stranger)
}

fn audit_rows(p: &Panel, action: &str) -> Vec<(String, String, bool, String)> {
    p.app
        .db
        .with(|c| {
            let mut st = c.prepare("SELECT username, target, success, details FROM audit WHERE action=?1 ORDER BY id")?;
            let v = st
                .query_map([action], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap()
}

#[tokio::test]
async fn player_actions_rbac_validation_and_csrf() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    java_instance(&p, &mut o, "jv").await;
    let (mut op, mut vi, mut stranger) = users(&p, &mut o, "jv").await;

    // viewers read, never act
    let (s, v) = vi.get("/instances/jv/players/live").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["running"], false);
    let (s, _) = vi.post("/instances/jv/players/action", json!({"action": "heal", "players": ["Steve"]})).await;
    assert_eq!(s, 403);
    // no grant → the instance does not exist for them
    let (s, _) = stranger.post("/instances/jv/players/action", json!({"action": "heal", "players": ["Steve"]})).await;
    assert_eq!(s, 404);
    // CSRF header required
    let mut no_csrf = op.clone();
    no_csrf.csrf = None;
    let (s, v) = no_csrf.post("/instances/jv/players/action", json!({"action": "heal", "players": ["Steve"]})).await;
    assert_eq!((s.as_u16(), v["error"].as_str()), (403, Some("csrf")));
    let mut evil = op.clone();
    evil.origin = Some("https://evil.example".into());
    let (s, _) = evil.post("/instances/jv/players/action", json!({"action": "heal", "players": ["Steve"]})).await;
    assert_eq!(s, 403);

    // validation happens before anything is sent anywhere (422), even with the server stopped
    let bad: Vec<Value> = vec![
        json!({"action": "heal", "players": ["Steve\nstop"]}),
        json!({"action": "heal", "players": ["Steve stop"]}),
        json!({"action": "heal", "players": ["@a"]}),
        json!({"action": "heal", "players": ["§cSteve"]}),
        json!({"action": "teleport", "players": ["Steve"], "params": {"x": "NaN", "y": 1, "z": 1}}),
        json!({"action": "teleport", "players": ["Steve"], "params": {"x": 1, "y": 1}}),
        json!({"action": "teleport", "players": ["Steve"], "params": {"x": 1e308, "y": 1, "z": 1}}),
        json!({"action": "teleport", "players": ["Steve"], "params": {"x": 1, "y": 1, "z": 1, "dimension": "overworld run op Mallory"}}),
        json!({"action": "teleport", "players": ["Steve"], "params": {"mode": "player", "target": "Alex; stop"}}),
        json!({"action": "give", "players": ["Steve"], "params": {"item": "minecraft:diamond 64\nop Mallory"}}),
        json!({"action": "give", "players": ["Steve"], "params": {"item": "minecraft:diamond[minecraft:custom_name='x']"}}),
        json!({"action": "give", "players": ["Steve"], "params": {"item": "minecraft:diamond", "count": 1000000}}),
        json!({"action": "effect_give", "players": ["Steve"], "params": {"effect": "minecraft:speed infinite 255 true\nstop"}}),
        json!({"action": "gamemode", "players": ["Steve"], "params": {"mode": "god"}}),
        json!({"action": "message", "players": ["Steve"], "params": {"text": "a\r\nstop"}}),
        json!({"action": "kick", "players": ["Steve"], "params": {"message": "x\u{0}y"}}),
        json!({"action": "op", "players": ["Steve"], "params": {"level": 99}}),
        json!({"action": "sudo", "players": ["Steve"]}),
    ];
    for b in bad {
        let (s, v) = op.post("/instances/jv/players/action", b.clone()).await;
        assert_eq!(s, 422, "{b} -> {v}");
    }
    let (s, _) = op.post("/instances/jv/players/action", json!({"action": "heal", "players": []})).await;
    assert_eq!(s, 400);
    let many: Vec<String> = (0..101).map(|i| format!("p{i}")).collect();
    let (s, _) = op.post("/instances/jv/players/action", json!({"action": "heal", "players": many})).await;
    assert_eq!(s, 400, "bulk limit");
    // destructive actions need confirm
    let (s, v) = op.post("/instances/jv/players/action", json!({"action": "kill", "players": ["Steve"]})).await;
    assert_eq!(s, 400, "{v}");
    // valid request, server stopped
    let (s, v) = op.post("/instances/jv/players/action", json!({"action": "kill", "players": ["Steve"], "confirm": true})).await;
    assert_eq!(s, 503, "{v}");

    // metadata for the pickers
    let (s, v) = vi.get("/meta/items").await;
    assert_eq!(s, 200);
    let items = v["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["id"] == "minecraft:diamond_sword" && i["name"] == "Diamond Sword" && i["max_stack"] == 1));
    assert!(!items.iter().any(|i| i["id"] == "minecraft:air"));
    let (_, v) = vi.get("/meta/effects").await;
    assert!(v["effects"].as_array().unwrap().iter().any(|e| e["id"] == "minecraft:instant_health"));
    let (s, _) = Client::new(&p.base).get("/meta/items").await;
    assert_eq!(s, 401);

    // offline players and path validation
    let (s, v) = vi.get("/instances/jv/players/offline").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["players"], json!([]));
    let (s, _) = vi.get("/instances/jv/players/offline/..%2F..%2Fetc%2Fpasswd").await;
    assert_eq!(s, 400);
    let (s, _) = vi.get("/instances/jv/players/online/a%0Astop").await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn skins_stopped_instance_edits_mcrs_toml() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    rust_instance(&p, &mut o, "rs").await;
    java_instance(&p, &mut o, "jv").await;
    let (mut op, mut vi, _) = users(&p, &mut o, "rs").await;
    let dir = p.dir.path().join("instances/rs");
    let original = "# tuning\n[threads]\nio-threads = 3 # three\n\n[skins]\nenabled = true\n\n[skins.command]\npermission_level = 1\n\n[limits]\nview-distance-cap = 20\n";
    std::fs::write(dir.join("mcrs.toml"), original).unwrap();

    // Java: honest unsupported
    let (s, v) = o.get("/instances/jv/skins").await;
    assert_eq!(s, 501);
    assert_eq!(v["message"], "Built-in skin restoring is only available on the mcrs server");

    let (s, v) = vi.get("/instances/rs/skins").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["source"], "file");
    assert_eq!(v["config"]["enabled"], true);
    assert_eq!(v["config"]["command"]["permission_level"], 1);

    // master switch: operator yes, viewer no
    let (s, _) = vi.post("/instances/rs/skins/enabled", json!({"enabled": false})).await;
    assert_eq!(s, 403);
    let (s, v) = op.post("/instances/rs/skins/enabled", json!({"enabled": false})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["enabled"], false);
    assert_eq!(v["source"], "file");
    let text = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap();
    assert!(text.starts_with("# tuning\n[threads]\nio-threads = 3 # three\n"), "{text}");
    assert!(text.contains("[limits]\nview-distance-cap = 20"), "{text}");
    let cfg = mc_skins::SkinsConfig::from_toml_document(&text).unwrap();
    assert_eq!(cfg.enabled, mc_skins::config::Enabled::Off);
    assert_eq!(cfg.command.permission_level, 1, "other skins options kept");
    assert_eq!(v["effective"]["active"], false);

    // "auto" (the default): active exactly when server.properties has online-mode=false
    let props_path = dir.join("server.properties");
    let set_online = |on: bool| {
        let t = std::fs::read_to_string(&props_path).unwrap_or_default();
        let mut lines: Vec<String> = t.lines().filter(|l| !l.starts_with("online-mode=")).map(str::to_owned).collect();
        lines.push(format!("online-mode={on}"));
        std::fs::write(&props_path, lines.join("\n") + "\n").unwrap();
    };
    set_online(false);
    let (s, v) = op.post("/instances/rs/skins/enabled", json!({"enabled": "auto"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["enabled"], "auto");
    assert_eq!(v["effective"]["active"], true, "{v}");
    assert!(v["effective"]["reason"].as_str().unwrap().contains("online-mode is off"), "{v}");
    let text = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap();
    assert!(text.contains("enabled = \"auto\""), "{text}");
    set_online(true);
    let (_, v) = vi.get("/instances/rs/skins").await;
    assert_eq!(v["config"]["enabled"], "auto");
    assert_eq!((v["effective"]["active"].clone(), v["effective"]["online_mode"].clone()), (json!(false), json!(true)), "{v}");
    let (s, _) = op.post("/instances/rs/skins/enabled", json!({"enabled": "yes"})).await;
    assert_ne!(s, 200);

    // full options: admin only; field errors inline; secret never echoed
    let (_, v) = op.get("/instances/rs/skins").await;
    let mut c = v["config"].clone();
    c["providers"]["mineskin"]["api_key"] = json!("top-secret-key");
    let (s, _) = op.req("PUT", "/instances/rs/skins/config", Some(json!({"config": c.clone()}))).await;
    assert_eq!(s, 403, "operators cannot change the options / API key");
    let (s, v) = o.req("PUT", "/instances/rs/skins/config", Some(json!({"config": c}))).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["config"]["providers"]["mineskin"]["api_key"], "********");
    let (_, v) = vi.get("/instances/rs/skins").await;
    assert_eq!(v["config"]["providers"]["mineskin"]["api_key"], "********");
    assert!(!v.to_string().contains("top-secret-key"));
    let mut c = v["config"].clone();
    c["request"]["timeout"] = json!(0);
    c["join"]["apply_delay"] = json!(99999);
    let (s, v) = o.req("PUT", "/instances/rs/skins/config", Some(json!({"config": c}))).await;
    assert_eq!(s, 422, "{v}");
    let fields: Vec<&str> = v["fields"].as_array().unwrap().iter().map(|f| f["field"].as_str().unwrap()).collect();
    assert!(fields.iter().any(|f| f.contains("timeout")) && fields.iter().any(|f| f.contains("apply_delay")), "{fields:?}");
    let text = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap();
    assert_eq!(
        mc_skins::SkinsConfig::from_toml_document(&text).unwrap().providers.mineskin.api_key,
        "top-secret-key",
        "stored, and the invalid post wrote nothing"
    );

    // per-player actions need the running server; input is validated first
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let (s, _) = op.raw("POST", "/instances/rs/skins/players/Steve/upload", Some((png, "application/octet-stream"))).await;
    assert_eq!(s, 422);
    let (s, _) =
        op.raw("POST", "/instances/rs/skins/players/Steve/upload", Some((vec![0u8; (1 << 20) + 1], "application/octet-stream"))).await;
    assert_eq!(s, 413);
    let skin = mc_panel::skins::encode_png(64, 64, &vec![200u8; 64 * 64 * 4]);
    let (s, v) =
        op.raw("POST", "/instances/rs/skins/players/Steve/upload?variant=slim", Some((skin.clone(), "application/octet-stream"))).await;
    assert_eq!(s, 409, "{v}");
    let (s, _) = op.raw("POST", "/instances/rs/skins/players/Steve/upload?variant=huge", Some((skin, "application/octet-stream"))).await;
    assert_eq!(s, 422);
    let (s, _) = op.post("/instances/rs/skins/players/a%0Ab/reset", json!({})).await;
    assert_eq!(s, 422);
    let (s, _) = vi.post("/instances/rs/skins/players/Steve/reset", json!({})).await;
    assert_eq!(s, 403);

    // audit: who changed what, without the secret
    let rows = audit_rows(&p, "skins.enabled");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!((rows[0].0.as_str(), rows[0].2), ("olly", true));
    let rows = audit_rows(&p, "skins.config");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[0].2 && rows[0].3.contains("providers.mineskin.api_key"), "{rows:?}");
    assert!(!rows[1].2, "failed validation is audited as a failure");
    assert!(rows.iter().all(|r| !r.3.contains("top-secret-key")));
}

#[tokio::test]
async fn texture_fetch_allow_list_blocks_ssrf() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    rust_instance(&p, &mut o, "rs").await;
    // A local service that must never be contacted.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    tokio::spawn(async move {
        while let Ok((_s, _)) = listener.accept().await {
            h2.fetch_add(1, Ordering::SeqCst);
        }
    });
    let hash = "0123456789abcdef0123456789abcdef";
    for url in [
        format!("http://127.0.0.1:{port}/texture/{hash}"),
        format!("http://textures.minecraft.net@127.0.0.1:{port}/texture/{hash}"),
        format!("http://localhost:{port}/texture/{hash}"),
        format!("http://textures.minecraft.net:{port}/texture/{hash}"),
        format!("http://[::ffff:127.0.0.1]:{port}/texture/{hash}"),
        "http://169.254.169.254/latest/meta-data/".to_string(),
        "file:///etc/passwd".to_string(),
    ] {
        let enc: String = url.bytes().map(|b| format!("%{b:02X}")).collect();
        let (s, v) = o.get(&format!("/instances/rs/skins/face?url={enc}")).await;
        assert_eq!(s, 400, "{url} -> {v}");
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the panel contacted a non-allow-listed host");
    let (s, _) = Client::new(&p.base).get(&format!("/instances/rs/skins/face?url=https://textures.minecraft.net/texture/{hash}")).await;
    assert_eq!(s, 401, "needs a session");
}
