//! Player management against the REAL official 26.3 server (`./server.jar`, Java 25): the
//! console-command path (validated commands + vanilla feedback) and `/data get entity` parsing,
//! with a protocol bot online. Skins must be reported as unsupported.
//! Run: `cargo test -p mc-panel --test e2e_java_players -- --ignored --nocapture`
//! Ports 25668 (game) / 25669 (management).

mod common;

use common::bot::Bot;
use common::*;
use serde_json::{Value, json};

const GAME: u16 = 25668;
const MGMT: u16 = 25669;

async fn act(c: &mut Client, players: &[&str], action: &str, params: Value) -> Value {
    let (s, v) =
        c.post("/instances/j/players/action", json!({"action": action, "players": players, "params": params, "confirm": true})).await;
    assert_eq!(s, 200, "{action}: {v}");
    println!("{action} {players:?} -> {}", v["results"]);
    v
}

fn confirmed(v: &Value) -> bool {
    v["results"].as_array().unwrap().iter().all(|r| r["ok"] == true && r["status"] == "confirmed")
}

async fn details(c: &mut Client) -> Value {
    let (s, v) = c.get("/instances/j/players/online/JavaBot").await;
    assert_eq!(s, 200, "{v}");
    assert!(v["error"].is_null(), "entity query failed: {v}");
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Java 25 and the official server.jar at the repository root"]
async fn official_server_player_management() {
    let jar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar").canonicalize().expect("server.jar at repo root");
    let p = start_panel().await;
    let mut c = owner(&p).await;
    let (s, v) = c
        .post(
            "/instances",
            json!({"name": "E2E Java players", "id": "j", "kind": "java", "server_jar": jar, "accept_eula": true,
            "server_port": GAME, "rpc_port": MGMT, "online_mode": false, "xms_mb": 512, "xmx_mb": 1536}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c.req("PATCH", "/instances/j", Some(json!({"tps_probe_secs": 0}))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c
        .req("PUT", "/instances/j/properties", Some(json!({"changes": {"white-list": "false", "level-type": "minecraft:flat", "view-distance": "4", "simulation-distance": "4", "spawn-protection": "0"}})))
        .await;
    assert_eq!(s, 200, "{v}");

    // Skins: honest "unsupported" for the official server.
    let (s, v) = c.get("/instances/j/skins").await;
    assert_eq!(s, 501, "{v}");
    assert_eq!(v["message"], "Built-in skin restoring is only available on the mcrs server");
    let (s, _) = c.post("/instances/j/skins/enabled", json!({"enabled": false})).await;
    assert_eq!(s, 501);

    let (s, v) = c.post("/instances/j/start", json!({})).await;
    assert_eq!(s, 200, "{v}");
    wait_for(&mut c, "/instances/j", 180, |v| v["status"] == "running" && v["rpc"] == "connected").await;
    let bot = tokio::task::spawn_blocking(|| Bot::join(GAME, "JavaBot")).await.unwrap();
    let v = wait_for(&mut c, "/instances/j/players/live", 30, |v| v["players"].as_array().is_some_and(|a| a.len() == 1)).await;
    assert_eq!(v["source"], "java");
    let row = &v["players"][0];
    println!("live row: {row}");
    assert!(row["error"].is_null(), "{row}");
    assert_eq!(row["name"], "JavaBot");
    assert_eq!(row["health"], 20.0);
    assert_eq!(row["food"], 20);
    assert_eq!(row["max_health"], 20.0);
    assert_eq!(row["game_mode"], "survival");
    assert_eq!(row["dimension"], "minecraft:overworld");
    assert!(row["pos"]["x"].is_number());
    assert!(row["ping_ms"].is_null(), "ping is not available on the official server");

    // Injection attempts are rejected before anything reaches the console.
    for bad in [
        json!({"action": "heal", "players": ["JavaBot\nstop"]}),
        json!({"action": "heal", "players": ["JavaBot stop"]}),
        json!({"action": "give", "players": ["JavaBot"], "params": {"item": "minecraft:stone 1\nstop"}}),
        json!({"action": "teleport", "players": ["JavaBot"], "params": {"x": 1, "y": "2\nstop", "z": 3}}),
        json!({"action": "message", "players": ["JavaBot"], "params": {"text": "hi\nstop"}}),
    ] {
        let (s, v) = c.post("/instances/j/players/action", bad.clone()).await;
        assert_eq!(s, 422, "{bad} -> {v}");
    }
    let v = act(&mut c, &["JavaBot"], "message", json!({"text": "kill @e"})).await;
    assert_eq!(v["results"][0]["ok"], false, "selectors refused for console messages");

    let v = act(&mut c, &["JavaBot"], "gamemode", json!({"mode": "creative"})).await;
    assert!(confirmed(&v));
    assert_eq!(details(&mut c).await["game_mode"], "creative");
    let v = act(&mut c, &["JavaBot"], "gamemode", json!({"mode": "survival"})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "give", json!({"item": "minecraft:diamond", "count": 5})).await;
    assert!(confirmed(&v));
    let d = details(&mut c).await;
    assert!(d["inventory"].as_array().unwrap().iter().any(|i| i["id"] == "minecraft:diamond" && i["count"] == 5), "{}", d["inventory"]);
    let v = act(&mut c, &["JavaBot"], "give", json!({"item": "minecraft:iron_helmet", "count": 1})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "teleport", json!({"x": 12.5, "y": 70, "z": -7.5, "yaw": 90, "pitch": 0})).await;
    assert!(confirmed(&v));
    let d = details(&mut c).await;
    assert_eq!(d["pos"]["x"], 12.5);
    assert_eq!(d["pos"]["z"], -7.5);
    let v = act(&mut c, &["JavaBot"], "teleport", json!({"mode": "spawn"})).await;
    assert!(confirmed(&v), "spawn read from level.dat");
    let v = act(&mut c, &["JavaBot"], "effect_give", json!({"effect": "minecraft:speed", "seconds": 120, "amplifier": 1})).await;
    assert!(confirmed(&v));
    let d = details(&mut c).await;
    assert!(d["effects"].as_array().unwrap().iter().any(|e| e["effect"] == "minecraft:speed" && e["amplifier"] == 1), "{}", d["effects"]);
    let v = act(&mut c, &["JavaBot"], "effect_clear", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "effect_clear", json!({})).await;
    assert_eq!(v["results"][0]["status"], "failed", "nothing to remove → vanilla error");
    let v = act(&mut c, &["JavaBot"], "heal", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "feed", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "xp", json!({"mode": "add", "amount": 7, "unit": "levels"})).await;
    assert!(confirmed(&v));
    assert_eq!(details(&mut c).await["xp_level"], 7);
    let v = act(&mut c, &["JavaBot"], "spawnpoint", json!({"x": 3, "y": 65, "z": 4})).await;
    assert!(confirmed(&v));
    assert_eq!(details(&mut c).await["spawn"]["x"], 3);
    let v = act(&mut c, &["JavaBot"], "message", json!({"text": "hello from the panel"})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "clear", json!({"item": "minecraft:diamond", "max_count": 2})).await;
    assert!(confirmed(&v));
    let d = details(&mut c).await;
    assert!(d["inventory"].as_array().unwrap().iter().any(|i| i["id"] == "minecraft:diamond" && i["count"] == 3));
    let v = act(&mut c, &["JavaBot"], "teleport", json!({"x": 0, "y": 100, "z": 0, "dimension": "minecraft:the_nether"})).await;
    assert!(confirmed(&v));
    assert_eq!(details(&mut c).await["dimension"], "minecraft:the_nether");
    let v = act(&mut c, &["JavaBot"], "op", json!({"level": 3})).await;
    assert!(confirmed(&v));
    let v = wait_for(&mut c, "/instances/j/players/live", 15, |v| v["players"][0]["op_level"] == 3).await;
    assert!(v["players"].is_array());
    let v = act(&mut c, &["JavaBot"], "deop", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "allowlist_add", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "allowlist_remove", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["JavaBot"], "kill", json!({})).await;
    assert!(confirmed(&v));
    let v = act(&mut c, &["Nobody_Here"], "heal", json!({})).await;
    assert_eq!(v["results"][0]["ok"], false);

    // The probe lines are hidden in the panel console but the actions are visible.
    let (_, lines) = c.get("/instances/j/console?limit=2000").await;
    let lines = lines.as_array().unwrap();
    assert!(lines.iter().any(|l| l["text"].as_str().unwrap_or("").contains("has the following entity data") && l["probe"] == true));
    assert!(lines.iter().any(|l| l["text"].as_str().unwrap_or("").starts_with("> effect give JavaBot minecraft:instant_health 1 10 true")));
    assert!(!lines.iter().any(|l| l["text"].as_str().unwrap_or("").contains("Unknown or incomplete command")), "every command was valid");

    let v = act(&mut c, &["JavaBot"], "kick", json!({"message": "bye"})).await;
    assert!(confirmed(&v));
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(bot.disconnected().is_some());
    assert!(bot.saw("hello from the panel"), "{:?}", bot.messages.lock().unwrap());
    drop(bot);

    let (s, v) = c.post("/instances/j/stop", json!({})).await;
    assert_eq!(s, 200, "{v}");
    wait_for(&mut c, "/instances/j", 60, |v| v["status"] == "stopped").await;
    let (s, v) = c.get("/instances/j/players/offline").await;
    assert_eq!(s, 200, "{v}");
    let row = v["players"].as_array().unwrap().iter().find(|p| p["name"] == "JavaBot").cloned().expect("JavaBot in players/data");
    let (s, d) = c.get(&format!("/instances/j/players/offline/{}", row["uuid"].as_str().unwrap())).await;
    assert_eq!(s, 200, "{d}");
    println!("offline JavaBot: game_mode={} dim={} xp={}", d["game_mode"], d["dimension"], d["xp_level"]);
    assert_eq!(d["read_only"], true);
    // (the bot was killed, so its items were dropped; the record itself must parse)
    assert!(d["data_version"].is_number() && d["pos"].is_object() && d["dimension"].is_string(), "{d}");
}
