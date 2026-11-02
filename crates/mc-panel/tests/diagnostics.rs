//! Logs & diagnostics over HTTP: the diagnostic bundle (admin only, audited, a valid zip with no
//! secret markers), raw log download, live tail by offset and the level/text filters.

mod common;

use std::io::Read;

use common::*;
use serde_json::json;

const MGMT: &str = "HTTPMARK-mgmt-secret-Zq8rT2vLx9KpW4nB";
const RCON: &str = "HTTPMARK-rcon-pass";
const MSK: &str = "HTTPMARK_mineskin_api_key_0011";

async fn fetch(c: &Client, path: &str) -> (u16, Vec<u8>, String) {
    let mut r = reqwest::Client::new().get(format!("{}/api/v1{path}", c.base));
    if let Some(ck) = &c.cookie {
        r = r.header("cookie", ck);
    }
    let resp = r.send().await.unwrap();
    let status = resp.status().as_u16();
    let cd = resp.headers().get("content-disposition").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    (status, resp.bytes().await.unwrap().to_vec(), cd)
}

#[tokio::test]
async fn bundle_download_tail_and_rbac() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    let jar = p.dir.path().join("fake-server.jar");
    std::fs::write(&jar, b"PK\x03\x04 not really a jar").unwrap();
    let (s, v) = o.post("/instances", json!({"name": "diag", "id": "diag", "kind": "rust", "binary": "/nonexistent/mcrs", "vanilla_jar": jar, "accept_eula": true, "server_port": 25943, "online_mode": false})).await;
    assert_eq!(s, 200, "{v}");
    let dir = p.dir.path().join("instances/diag");
    let props = std::fs::read_to_string(dir.join("server.properties")).unwrap_or_default();
    std::fs::write(dir.join("server.properties"), format!("{props}management-server-secret={MGMT}\nrcon.password={RCON}\n")).unwrap();
    std::fs::write(dir.join("mcrs.toml"), format!("[skins.providers.mineskin]\napi_key = \"{MSK}\"\n")).unwrap();
    std::fs::create_dir_all(dir.join("logs")).unwrap();
    std::fs::create_dir_all(dir.join("crash-reports")).unwrap();
    std::fs::write(
        dir.join("logs/latest.log"),
        format!("[10:00:00] [Server thread/INFO]: Starting minecraft server version 26.3\n[10:00:01] [Server thread/DEBUG]: dbg\n[10:05:00] [mcrs-net/WARN]: leaked {MGMT}\n[10:06:00] [Server thread/ERROR]: Encountered an unexpected exception\nmcrs panic: boom\n"),
    )
    .unwrap();
    std::fs::write(dir.join("logs/debug.log"), format!("[2026-11-02 10:00:00.001] [Server thread/DEBUG] [mc_server::x]: {RCON}\n"))
        .unwrap();
    std::fs::write(
        dir.join("crash-reports/crash-2026-11-02_10.06.00-server.txt"),
        "---- Minecraft Crash Report ----\nDescription: Exception in server tick loop\n\nmcrs panic: boom\n",
    )
    .unwrap();

    // filters on the existing viewer endpoint
    let (s, v) = o.get("/instances/diag/logs/file?source=server&name=latest.log&level=warn").await;
    assert_eq!(s, 200, "{v}");
    let lines: Vec<String> = v["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
    assert_eq!(lines.len(), 3, "WARN + ERROR + its continuation line: {lines:?}");
    let (_, v) = o.get("/instances/diag/logs/file?source=server&name=latest.log&from=10:04&to=10:05:59").await;
    assert_eq!(v["lines"].as_array().unwrap().len(), 1, "{v}");
    let (_, v) = o.get("/instances/diag/logs/file?source=server&name=latest.log&q=STARTING").await;
    assert_eq!(v["lines"].as_array().unwrap().len(), 1);
    // live tail: offset → only new complete lines
    let (_, v) = o.get("/instances/diag/logs/file?source=server&name=latest.log&offset=0").await;
    let off = v["next_offset"].as_u64().unwrap();
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("logs/latest.log")).unwrap();
        f.write_all(b"[10:07:00] [Server thread/INFO]: new line\n[10:07:01] [Server thread/INFO]: partial").unwrap();
    }
    let (_, v) = o.get(&format!("/instances/diag/logs/file?source=server&name=latest.log&offset={off}")).await;
    assert_eq!(v["lines"], json!(["[10:07:00] [Server thread/INFO]: new line"]), "{v}");
    let (_, v) = o.get("/instances/diag/logs/file?source=server&name=latest.log&offset=999999999").await;
    assert_eq!(v["reset"], true, "rotation detected");
    let (s, _) = o.get("/instances/diag/logs/file?source=server&name=latest.log&level=loud").await;
    assert_eq!(s, 400);

    // raw download
    let (s, body, cd) = fetch(&o, "/instances/diag/logs/download?source=server&name=debug.log").await;
    assert_eq!(s, 200);
    assert!(cd.starts_with("attachment;") && cd.contains("diag-debug.log"), "{cd}");
    assert!(String::from_utf8_lossy(&body).contains("[mc_server::x]"));
    let (s, _, _) = fetch(&o, "/instances/diag/logs/download?source=server&name=../server.properties").await;
    assert_eq!(s, 400, "path traversal");

    // bundle: viewer/operator are refused, admin+ gets a zip without any secret marker
    for (name, role) in [("vic", "viewer"), ("olly", "operator")] {
        let (s, v) = o.post("/users", json!({"username": name, "password": "long-enough-password", "role": role})).await;
        assert_eq!(s, 200, "{v}");
        let (s, _) = o.req("PUT", &format!("/users/{}/access", v["id"]), Some(json!({"diag": role}))).await;
        assert_eq!(s, 200);
        let mut c = Client::new(&p.base);
        assert_eq!(c.login(name, "long-enough-password").await.0, 200);
        let (s, _, _) = fetch(&c, "/instances/diag/diagnostics/bundle").await;
        assert_eq!(s, 403, "{role} must not download the bundle");
    }
    let (s, body, cd) = fetch(&o, "/instances/diag/diagnostics/bundle").await;
    assert_eq!(s, 200, "{}", String::from_utf8_lossy(&body));
    assert!(cd.contains("mcrs-diagnostics-diag-") && cd.ends_with(".zip\""), "{cd}");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&body)).expect("valid zip");
    let mut all = String::new();
    let mut names = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        names.push(f.name().unwrap().to_string());
        f.read_to_string(&mut all).unwrap();
    }
    for want in [
        "README.txt",
        "info.json",
        "config/server.properties",
        "config/mcrs.toml",
        "logs/latest.log",
        "logs/debug.log",
        "crash-reports/crash-2026-11-02_10.06.00-server.txt",
        "MANIFEST.txt",
    ] {
        assert!(names.iter().any(|n| n == want), "missing {want}: {names:?}");
    }
    assert!(!all.contains("HTTPMARK"), "secret marker leaked into the bundle");
    assert!(all.contains("management-server-secret=<redacted>") && all.contains("\"commit\""));
    let n: i64 = p
        .app
        .db
        .with(|c| c.query_row("SELECT COUNT(*) FROM audit WHERE action='instance.diagnostics_bundle' AND success=1", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 1, "audited");
}
