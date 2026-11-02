//! End-to-end test against the REAL official 26.3 server (`./server.jar`, Java 25).
//! Run: `cargo test -p mc-panel --test e2e_java -- --ignored --nocapture`
//! Uses game port 25664 and management port 25665 (panel agent range).

mod common;

use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value, json};

async fn wait_for(c: &mut Client, path: &str, secs: u64, mut pred: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let (_, v) = c.get(path).await;
        if pred(&v) {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting on {path}: {v}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Java 25 and the official server.jar at the repository root"]
async fn official_server_lifecycle() {
    let jar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar").canonicalize().expect("server.jar at repo root");
    let p = start_panel().await;
    let sampler = tokio::spawn(mc_panel::metrics::run_sampler(p.app.clone()));
    let mut c = owner(&p).await;

    let (s, v) = c
        .post(
            "/instances",
            json!({"name": "E2E Vanilla", "id": "e2e", "kind": "java", "server_jar": jar, "accept_eula": true,
                   "server_port": 25664, "rpc_port": 25665, "online_mode": false, "xms_mb": 512, "xmx_mb": 1536}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    // Faster TPS probe for the test.
    let (s, v) = c.req("PATCH", "/instances/e2e", Some(json!({"tps_probe_secs": 5}))).await;
    assert_eq!(s, 200, "{v}");

    let t0 = Instant::now();
    let (s, v) = c.post("/instances/e2e/start", json!({})).await;
    assert_eq!(s, 200, "{v}");
    let st = wait_for(&mut c, "/instances/e2e", 120, |v| v["status"] == "running" && v["rpc"] == "connected").await;
    println!("running + management connected after {:?} (pid {})", t0.elapsed(), st["pid"]);

    // Console captured the vanilla startup.
    let (_, lines) = c.get("/instances/e2e/console?limit=5000").await;
    let text: Vec<&str> = lines.as_array().unwrap().iter().filter_map(|l| l["text"].as_str()).collect();
    assert!(text.iter().any(|l| l.contains("Done (") && l.contains("For help")), "no Done line in console");

    // Console command round trip.
    let (s, _) = c.post("/instances/e2e/command", json!({"command": "say e2e-marker"})).await;
    assert_eq!(s, 200);
    wait_for(&mut c, "/instances/e2e/console?limit=50", 20, |v| {
        v.as_array().unwrap().iter().any(|l| l["text"].as_str().unwrap_or("").contains("[Server] e2e-marker"))
    })
    .await;

    // Management protocol: players, allowlist, operators, gamerules, live settings.
    let (s, v) = c.get("/instances/e2e/players").await;
    assert_eq!(s, 200, "{v}");
    assert!(v.as_array().unwrap().is_empty());
    let (s, v) = c.post("/instances/e2e/lists/allowlist", json!({"name": "Notch"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["source"], "live");
    assert!(v["entries"].as_array().unwrap().iter().any(|e| e["name"] == "Notch"));
    let (s, v) = c.post("/instances/e2e/lists/operators", json!({"name": "jeb_", "level": 2})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["entries"][0]["permissionLevel"], 2);
    let (s, v) = c.req("PUT", "/instances/e2e/gamerules", Some(json!({"key": "keep_inventory", "value": true}))).await;
    assert_eq!(s, 200, "{v}");
    let (_, v) = c.get("/instances/e2e/gamerules").await;
    assert!(v["source"].as_str().unwrap().starts_with("management"));
    let rules = v["rules"].as_array().unwrap();
    assert!(rules.len() >= 58, "vanilla 26.3 exposes 58 non-experimental rules, got {}", rules.len());
    assert!(rules.iter().any(|r| r["key"] == "minecraft:keep_inventory" && r["value"] == true));
    let (s, v) = c
        .req("PUT", "/instances/e2e/properties", Some(json!({"changes": {"max-players": "37", "motd": "e2e motd", "difficulty": "hard"}})))
        .await;
    assert_eq!(s, 200, "{v}");
    for k in ["max-players", "motd", "difficulty"] {
        assert_eq!(v["applied_live"][k]["ok"], true, "{k} not applied live: {v}");
    }
    assert_eq!(v["applied_live"]["difficulty"]["result"], "hard");

    // TPS/MSPT via the vanilla `tick query` probe.
    let v = wait_for(&mut c, "/instances/e2e", 60, |v| v["game"]["source"] == "tick query" && v["game"]["tps"].is_number()).await;
    println!("tick query: tps={} mspt={} p95={}", v["game"]["tps"], v["game"]["mspt_avg"], v["game"]["mspt_p95"]);
    // Process metrics from /proc.
    let v = wait_for(&mut c, "/instances/e2e", 30, |v| v["sample"]["rss_bytes"].is_number() && v["sample"]["cpu_pct"].is_number()).await;
    println!("process: rss={} cpu%={} threads={}", v["sample"]["rss_bytes"], v["sample"]["cpu_pct"], v["sample"]["threads"]);

    // Hot backup (save-off / save-all flush / save-on), verified.
    let (s, _) = c.post("/instances/e2e/backups", json!({"note": "e2e"})).await;
    assert_eq!(s, 202);
    let v = wait_for(&mut c, "/instances/e2e/backups", 120, |v| !v["backups"].as_array().unwrap().is_empty()).await;
    assert_eq!(v["backups"][0]["verified"], true, "{v}");
    let (_, lines) = c.get("/instances/e2e/console?limit=300").await;
    let text: Vec<&str> = lines.as_array().unwrap().iter().filter_map(|l| l["text"].as_str()).collect();
    for needle in ["Automatic saving is now disabled", "Saved the game", "Automatic saving is now enabled"] {
        assert!(text.iter().any(|l| l.contains(needle)), "missing `{needle}` in console");
    }

    // Graceful stop through the management protocol.
    let (s, v) = c.post("/instances/e2e/stop", json!({})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["result"], "stopped via management protocol");
    let v = wait_for(&mut c, "/instances/e2e", 30, |v| v["status"] == "stopped").await;
    assert_eq!(v["last_exit"]["code"], 0);
    assert_eq!(v["last_exit"]["crashed"], false);

    // Stopped: lists and gamerules come from files written by the server.
    let (_, v) = c.get("/instances/e2e/lists/allowlist").await;
    assert_eq!(v["source"], "file");
    assert!(v["entries"].as_array().unwrap().iter().any(|e| e["name"] == "Notch"));
    let (_, v) = c.get("/instances/e2e/gamerules").await;
    assert!(v["rules"].as_array().unwrap().iter().any(|r| r["key"] == "minecraft:keep_inventory" && r["value"] == true), "{v}");
    let (_, v) = c.get("/instances/e2e/worlds/world/validate?deep=true").await;
    assert_eq!(v["report"]["ok"], true, "{v}");
    assert_eq!(v["report"]["compatibility"], "same");
    println!("deep validation: {}", v["report"]["deep_validation"]);
    sampler.abort();
}
