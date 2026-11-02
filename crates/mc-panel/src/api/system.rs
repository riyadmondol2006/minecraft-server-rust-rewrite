//! Users, audit log, alerts, webhooks, panel settings, host info, benchmarks and metadata.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Actor, ApiResult, bad, conflict, effective, forbidden, internal, not_found};
use crate::app::App;
use crate::auth;
use crate::db::now;
use crate::rbac::{self, PanelPerm, Role};

// ---------------------------------------------------------------------------------------------
// Users

fn user_json(app: &App, u: &auth::User) -> Value {
    let access: Vec<Value> = app
        .db
        .with(|c| {
            let mut st = c.prepare("SELECT instance_id, role FROM instance_access WHERE user_id=?1 ORDER BY instance_id")?;
            let v = st
                .query_map([u.id], |r| Ok(json!({"instance_id": r.get::<_, String>(0)?, "role": r.get::<_, String>(1)?})))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap_or_default();
    let (locked_until, last_seen): (i64, Option<i64>) = app
        .db
        .with(|c| {
            c.query_row("SELECT locked_until, (SELECT MAX(last_seen) FROM sessions WHERE user_id=?1) FROM users WHERE id=?1", [u.id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
        })
        .unwrap_or((0, None));
    json!({"id": u.id, "username": u.username, "role": u.role, "totp_enabled": u.totp_enabled, "disabled": u.disabled,
           "created_at": u.created_at, "locked_until": if locked_until > now() { json!(locked_until) } else { Value::Null },
           "last_seen": last_seen, "access": access})
}

pub async fn users(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::ManageUsers)?;
    let list: Vec<auth::User> = app.db.with(|c| {
        let mut st = c.prepare("SELECT * FROM users ORDER BY id")?;
        let v = st.query_map([], auth::row_to_user)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    })?;
    Ok(Json(json!(list.iter().map(|u| user_json(&app, u)).collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct NewUser {
    username: String,
    password: String,
    role: Role,
}

pub async fn create_user(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<NewUser>) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::ManageUsers)?;
    if !rbac::can_manage_user(actor.user.role, b.role) {
        return Err(forbidden("you cannot create a user with that role"));
    }
    let db = app.db.clone();
    let (u, p, r) = (b.username.clone(), b.password.clone(), b.role);
    let res = tokio::task::spawn_blocking(move || auth::create_user(&db, &u, &p, r)).await.map_err(internal)?;
    let ok = res.is_ok();
    actor.audit(&app, "user.create", None, &b.username, json!({"role": b.role}), ok);
    let id = res.map_err(|e| {
        let m = e.to_string();
        if m.contains("UNIQUE") { conflict("username already exists") } else { bad(m) }
    })?;
    let u = auth::get_user(&app.db, id).ok_or_else(|| internal("user vanished"))?;
    Ok(Json(user_json(&app, &u)))
}

#[derive(Deserialize)]
pub struct UpdateUser {
    role: Option<Role>,
    disabled: Option<bool>,
    password: Option<String>,
    unlock: Option<bool>,
}

fn target_user(app: &App, actor: &Actor, uid: i64) -> ApiResult<auth::User> {
    actor.require_panel(PanelPerm::ManageUsers)?;
    let u = auth::get_user(&app.db, uid).ok_or_else(|| not_found("no such user"))?;
    if !rbac::can_manage_user(actor.user.role, u.role) && u.id != actor.user.id {
        return Err(forbidden("you cannot manage this user"));
    }
    Ok(u)
}

fn owner_count(app: &App) -> i64 {
    app.db.with(|c| c.query_row("SELECT COUNT(*) FROM users WHERE role='owner' AND disabled=0", [], |r| r.get(0))).unwrap_or(0)
}

pub async fn update_user(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(uid): Path<i64>,
    Json(b): Json<UpdateUser>,
) -> ApiResult<Json<Value>> {
    let u = target_user(&app, &actor, uid)?;
    if let Some(role) = b.role {
        if !rbac::can_manage_user(actor.user.role, role) || !rbac::can_manage_user(actor.user.role, u.role) {
            return Err(forbidden("you cannot assign that role"));
        }
        if u.role == Role::Owner && role != Role::Owner && owner_count(&app) <= 1 {
            return Err(conflict("the last owner cannot be demoted"));
        }
        app.db.with(|c| c.execute("UPDATE users SET role=?2 WHERE id=?1", params![uid, role.as_str()]))?;
    }
    if let Some(d) = b.disabled {
        if uid == actor.user.id && d {
            return Err(conflict("you cannot disable yourself"));
        }
        if d && u.role == Role::Owner && owner_count(&app) <= 1 {
            return Err(conflict("the last owner cannot be disabled"));
        }
        app.db.with(|c| c.execute("UPDATE users SET disabled=?2 WHERE id=?1", params![uid, d as i64]))?;
        if d {
            auth::delete_user_sessions(&app.db, uid, None);
        }
    }
    if let Some(pw) = &b.password {
        if !rbac::can_manage_user(actor.user.role, u.role) {
            return Err(forbidden("you cannot reset this password"));
        }
        auth::validate_password(pw).map_err(bad)?;
        let pw2 = pw.clone();
        let h = tokio::task::spawn_blocking(move || auth::hash_password(&pw2)).await.map_err(internal)?.map_err(internal)?;
        app.db.with(|c| c.execute("UPDATE users SET password_hash=?2, password_changed_at=?3 WHERE id=?1", params![uid, h, now()]))?;
        auth::delete_user_sessions(&app.db, uid, None);
    }
    if b.unlock == Some(true) {
        app.db.with(|c| c.execute("UPDATE users SET locked_until=0, failed_logins=0 WHERE id=?1", [uid]))?;
    }
    actor.audit(
        &app,
        "user.update",
        None,
        &u.username,
        json!({"role": b.role, "disabled": b.disabled, "password_reset": b.password.is_some(), "unlock": b.unlock}),
        true,
    );
    let u = auth::get_user(&app.db, uid).ok_or_else(|| not_found("no such user"))?;
    Ok(Json(user_json(&app, &u)))
}

pub async fn delete_user(State(app): State<Arc<App>>, actor: Actor, Path(uid): Path<i64>) -> ApiResult<Json<Value>> {
    let u = target_user(&app, &actor, uid)?;
    if uid == actor.user.id {
        return Err(conflict("you cannot delete yourself"));
    }
    if u.role == Role::Owner && owner_count(&app) <= 1 {
        return Err(conflict("the last owner cannot be deleted"));
    }
    app.db.with(|c| c.execute("DELETE FROM users WHERE id=?1", [uid]))?;
    actor.audit(&app, "user.delete", None, &u.username, json!({}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn set_access(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(uid): Path<i64>,
    Json(b): Json<HashMap<String, Option<Role>>>,
) -> ApiResult<Json<Value>> {
    let u = target_user(&app, &actor, uid)?;
    for (inst, role) in &b {
        if app.instance(inst).is_none() {
            return Err(bad(format!("no such instance {inst}")));
        }
        match role {
            Some(r) => {
                if *r > Role::Operator {
                    return Err(bad("per-instance roles are viewer or operator (admins see every instance)"));
                }
                app.db.with(|c| {
                    c.execute("INSERT INTO instance_access(user_id,instance_id,role) VALUES(?1,?2,?3) ON CONFLICT(user_id,instance_id) DO UPDATE SET role=excluded.role", params![uid, inst, r.as_str()])
                })?;
            }
            None => {
                app.db.with(|c| c.execute("DELETE FROM instance_access WHERE user_id=?1 AND instance_id=?2", params![uid, inst]))?;
            }
        }
    }
    actor.audit(&app, "user.access", None, &u.username, json!(b), true);
    let u = auth::get_user(&app.db, uid).ok_or_else(|| not_found("no such user"))?;
    Ok(Json(user_json(&app, &u)))
}

pub async fn reset_2fa(State(app): State<Arc<App>>, actor: Actor, Path(uid): Path<i64>) -> ApiResult<Json<Value>> {
    let u = target_user(&app, &actor, uid)?;
    if !rbac::can_manage_user(actor.user.role, u.role) {
        return Err(forbidden("you cannot reset this user's 2FA"));
    }
    app.db.with(|c| c.execute("UPDATE users SET totp_secret=NULL, totp_enabled=0, recovery_codes='[]' WHERE id=?1", [uid]))?;
    auth::delete_user_sessions(&app.db, uid, None);
    actor.audit(&app, "user.reset_2fa", None, &u.username, json!({}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn revoke_user_sessions(State(app): State<Arc<App>>, actor: Actor, Path(uid): Path<i64>) -> ApiResult<Json<Value>> {
    let u = target_user(&app, &actor, uid)?;
    auth::delete_user_sessions(&app.db, uid, if uid == actor.user.id { actor.session_hash.as_deref() } else { None });
    actor.audit(&app, "user.revoke_sessions", None, &u.username, json!({}), true);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------------------------
// Audit

#[derive(Deserialize)]
pub struct AuditQuery {
    limit: Option<i64>,
    before: Option<i64>,
    user: Option<String>,
    action: Option<String>,
    instance: Option<String>,
}

pub async fn audit(State(app): State<Arc<App>>, actor: Actor, Query(q): Query<AuditQuery>) -> ApiResult<Json<Value>> {
    // Admins see everything; others see their own actions only.
    let restrict = (!rbac::panel_allows(actor.user.role, PanelPerm::ViewAudit)).then_some(actor.user.id);
    let entries = crate::audit::query(
        &app,
        &crate::audit::Query {
            limit: q.limit.unwrap_or(100),
            before_id: q.before,
            user: q.user,
            action: q.action,
            instance: q.instance,
            restrict_user_id: restrict,
        },
    );
    Ok(Json(json!(entries)))
}

// ---------------------------------------------------------------------------------------------
// Alerts

#[derive(Deserialize)]
pub struct AlertQuery {
    instance: Option<String>,
    unacked: Option<bool>,
    limit: Option<i64>,
}

fn visible_instances(app: &App, actor: &Actor) -> Vec<String> {
    app.instances.read().keys().filter(|id| effective(app, actor, id).is_some()).cloned().collect()
}

pub async fn alerts(State(app): State<Arc<App>>, actor: Actor, Query(q): Query<AlertQuery>) -> ApiResult<Json<Value>> {
    let vis = visible_instances(&app, &actor);
    let admin = actor.user.role >= Role::Admin;
    let rows: Vec<Value> = app.db.with(|c| {
        let mut st = c.prepare(
            "SELECT id,ts,instance_id,kind,severity,message,acknowledged FROM alerts WHERE (?1 IS NULL OR instance_id=?1) AND (?2 = 0 OR acknowledged=0) ORDER BY id DESC LIMIT ?3",
        )?;
        let v = st
            .query_map(params![q.instance, q.unacked.unwrap_or(false) as i64, q.limit.unwrap_or(200).clamp(1, 2000)], |r| {
                Ok(json!({"id": r.get::<_, i64>(0)?, "ts": r.get::<_, i64>(1)?, "instance": r.get::<_, Option<String>>(2)?,
                    "kind": r.get::<_, String>(3)?, "severity": r.get::<_, String>(4)?, "message": r.get::<_, String>(5)?,
                    "acknowledged": r.get::<_, i64>(6)? != 0}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    })?;
    let rows: Vec<Value> = rows.into_iter().filter(|a| a["instance"].as_str().map_or(admin, |i| vis.iter().any(|v| v == i))).collect();
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
pub struct AckBody {
    ids: Option<Vec<i64>>,
    all: Option<bool>,
}

pub async fn ack_alerts(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<AckBody>) -> ApiResult<Json<Value>> {
    let vis = visible_instances(&app, &actor);
    let admin = actor.user.role >= Role::Admin;
    let n = app.db.with(|c| {
        let mut n = 0;
        let ids: Vec<i64> = if b.all == Some(true) {
            let mut st = c.prepare("SELECT id, instance_id FROM alerts WHERE acknowledged=0")?;
            let v =
                st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            v.into_iter().filter(|(_, i)| i.as_ref().map_or(admin, |i| vis.contains(i))).map(|x| x.0).collect()
        } else {
            b.ids.clone().unwrap_or_default()
        };
        for id in ids.iter().take(10_000) {
            let inst: Option<Option<String>> = c.query_row("SELECT instance_id FROM alerts WHERE id=?1", [id], |r| r.get(0)).optional()?;
            if let Some(i) = inst
                && i.as_ref().map_or(admin, |i| vis.contains(i))
            {
                n += c.execute("UPDATE alerts SET acknowledged=1 WHERE id=?1", [id])?;
            }
        }
        Ok(n)
    })?;
    actor.audit(&app, "alerts.ack", None, "", json!({"count": n}), true);
    Ok(Json(json!({"acknowledged": n})))
}

// ---------------------------------------------------------------------------------------------
// Webhooks

fn validate_webhook(url: &str, kind: &str, events: &[String]) -> ApiResult<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 {
        return Err(bad("url must be an http(s) URL"));
    }
    if kind != "discord" && kind != "generic" {
        return Err(bad("kind must be discord or generic"));
    }
    for e in events {
        if e != "*" && !crate::alerts::ALERT_KINDS.contains(&e.as_str()) {
            return Err(bad(format!("unknown event {e}")));
        }
    }
    Ok(())
}

fn redact_url(u: &str) -> String {
    // Discord webhook URLs embed a secret token; only show the host part.
    match u.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://{}/…", rest.split('/').next().unwrap_or("")),
        None => "…".into(),
    }
}

pub async fn webhooks(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::PanelSettings)?;
    let v: Vec<Value> = app.db.with(|c| {
        let mut st = c.prepare("SELECT id,name,url,kind,events,enabled,last_status FROM webhooks ORDER BY id")?;
        let v = st
            .query_map([], |r| {
                Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "url": redact_url(&r.get::<_, String>(2)?),
                    "kind": r.get::<_, String>(3)?, "events": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!([])),
                    "enabled": r.get::<_, i64>(5)? != 0, "last_status": r.get::<_, Option<String>>(6)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    })?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
pub struct WebhookBody {
    name: Option<String>,
    url: Option<String>,
    kind: Option<String>,
    events: Option<Vec<String>>,
    enabled: Option<bool>,
}

pub async fn create_webhook(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<WebhookBody>) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::PanelSettings)?;
    let url = b.url.clone().ok_or_else(|| bad("url is required"))?;
    let kind = b.kind.clone().unwrap_or_else(|| "generic".into());
    let events = b.events.clone().unwrap_or_else(|| vec!["*".into()]);
    validate_webhook(&url, &kind, &events)?;
    let name = b.name.clone().unwrap_or_else(|| kind.clone());
    let id = app.db.with(|c| {
        c.execute(
            "INSERT INTO webhooks(name,url,kind,events,enabled) VALUES(?1,?2,?3,?4,?5)",
            params![name, url, kind, json!(events).to_string(), b.enabled.unwrap_or(true) as i64],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    actor.audit(&app, "webhook.create", None, &name, json!({"kind": kind, "events": events}), true);
    Ok(Json(json!({"id": id})))
}

pub async fn update_webhook(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(wid): Path<i64>,
    Json(b): Json<WebhookBody>,
) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::PanelSettings)?;
    let (url, kind, events): (String, String, String) = app
        .db
        .with(|c| {
            c.query_row("SELECT url,kind,events FROM webhooks WHERE id=?1", [wid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()
        })?
        .ok_or_else(|| not_found("no such webhook"))?;
    let url = b.url.clone().unwrap_or(url);
    let kind = b.kind.clone().unwrap_or(kind);
    let events = b.events.clone().unwrap_or_else(|| serde_json::from_str(&events).unwrap_or_default());
    validate_webhook(&url, &kind, &events)?;
    app.db.with(|c| {
        c.execute(
            "UPDATE webhooks SET url=?2, kind=?3, events=?4, name=COALESCE(?5,name), enabled=COALESCE(?6,enabled) WHERE id=?1",
            params![wid, url, kind, json!(events).to_string(), b.name, b.enabled.map(|e| e as i64)],
        )
    })?;
    actor.audit(&app, "webhook.update", None, &wid.to_string(), json!({"kind": kind, "events": events, "enabled": b.enabled}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_webhook(State(app): State<Arc<App>>, actor: Actor, Path(wid): Path<i64>) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::PanelSettings)?;
    let n = app.db.with(|c| c.execute("DELETE FROM webhooks WHERE id=?1", [wid]))?;
    actor.audit(&app, "webhook.delete", None, &wid.to_string(), json!({}), n > 0);
    Ok(Json(json!({"ok": n > 0})))
}

pub async fn test_webhook(State(app): State<Arc<App>>, actor: Actor, Path(wid): Path<i64>) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::PanelSettings)?;
    let (url, kind): (String, String) = app
        .db
        .with(|c| c.query_row("SELECT url,kind FROM webhooks WHERE id=?1", [wid], |r| Ok((r.get(0)?, r.get(1)?))).optional())?
        .ok_or_else(|| not_found("no such webhook"))?;
    let p = json!({"id": 0, "ts": now(), "instance": null, "kind": "test", "severity": "info", "message": format!("Test notification from mcrs-panel (sent by {})", actor.user.username)});
    let status = crate::alerts::send_webhook(&app.http, &url, &kind, &p).await;
    app.db.with(|c| c.execute("UPDATE webhooks SET last_status=?2 WHERE id=?1", params![wid, status]))?;
    actor.audit(&app, "webhook.test", None, &wid.to_string(), json!({"status": status}), !status.starts_with("error"));
    Ok(Json(json!({"status": status})))
}

// ---------------------------------------------------------------------------------------------
// Panel settings

const SETTINGS: &[&str] = &["require_2fa"];

pub async fn panel_settings(State(app): State<Arc<App>>, _actor: Actor) -> ApiResult<Json<Value>> {
    let mut m = serde_json::Map::new();
    for k in SETTINGS {
        m.insert(k.to_string(), json!(app.setting_bool(k)));
    }
    m.insert("bind".into(), json!(app.cfg.bind.to_string()));
    m.insert("tls".into(), json!(app.cfg.tls));
    m.insert("rpc_port_range".into(), json!(app.cfg.rpc_port_range));
    m.insert("max_upload_mb".into(), json!(app.cfg.max_upload_mb));
    m.insert("max_world_import_mb".into(), json!(app.cfg.max_world_import_mb));
    m.insert("instances_dir".into(), json!(app.cfg.instances_dir(&app.data_dir)));
    m.insert("bench_dir".into(), json!(app.bench_dir()));
    Ok(Json(Value::Object(m)))
}

pub async fn update_panel_settings(
    State(app): State<Arc<App>>,
    actor: Actor,
    Json(b): Json<HashMap<String, Value>>,
) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::PanelSettings)?;
    for (k, v) in &b {
        if !SETTINGS.contains(&k.as_str()) {
            return Err(bad(format!("unknown or read-only setting {k} (edit panel.toml for listener/TLS settings)")));
        }
        let v = v.as_bool().ok_or_else(|| bad(format!("{k} must be a boolean")))?;
        if k == "require_2fa" && v && !actor.user.totp_enabled {
            return Err(conflict("enable two-factor authentication on your own account before enforcing it"));
        }
        app.db.kv_set(k, if v { "true" } else { "false" })?;
    }
    actor.audit(&app, "panel.settings", None, "", json!(b), true);
    panel_settings(State(app), actor).await
}

// ---------------------------------------------------------------------------------------------
// Host, benchmarks, metadata

pub async fn host(State(app): State<Arc<App>>, _actor: Actor) -> ApiResult<Json<Value>> {
    let mem = crate::procfs::read_meminfo();
    let disks: Vec<Value> = [app.data_dir.clone(), app.cfg.instances_dir(&app.data_dir)]
        .iter()
        .filter_map(|p| crate::procfs::disk_usage(p))
        .map(|d| json!(d))
        .collect();
    Ok(Json(json!({
        "cpus": crate::procfs::num_cpus(),
        "loadavg": crate::procfs::loadavg(),
        "uptime_s": crate::procfs::uptime_secs(),
        "memory": mem,
        "disks": disks,
        "latest": *app.host.lock(),
        "capabilities": app.caps,
        "kernel": std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).ok(),
        "hostname": std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).ok(),
        "network_note": "Network rates are host-wide (non-loopback interfaces): Linux does not account network traffic per process.",
    })))
}

#[derive(Deserialize)]
pub struct RangeQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub range: Option<i64>,
    pub tier: Option<i64>,
    pub points: Option<usize>,
}

pub fn range_of(q: &RangeQuery) -> (i64, i64) {
    let to = q.to.unwrap_or_else(now);
    let from = q.from.unwrap_or_else(|| to - q.range.unwrap_or(3600).clamp(60, 400 * 86400));
    (from.min(to - 1), to)
}

pub async fn host_metrics(State(app): State<Arc<App>>, _actor: Actor, Query(q): Query<RangeQuery>) -> ApiResult<Json<Value>> {
    let (from, to) = range_of(&q);
    Ok(Json(crate::metrics::query(&app.db, crate::metrics::HOST_ID, from, to, q.tier, q.points.unwrap_or(1500).clamp(10, 5000))))
}

pub async fn bench_list(State(app): State<Arc<App>>, _actor: Actor) -> ApiResult<Json<Value>> {
    let dir = app.bench_dir();
    Ok(Json(json!({"dir": dir, "exists": dir.is_dir(), "schema": crate::bench::SCHEMA, "files": crate::bench::list(&dir)})))
}

pub async fn bench_file(State(app): State<Arc<App>>, _actor: Actor, Path(file): Path<String>) -> ApiResult<Json<Value>> {
    if !file.ends_with(".json") || crate::fsutil::normalize(&file).map(|p| p.len()) != Ok(1) {
        return Err(bad("invalid file name"));
    }
    let p = crate::fsutil::resolve(&app.bench_dir(), &file).map_err(|_| not_found("no such file"))?;
    let mut v = crate::bench::read(&p).map_err(bad)?;
    let problems = crate::bench::validate(&v);
    if let Some(ms) = v["metrics"].as_array_mut() {
        for m in ms {
            let c = crate::bench::compare(m);
            m["comparison"] = c;
        }
    }
    Ok(Json(json!({"file": file, "valid": problems.is_empty(), "problems": problems, "data": v})))
}

pub async fn meta_properties() -> Json<Value> {
    Json(json!(crate::props_schema::PROPERTIES))
}

pub async fn meta_gamerules() -> Json<Value> {
    Json(json!(crate::gamerules::GAME_RULES))
}

pub async fn meta_mcrs_toml() -> Json<Value> {
    Json(json!(crate::mcrs_toml::KEYS))
}

pub async fn all_jobs(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    let jobs: Vec<_> =
        crate::scheduler::list(&app, None).into_iter().filter(|j| effective(&app, &actor, &j.instance_id).is_some()).collect();
    Ok(Json(json!(jobs)))
}
