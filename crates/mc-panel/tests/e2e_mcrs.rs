//! End-to-end test of the player-management and skins pages against a REAL `mcrs` server
//! started by the panel, with protocol bots online (`mc_protocol::client`, offline mode).
//!
//! Run: `cargo build -p mc-server && cargo test -p mc-panel --test e2e_mcrs -- --ignored --nocapture`
//! The binary is taken from `$MCRS_BIN`, else `$CARGO_TARGET_DIR/debug/mcrs`, else
//! `target/debug/mcrs`; vanilla data from `./server.jar`. Ports 25666 (game) / 25667 (management).
//! `MCRS_E2E_NETWORK=1` additionally sets a real Mojang skin and renders its head.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::bot::Bot;
use common::*;
use serde_json::{Value, json};

const GAME: u16 = 25666;
const MGMT: u16 = 25667;

fn mcrs_bin() -> PathBuf {
    if let Ok(p) = std::env::var("MCRS_BIN") {
        return PathBuf::from(p);
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("target"));
    target.join("debug/mcrs").canonicalize().expect("mcrs binary (cargo build -p mc-server, or set MCRS_BIN)")
}

async fn act(c: &mut Client, players: &[&str], action: &str, params: Value) -> Value {
    let (s, v) =
        c.post("/instances/m/players/action", json!({"action": action, "players": players, "params": params, "confirm": true})).await;
    assert_eq!(s, 200, "{action}: {v}");
    println!("{action} {players:?} -> {}", v["results"]);
    v
}

fn ok(v: &Value) -> bool {
    v["results"].as_array().unwrap().iter().all(|r| r["ok"] == true)
}

async fn details(c: &mut Client, name: &str) -> Value {
    let (s, v) = c.get(&format!("/instances/m/players/online/{name}")).await;
    assert_eq!(s, 200, "{v}");
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a built mcrs binary and server.jar at the repository root"]
async fn mcrs_players_and_skins() {
    let jar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar").canonicalize().expect("server.jar");
    let bin = mcrs_bin();
    let p = start_panel().await;
    let mut c = owner(&p).await;
    let (s, v) = c
        .post(
            "/instances",
            json!({"name": "E2E mcrs", "id": "m", "kind": "rust", "binary": bin, "accept_eula": true,
            "server_port": GAME, "rpc_port": MGMT, "online_mode": false}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c.req("PATCH", "/instances/m", Some(json!({"engine_args": ["--vanilla", jar, "--threads", "2"]}))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c
        .req("PUT", "/instances/m/properties", Some(json!({"changes": {"white-list": "false", "level-type": "minecraft:flat", "view-distance": "4", "simulation-distance": "4", "spawn-protection": "0"}})))
        .await;
    assert_eq!(s, 200, "{v}");
    // mcrs.toml with engine settings and a comment that must survive [skins] rewrites;
    // auto-fetch off so logins do not depend on Mojang.
    let dir = p.dir.path().join("instances/m");
    let toml_src = "# my engine settings\n[limits]\nview-distance-cap = 16 # keep\n\n[skins]\nenabled = true\n\n[skins.join.auto_fetch]\nenabled = false\n";
    std::fs::write(dir.join("mcrs.toml"), toml_src).unwrap();

    let (s, v) = c.post("/instances/m/start", json!({})).await;
    assert_eq!(s, 200, "{v}");
    wait_for(&mut c, "/instances/m", 120, |v| v["status"] == "running" && v["rpc"] == "connected").await;

    // ---- skins while running -----------------------------------------------------------------
    let (s, v) = c.get("/instances/m/skins").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["source"], "live");
    assert_eq!(v["config"]["enabled"], true);
    assert_eq!(v["config"]["join"]["auto_fetch"]["enabled"], false);
    let (s, v) = c.post("/instances/m/skins/enabled", json!({"enabled": false})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["source"], "live");
    assert_eq!(v["enabled"], false);
    let text = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap();
    assert!(text.starts_with("# my engine settings\n[limits]\nview-distance-cap = 16 # keep\n"), "{text}");
    assert_eq!(mc_skins::SkinsConfig::from_toml_document(&text).unwrap().enabled, mc_skins::config::Enabled::Off);
    let (_, v) = c.get("/instances/m/skins").await;
    assert_eq!(v["config"]["enabled"], false);
    // invalid options come back as field errors
    let mut bad_cfg = v["config"].clone();
    bad_cfg["request"]["timeout"] = json!(0);
    let (s, v) = c.req("PUT", "/instances/m/skins/config", Some(json!({"config": bad_cfg}))).await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["error"], "validation");
    assert!(v["fields"].as_array().unwrap().iter().any(|f| f["field"].as_str().unwrap().contains("timeout")), "{v}");
    // API key is a secret: set it, never read it back
    let (_, v) = c.get("/instances/m/skins").await;
    let mut cfg = v["config"].clone();
    cfg["providers"]["mineskin"]["api_key"] = json!("panel-e2e-key");
    cfg["enabled"] = json!(true);
    let (s, v) = c.req("PUT", "/instances/m/skins/config", Some(json!({"config": cfg}))).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["config"]["providers"]["mineskin"]["api_key"], "********");
    assert_eq!(v["config"]["enabled"], true);
    let (_, audit) = c.get("/audit?action=skins&limit=20").await;
    assert!(!audit.to_string().contains("panel-e2e-key"), "API key leaked into the audit log");

    // ---- players -------------------------------------------------------------------------------
    let a = tokio::task::spawn_blocking(|| Bot::join(GAME, "PanelBotA")).await.unwrap();
    let b = tokio::task::spawn_blocking(|| Bot::join(GAME, "PanelBotB")).await.unwrap();
    let v = wait_for(&mut c, "/instances/m/players/live", 30, |v| v["players"].as_array().is_some_and(|a| a.len() == 2)).await;
    assert_eq!(v["source"], "mcrs");
    let row = v["players"].as_array().unwrap().iter().find(|p| p["name"] == "PanelBotA").unwrap().clone();
    for k in ["uuid", "game_mode", "dimension", "pos", "health", "max_health", "food", "ping_ms", "inventory", "xp_level", "effects"] {
        assert!(row.get(k).is_some(), "missing {k} in {row}");
    }

    // input validation never reaches the server
    let (s, v) = c.post("/instances/m/players/action", json!({"action": "heal", "players": ["PanelBotA\nstop"]})).await;
    assert_eq!(s, 422, "{v}");
    let (s, v) = c
        .post(
            "/instances/m/players/action",
            json!({"action": "teleport", "players": ["PanelBotA"], "params": {"x": "NaN", "y": 0, "z": 0}}),
        )
        .await;
    assert_eq!(s, 422, "{v}");
    let (s, v) = c.post("/instances/m/players/action", json!({"action": "kill", "players": ["PanelBotA"]})).await;
    assert_eq!(s, 400, "kill needs confirm: {v}");

    let v = act(&mut c, &["PanelBotA"], "gamemode", json!({"mode": "creative"})).await;
    assert!(ok(&v));
    assert_eq!(details(&mut c, "PanelBotA").await["game_mode"], "creative");
    let v = act(&mut c, &["PanelBotA"], "teleport", json!({"x": 10.5, "y": 70, "z": -20.5})).await;
    assert!(ok(&v));
    let d = details(&mut c, "PanelBotA").await;
    assert_eq!(d["pos"]["x"], 10.5);
    assert_eq!(d["pos"]["z"], -20.5);
    let v = act(&mut c, &["PanelBotB"], "teleport", json!({"mode": "player", "target": "PanelBotA"})).await;
    assert!(ok(&v));
    assert_eq!(details(&mut c, "PanelBotB").await["pos"]["x"], 10.5);
    let v = act(&mut c, &["PanelBotA", "PanelBotB"], "teleport", json!({"mode": "spawn"})).await;
    assert!(ok(&v), "bulk teleport to spawn");
    let v = act(&mut c, &["PanelBotA"], "teleport", json!({"x": 0, "y": 80, "z": 0, "dimension": "minecraft:the_nether"})).await;
    let r = &v["results"][0];
    assert!(r["ok"] == true || (r["status"] == "unsupported" && r["message"].as_str().unwrap().contains("not implemented yet")), "{r}");
    let v = act(&mut c, &["PanelBotA", "PanelBotB"], "heal", json!({})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA"], "feed", json!({})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA"], "give", json!({"item": "minecraft:diamond", "count": 5})).await;
    assert!(ok(&v));
    let d = details(&mut c, "PanelBotA").await;
    assert!(d["inventory"].as_array().unwrap().iter().any(|i| i["id"] == "minecraft:diamond" && i["count"] == 5), "{}", d["inventory"]);
    // more than fits: mcrs has no item entities → its "not implemented yet" is shown, not success
    let v = act(&mut c, &["PanelBotB"], "give", json!({"item": "minecraft:dirt", "count": 6400})).await;
    let r = &v["results"][0];
    assert_eq!(r["ok"], false, "{r}");
    println!("oversized give -> {} / {}", r["status"], r["message"]);
    let v = act(&mut c, &["PanelBotA"], "effect_give", json!({"effect": "minecraft:speed", "seconds": 120, "amplifier": 1})).await;
    assert!(ok(&v));
    let d = details(&mut c, "PanelBotA").await;
    assert!(d["effects"].as_array().unwrap().iter().any(|e| e["effect"] == "minecraft:speed"), "{}", d["effects"]);
    let v = act(&mut c, &["PanelBotA"], "effect_clear", json!({})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA"], "xp", json!({"mode": "add", "amount": 5, "unit": "levels"})).await;
    assert!(ok(&v));
    assert_eq!(details(&mut c, "PanelBotA").await["xp_level"], 5);
    let v = act(&mut c, &["PanelBotA"], "spawnpoint", json!({"x": 3, "y": 65, "z": 4})).await;
    assert!(ok(&v));
    assert_eq!(details(&mut c, "PanelBotA").await["spawn"]["x"], 3);
    let v = act(&mut c, &["PanelBotA"], "message", json!({"text": "hello from the panel"})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA"], "clear", json!({"item": "minecraft:diamond", "max_count": 2})).await;
    assert!(ok(&v));
    let d = details(&mut c, "PanelBotA").await;
    assert!(d["inventory"].as_array().unwrap().iter().any(|i| i["id"] == "minecraft:diamond" && i["count"] == 3));
    let v = act(&mut c, &["PanelBotA"], "op", json!({"level": 2})).await;
    assert!(ok(&v));
    let v = wait_for(&mut c, "/instances/m/players/live", 10, |v| {
        v["players"].as_array().unwrap().iter().any(|p| p["name"] == "PanelBotA" && p["op_level"] == 2)
    })
    .await;
    assert!(v["players"].is_array());
    let v = act(&mut c, &["PanelBotA"], "deop", json!({})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA", "PanelBotB"], "allowlist_add", json!({})).await;
    assert!(ok(&v));
    let (_, l) = c.get("/instances/m/lists/allowlist").await;
    assert!(l["entries"].as_array().unwrap().iter().any(|e| e["name"] == "PanelBotB"), "{l}");
    let v = act(&mut c, &["PanelBotA", "PanelBotB"], "allowlist_remove", json!({})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA"], "kill", json!({})).await;
    assert!(ok(&v));
    let d = details(&mut c, "PanelBotA").await;
    assert!(d["health"].as_f64().unwrap() <= 0.0, "{}", d["health"]);

    // skins: per-player actions
    let (s, v) = c
        .raw(
            "POST",
            "/instances/m/skins/players/PanelBotB/upload?variant=classic",
            Some((b"not a png".to_vec(), "application/octet-stream")),
        )
        .await;
    assert_eq!(s, 422, "{v}");
    let (s, v) = c.post("/instances/m/skins/players/PanelBotB/set", json!({"source": "url", "value": "file:///etc/passwd"})).await;
    assert_eq!(s, 422, "{v}");
    let (s, v) = c.get("/instances/m/skins/face?url=http://127.0.0.1:1/texture/0123456789abcdef").await;
    assert_eq!(s, 400, "{v}");
    if std::env::var("MCRS_E2E_NETWORK").is_ok() {
        let (s, v) = c.post("/instances/m/skins/players/PanelBotB/set", json!({"source": "mojang", "value": "Notch"})).await;
        assert_eq!(s, 200, "{v}");
        let d = details(&mut c, "PanelBotB").await;
        let url = d["skin"]["url"].as_str().expect("skin url after set").to_string();
        assert!(url.contains("textures.minecraft.net"), "{url}");
        let face = reqwest::Client::new()
            .get(format!("{}/api/v1/instances/m/skins/face?url={}", c.base, url))
            .header("cookie", c.cookie.clone().unwrap())
            .send()
            .await
            .unwrap();
        assert_eq!(face.status(), 200);
        assert_eq!(face.headers()["content-type"], "image/png");
        let png = face.bytes().await.unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 8, "8x8 head");
        println!("Notch head rendered: {} bytes", png.len());
        let (s, v) = c.get("/instances/m/skins").await;
        assert_eq!(s, 200);
        assert!(v["skins"].as_array().unwrap().iter().any(|x| x["name"] == "PanelBotB" || x["provider"] == "mojang"), "{v}");
        let (s, v) = c.post("/instances/m/skins/players/PanelBotB/clear", json!({})).await;
        assert_eq!(s, 200, "{v}");
        let (s, v) = c.post("/instances/m/skins/players/PanelBotB/reset", json!({})).await;
        assert_eq!(s, 200, "{v}");
    } else {
        let (s, v) = c.post("/instances/m/skins/players/PanelBotB/clear", json!({})).await;
        assert_eq!(s, 200, "clear (empty provider) needs no network: {v}");
        let (s, v) = c.post("/instances/m/skins/players/PanelBotB/reset", json!({})).await;
        assert_eq!(s, 200, "{v}");
    }

    // kick / bans (management protocol)
    let v = act(&mut c, &["PanelBotB"], "ban", json!({"reason": "e2e"})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotB"], "pardon", json!({})).await;
    assert!(ok(&v));
    let v = act(&mut c, &["PanelBotA"], "kick", json!({"message": "bye from e2e"})).await;
    assert!(ok(&v));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(a.disconnected().is_some(), "PanelBotA was kicked");
    assert!(a.saw("hello from the panel"), "whisper delivered: {:?}", a.messages.lock().unwrap());

    // audit: one entry per player action
    let (_, audit) = c.get("/audit?action=player.&limit=200").await;
    let n = audit.as_array().map(|a| a.len()).or_else(|| audit["entries"].as_array().map(|a| a.len())).unwrap_or(0);
    assert!(n >= 25, "audit entries for player actions: {n} {audit}");
    drop(a);
    drop(b);

    // ---- stopped: offline players + skins via mcrs.toml ----------------------------------------
    let (s, v) = c.post("/instances/m/stop", json!({})).await;
    assert_eq!(s, 200, "{v}");
    wait_for(&mut c, "/instances/m", 60, |v| v["status"] == "stopped").await;
    let (s, v) = c.get("/instances/m/players/offline").await;
    assert_eq!(s, 200, "{v}");
    let off = v["players"].as_array().unwrap();
    assert!(off.iter().any(|p| p["name"] == "PanelBotA"), "{v}");
    let uuid = off.iter().find(|p| p["name"] == "PanelBotA").unwrap()["uuid"].as_str().unwrap().to_string();
    let (s, v) = c.get(&format!("/instances/m/players/offline/{uuid}")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["game_mode"], "creative");
    let (s, v) = c.post("/instances/m/skins/enabled", json!({"enabled": false})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["source"], "file");
    let text = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap();
    assert!(text.starts_with("# my engine settings\n[limits]\nview-distance-cap = 16 # keep\n"), "{text}");
    let cfg = mc_skins::SkinsConfig::from_toml_document(&text).unwrap();
    assert_eq!(cfg.enabled, mc_skins::config::Enabled::Off);
    assert_eq!(cfg.providers.mineskin.api_key, "panel-e2e-key", "secret kept across file rewrites");
    let (_, v) = c.get("/instances/m/skins").await;
    assert_eq!(v["source"], "file");
    assert_eq!(v["config"]["enabled"], false);
    assert_eq!(v["config"]["providers"]["mineskin"]["api_key"], "********");
    let (s, _) = c.post("/instances/m/skins/players/PanelBotA/reset", json!({})).await;
    assert_eq!(s, 409, "per-player skin changes need the running server");
}
