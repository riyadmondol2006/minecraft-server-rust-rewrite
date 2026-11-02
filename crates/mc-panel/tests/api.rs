//! HTTP-level security and behaviour tests against an in-process panel (no Minecraft server).

mod common;

use common::*;
use serde_json::json;

#[tokio::test]
async fn setup_requires_token_and_runs_once() {
    let p = start_panel().await;
    let mut c = Client::new(&p.base);
    let (s, v) = c.get("/setup").await;
    assert_eq!(s, 200);
    assert_eq!(v["needed"], true);
    let (s, _) = c.post("/setup", json!({"setup_token": "wrong", "username": "x1", "password": "long-enough-pw"})).await;
    assert_eq!(s, 403);
    let _owner = owner(&p).await;
    let (s, _) = c.post("/setup", json!({"setup_token": "test-setup-token-123456", "username": "x2", "password": "long-enough-pw"})).await;
    assert_eq!(s, 409, "setup must not run twice");
}

#[tokio::test]
async fn csrf_and_origin_enforced() {
    let p = start_panel().await;
    let mut c = owner(&p).await;
    let (s, _) = c.get("/auth/me").await;
    assert_eq!(s, 200);
    // Missing CSRF header on a mutation.
    let mut no_csrf = c.clone();
    no_csrf.csrf = None;
    let (s, v) = no_csrf.post("/webhooks", json!({"url": "https://example.com/x"})).await;
    assert_eq!(s, 403);
    assert_eq!(v["error"], "csrf");
    // Cross-origin request with a valid token.
    let mut evil = c.clone();
    evil.origin = Some("https://evil.example".into());
    let (s, _) = evil.post("/webhooks", json!({"url": "https://example.com/x"})).await;
    assert_eq!(s, 403);
    // Same request, proper headers.
    let (s, v) = c.post("/webhooks", json!({"url": "https://example.com/x", "kind": "generic"})).await;
    assert_eq!(s, 200, "{v}");
    // Unauthenticated access.
    let (s, _) = Client::new(&p.base).get("/instances").await;
    assert_eq!(s, 401);
}

#[tokio::test]
async fn login_lockout_and_logout() {
    let p = start_panel().await;
    let _ = owner(&p).await;
    let mut c = Client::new(&p.base);
    for _ in 0..5 {
        let (s, _) = c.login("owner", "wrong-password").await;
        assert_eq!(s, 401);
    }
    let (s, v) = c.login("owner", OWNER_PW).await;
    assert_eq!(s, 429, "account must be locked: {v}");
    assert_eq!(v["error"], "locked");
    // Audit records the failures.
    let n: i64 =
        p.app.db.with(|c| c.query_row("SELECT COUNT(*) FROM audit WHERE action='auth.login' AND success=0", [], |r| r.get(0))).unwrap();
    assert!(n >= 5);
}

#[tokio::test]
async fn totp_two_step_login() {
    let p = start_panel().await;
    let mut c = owner(&p).await;
    let (s, v) = c.post("/account/2fa/setup", json!({"password": OWNER_PW})).await;
    assert_eq!(s, 200, "{v}");
    let secret = v["secret"].as_str().unwrap().to_string();
    assert!(v["qr_svg"].as_str().unwrap().contains("<svg"));
    let now = mc_panel::db::now() as u64;
    let code = mc_panel::auth::totp_generate(&secret, now).unwrap();
    let (s, v) = c.post("/account/2fa/enable", json!({"code": code})).await;
    assert_eq!(s, 200, "{v}");
    let recovery: Vec<String> = serde_json::from_value(v["recovery_codes"].clone()).unwrap();
    assert_eq!(recovery.len(), 10);

    let mut c2 = Client::new(&p.base);
    let (s, v) = c2.login("owner", OWNER_PW).await;
    assert_eq!(s, 200);
    assert_eq!(v["mfa_required"], true);
    // A half-logged-in session cannot use the API.
    let (s, v) = c2.get("/instances").await;
    assert_eq!(s, 401);
    assert_eq!(v["error"], "mfa_required");
    // Same TOTP step was consumed by enable → replay rejected; a recovery code works once.
    let (s, _) = c2.post("/auth/2fa", json!({"code": code})).await;
    assert_eq!(s, 401);
    let (s, v) = c2.post("/auth/2fa", json!({"recovery_code": recovery[0]})).await;
    assert_eq!(s, 200, "{v}");
    c2.csrf = v["csrf"].as_str().map(str::to_string);
    let (s, _) = c2.get("/instances").await;
    assert_eq!(s, 200);
    let mut c3 = Client::new(&p.base);
    c3.login("owner", OWNER_PW).await;
    let (s, _) = c3.post("/auth/2fa", json!({"recovery_code": recovery[0]})).await;
    assert_eq!(s, 401, "recovery codes are single-use");
}

#[tokio::test]
async fn rbac_per_instance() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    java_instance(&p, &mut o, "alpha").await;
    java_instance(&p, &mut o, "beta").await;
    let (s, v) = o.post("/users", json!({"username": "olly", "password": "operator-password", "role": "operator"})).await;
    assert_eq!(s, 200, "{v}");
    let uid = v["id"].as_i64().unwrap();
    let (s, v) = o.post("/users", json!({"username": "vic", "password": "viewer-password1", "role": "viewer"})).await;
    assert_eq!(s, 200, "{v}");
    let vid = v["id"].as_i64().unwrap();
    // Grant: operator → alpha (operator); viewer → alpha (operator grant is capped to viewer).
    let (s, _) = o.req("PUT", &format!("/users/{uid}/access"), Some(json!({"alpha": "operator"}))).await;
    assert_eq!(s, 200);
    let (s, _) = o.req("PUT", &format!("/users/{vid}/access"), Some(json!({"alpha": "operator"}))).await;
    assert_eq!(s, 200);

    let mut op = Client::new(&p.base);
    op.login("olly", "operator-password").await;
    let (_, list) = op.get("/instances").await;
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["alpha"], "operators only see granted instances");
    let (s, _) = op.get("/instances/beta").await;
    assert_eq!(s, 404);
    // Operators may not edit settings or files (admin-level).
    let (s, _) = op.req("PUT", "/instances/alpha/properties", Some(json!({"changes": {"motd": "x"}}))).await;
    assert_eq!(s, 403);
    let (s, _) = op.get("/instances/alpha/files?path=").await;
    assert_eq!(s, 403);
    // …but can manage player lists (file mode while stopped).
    let (s, v) = op.post("/instances/alpha/lists/allowlist", json!({"name": "Notch"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["source"], "file");
    // Cannot create users or instances.
    let (s, _) = op.post("/users", json!({"username": "zed", "password": "zzzzzzzzzzzz", "role": "viewer"})).await;
    assert_eq!(s, 403);

    let mut vi = Client::new(&p.base);
    vi.login("vic", "viewer-password1").await;
    let (s, _) = vi.get("/instances/alpha").await;
    assert_eq!(s, 200);
    let (s, _) = vi.post("/instances/alpha/start", json!({})).await;
    assert_eq!(s, 403, "viewer grant capped by global role");
    let (s, _) = vi.post("/instances/alpha/lists/allowlist", json!({"name": "jeb_"})).await;
    assert_eq!(s, 403);
    // Admin cannot demote/delete the last owner; owner cannot delete self.
    let (s, _) = o.req("DELETE", "/users/1", None).await;
    assert_eq!(s, 409);
}

#[tokio::test]
async fn api_tokens_read_only() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    java_instance(&p, &mut o, "gamma").await;
    let (s, v) = o.post("/account/tokens", json!({"name": "ci", "read_only": true})).await;
    assert_eq!(s, 200);
    let mut t = Client::new(&p.base);
    t.bearer = Some(v["token"].as_str().unwrap().to_string());
    let (s, _) = t.get("/instances/gamma").await;
    assert_eq!(s, 200);
    let (s, v) = t.post("/instances/gamma/start", json!({})).await;
    assert_eq!(s, 403, "{v}");
    let (s, _) = t.post("/account/tokens", json!({"name": "escalate"})).await;
    assert_eq!(s, 403, "tokens cannot mint tokens");
    let mut bad = Client::new(&p.base);
    bad.bearer = Some("mcp_forged".into());
    assert_eq!(bad.get("/instances").await.0, 401);
}

#[tokio::test]
async fn file_api_is_confined() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    java_instance(&p, &mut o, "delta").await;
    let (s, _) = o.get("/instances/delta/files?path=../../").await;
    assert_eq!(s, 400);
    let (s, _) = o.get("/instances/delta/files/content?path=..%2F..%2Fpanel.db").await;
    assert_eq!(s, 400);
    // Symlink planted inside the instance pointing outside.
    let dir = p.app.instance("delta").unwrap().cfg.read().dir.clone();
    std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
    let (s, v) = o.get("/instances/delta/files/content?path=escape/hostname").await;
    assert_eq!(s, 400, "{v}");
    assert_eq!(v["error"], "invalid_path");
    // Normal write/read round trip.
    let (s, _) = o.req("PUT", "/instances/delta/files/content?path=notes.txt", Some(json!({"content": "hello"}))).await;
    assert_eq!(s, 200);
    let (s, v) = o.get("/instances/delta/files/content?path=notes.txt").await;
    assert_eq!(s, 200);
    assert_eq!(v["content"], "hello");
    // Cannot delete the root.
    let (s, _) = o.req("DELETE", "/instances/delta/files?path=/&recursive=true", None).await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn world_import_rejects_malicious_archives() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    java_instance(&p, &mut o, "eps").await;
    // zip-slip
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file("../../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
        use std::io::Write;
        z.write_all(b"pwned").unwrap();
        z.finish().unwrap();
    }
    let (s, v) = o.raw("POST", "/instances/eps/worlds/import?name=w1", Some((buf.into_inner(), "application/octet-stream"))).await;
    assert_eq!(s, 400, "{v}");
    assert!(v["message"].as_str().unwrap().contains("unsafe path"));
    assert!(!p.dir.path().join("evil.txt").exists());
    // Not an archive.
    let (s, _) = o.raw("POST", "/instances/eps/worlds/import?name=w2", Some((b"hello".to_vec(), "application/octet-stream"))).await;
    assert_eq!(s, 400);
    // Archive without level.dat.
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
    }
    let (s, v) = o.raw("POST", "/instances/eps/worlds/import?name=w3", Some((buf.into_inner(), "application/octet-stream"))).await;
    assert_eq!(s, 400, "{v}");
    // A world from the future is rejected.
    let mut data = mc_nbt::Compound::new();
    data.insert("DataVersion".into(), mc_nbt::Tag::Int(99999));
    let mut root = mc_nbt::Compound::new();
    root.insert("Data".into(), mc_nbt::Tag::Compound(data));
    let tmp = tempfile::tempdir().unwrap();
    mc_panel::world::write_nbt_file_gz(&tmp.path().join("level.dat"), &root).unwrap();
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file("future/level.dat", zip::write::SimpleFileOptions::default()).unwrap();
        use std::io::Write;
        z.write_all(&std::fs::read(tmp.path().join("level.dat")).unwrap()).unwrap();
        z.finish().unwrap();
    }
    let (s, v) = o.raw("POST", "/instances/eps/worlds/import?name=w4", Some((buf.into_inner(), "application/octet-stream"))).await;
    assert_eq!(s, 422, "{v}");
    assert!(v["message"].as_str().unwrap().contains("newer"));
    // Nothing was left behind in the instance directory.
    let dir = p.app.instance("eps").unwrap().cfg.read().dir.clone();
    let leftovers: Vec<_> =
        std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".panel-import")).collect();
    assert!(leftovers.is_empty());
}

#[tokio::test]
async fn properties_validation_and_world_creation() {
    let p = start_panel().await;
    let mut o = owner(&p).await;
    java_instance(&p, &mut o, "zeta").await;
    let (s, v) = o.post("/instances/zeta/properties/preview", json!({"changes": {"view-distance": "99", "motd": "ok"}})).await;
    assert_eq!(s, 200);
    assert!(v["errors"]["view-distance"].is_string());
    let (s, _) = o.req("PUT", "/instances/zeta/properties", Some(json!({"changes": {"view-distance": "99"}}))).await;
    assert_eq!(s, 422);
    let (s, v) = o.post("/instances/zeta/worlds", json!({"name": "hello-world", "seed": "Glacier", "level_type": "flat"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["seed_value"], "1772835215");
    let props = std::fs::read_to_string(p.app.instance("zeta").unwrap().cfg.read().dir.join("server.properties")).unwrap();
    assert!(props.contains("level-name=hello-world"));
    assert!(props.contains("level-type=minecraft\\:flat"));
    assert!(props.contains("level-seed=Glacier"));
    // Panel-managed management settings exist with a valid secret.
    let secret = props.lines().find_map(|l| l.strip_prefix("management-server-secret=")).unwrap();
    assert_eq!(secret.len(), 40);
    assert!(props.contains("management-server-tls-enabled=false"));
}

#[tokio::test]
async fn security_headers_present() {
    let p = start_panel().await;
    let r = reqwest::get(format!("{}/api/v1/health", p.base)).await.unwrap();
    let h = r.headers();
    assert!(h["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["cache-control"], "no-store");
    let r = reqwest::get(format!("{}/some/spa/route", p.base)).await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.text().await.unwrap().contains("<"));
}
