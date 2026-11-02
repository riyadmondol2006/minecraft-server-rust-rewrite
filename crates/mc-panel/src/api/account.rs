//! Setup, login (+2FA), logout, account management, sessions and API tokens.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Actor, ApiError, ApiResult, bad, conflict, cookie, forbidden, internal, not_found};
use crate::app::App;
use crate::auth::{self, LoginResult};
use crate::db::now;
use crate::rbac::Role;

fn session_cookie(app: &App, token: &str, max_age: i64) -> HeaderValue {
    let secure = if app.tls_enabled { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}", auth::SESSION_COOKIE))
        .unwrap_or(HeaderValue::from_static(""))
}

fn ip_of(app: &App, headers: &HeaderMap, ci: Option<std::net::SocketAddr>) -> String {
    if app.cfg.trust_proxy_headers
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.trim().parse::<std::net::IpAddr>().ok())
    {
        return ip.to_string();
    }
    ci.map(|c| c.ip().to_string()).unwrap_or_else(|| "unknown".into())
}

fn ua(headers: &HeaderMap) -> String {
    headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
}

type Conn = axum::extract::ConnectInfo<std::net::SocketAddr>;

fn rate_limit(app: &App, ip: &str) -> ApiResult<()> {
    let addr: std::net::IpAddr = ip.parse().unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
    app.login_limiter
        .check(addr)
        .map_err(|retry| ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", format!("too many attempts; retry in {retry}s")))
}

fn system_audit(app: &App, user: Option<(i64, &str)>, ip: &str, action: &str, details: Value, ok: bool) {
    crate::audit::record(app, user.map(|u| u.0), user.map(|u| u.1).unwrap_or("-"), ip, action, None, "", details, ok);
}

// ---------------------------------------------------------------------------------------------
// First-run setup

pub async fn setup_status(State(app): State<Arc<App>>) -> Json<Value> {
    Json(json!({"needed": auth::user_count(&app.db) == 0, "token_required": true}))
}

#[derive(Deserialize)]
pub struct SetupBody {
    setup_token: String,
    username: String,
    password: String,
}

pub async fn setup(State(app): State<Arc<App>>, ci: Conn, headers: HeaderMap, Json(b): Json<SetupBody>) -> ApiResult<Response> {
    let ip = ip_of(&app, &headers, Some(ci.0));
    rate_limit(&app, &ip)?;
    if auth::user_count(&app.db) > 0 {
        return Err(conflict("setup already completed"));
    }
    let expected = app.setup_token.lock().clone().ok_or_else(|| conflict("setup already completed"))?;
    if !auth::ct_eq(b.setup_token.trim(), &expected) {
        system_audit(&app, None, &ip, "setup", json!({"reason": "bad setup token"}), false);
        return Err(forbidden("invalid setup token (printed in the panel log and stored in <data-dir>/setup-token)"));
    }
    auth::validate_username(&b.username).map_err(bad)?;
    auth::validate_password(&b.password).map_err(bad)?;
    let (u, p) = (b.username.clone(), b.password.clone());
    let db = app.db.clone();
    let id = tokio::task::spawn_blocking(move || auth::create_user(&db, &u, &p, Role::Owner))
        .await
        .map_err(internal)?
        .map_err(|e| bad(e.to_string()))?;
    *app.setup_token.lock() = None;
    let _ = std::fs::remove_file(app.data_dir.join("setup-token"));
    let s = auth::create_session(&app.db, id, &ip, &ua(&headers), false).map_err(internal)?;
    system_audit(&app, Some((id, &b.username)), &ip, "setup", json!({"username": b.username}), true);
    let mut r = Json(json!({"ok": true, "csrf": s.csrf})).into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(&app, &s.token, auth::SESSION_MAX_SECS));
    Ok(r)
}

// ---------------------------------------------------------------------------------------------
// Login

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
}

pub async fn login(State(app): State<Arc<App>>, ci: Conn, headers: HeaderMap, Json(b): Json<LoginBody>) -> ApiResult<Response> {
    let ip = ip_of(&app, &headers, Some(ci.0));
    rate_limit(&app, &ip)?;
    if b.username.len() > 64 || b.password.len() > 512 {
        return Err(bad("invalid credentials"));
    }
    let db = app.db.clone();
    let (u, p) = (b.username.clone(), b.password.clone());
    let res = tokio::task::spawn_blocking(move || auth::check_credentials(&db, &u, &p)).await.map_err(internal)?;
    let (user, mfa) = match res {
        LoginResult::Ok(u) => (u, false),
        LoginResult::NeedsTotp(u) => (u, true),
        LoginResult::Invalid => {
            system_audit(&app, None, &ip, "auth.login", json!({"username": b.username}), false);
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_credentials", "invalid username or password"));
        }
        LoginResult::Locked(secs) => {
            system_audit(&app, None, &ip, "auth.login", json!({"username": b.username, "reason": "locked"}), false);
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "locked",
                format!("account temporarily locked after repeated failures; try again in {}s", secs),
            ));
        }
        LoginResult::Disabled => {
            system_audit(&app, None, &ip, "auth.login", json!({"username": b.username, "reason": "disabled"}), false);
            return Err(ApiError::new(StatusCode::FORBIDDEN, "disabled", "account disabled"));
        }
    };
    let s = auth::create_session(&app.db, user.id, &ip, &ua(&headers), mfa).map_err(internal)?;
    if !mfa {
        system_audit(&app, Some((user.id, &user.username)), &ip, "auth.login", json!({}), true);
        if let Ok(addr) = ip.parse() {
            app.login_limiter.reset(addr);
        }
    }
    let max_age = if mfa { auth::MFA_PENDING_SECS } else { auth::SESSION_MAX_SECS };
    let mut r = Json(json!({"mfa_required": mfa, "csrf": if mfa { Value::Null } else { json!(s.csrf) }})).into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(&app, &s.token, max_age));
    Ok(r)
}

#[derive(Deserialize)]
pub struct TwoFaBody {
    code: Option<String>,
    recovery_code: Option<String>,
}

pub async fn login_2fa(State(app): State<Arc<App>>, ci: Conn, headers: HeaderMap, Json(b): Json<TwoFaBody>) -> ApiResult<Response> {
    let ip = ip_of(&app, &headers, Some(ci.0));
    rate_limit(&app, &ip)?;
    let token =
        cookie(&headers, auth::SESSION_COOKIE).ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "log in first"))?;
    let s = auth::lookup_session(&app.db, &token)
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "login expired; log in again"))?;
    if !s.mfa_pending {
        return Err(bad("this session does not need a second factor"));
    }
    let ok = match (&b.code, &b.recovery_code) {
        (Some(c), _) => auth::verify_user_totp(&app.db, s.user.id, c),
        (None, Some(rc)) => auth::use_recovery_code(&app.db, s.user.id, rc),
        _ => return Err(bad("code or recovery_code is required")),
    };
    let method = if b.code.is_some() { "totp" } else { "recovery_code" };
    if !ok {
        system_audit(&app, Some((s.user.id, &s.user.username)), &ip, "auth.2fa", json!({"method": method}), false);
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_code", "invalid or already used code"));
    }
    auth::complete_mfa(&app.db, &s.id_hash);
    if let Ok(addr) = ip.parse() {
        app.login_limiter.reset(addr);
    }
    system_audit(&app, Some((s.user.id, &s.user.username)), &ip, "auth.login", json!({"method": method}), true);
    let mut r = Json(json!({"ok": true, "csrf": s.csrf})).into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(&app, &token, auth::SESSION_MAX_SECS));
    Ok(r)
}

pub async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(t) = cookie(&headers, auth::SESSION_COOKIE)
        && let Some(s) = auth::lookup_session(&app.db, &t)
    {
        // Logout is CSRF-protected too (prevents forced logout).
        let sent = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
        if !s.mfa_pending && !auth::ct_eq(sent, &s.csrf) {
            return ApiError::new(StatusCode::FORBIDDEN, "csrf", "missing CSRF token").into_response();
        }
        auth::delete_session(&app.db, &s.id_hash);
    }
    let mut r = Json(json!({"ok": true})).into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(&app, "", 0));
    r
}

pub async fn me(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    let csrf: Option<String> = match &actor.session_hash {
        Some(h) => app.db.with(|c| c.query_row("SELECT csrf FROM sessions WHERE id_hash=?1", [h], |r| r.get(0)).optional())?,
        None => None,
    };
    let require = app.setting_bool("require_2fa");
    let recovery_left: usize = app
        .db
        .with(|c| c.query_row("SELECT recovery_codes FROM users WHERE id=?1", [actor.user.id], |r| r.get::<_, String>(0)))
        .map(|s| serde_json::from_str::<Vec<String>>(&s).map(|v| v.len()).unwrap_or(0))
        .unwrap_or(0);
    Ok(Json(json!({
        "user": actor.user,
        "csrf": csrf,
        "via_token": actor.token_id.is_some(),
        "require_2fa": require,
        "must_setup_2fa": require && !actor.user.totp_enabled,
        "recovery_codes_left": recovery_left,
        "tls": app.tls_enabled,
        "capabilities": app.caps,
        "frontend": crate::web::has_frontend(),
    })))
}

// ---------------------------------------------------------------------------------------------
// Account

fn need_session(a: &Actor) -> ApiResult<()> {
    if a.session_hash.is_none() {
        return Err(forbidden("requires an interactive session"));
    }
    Ok(())
}

fn check_password(app: &App, user_id: i64, pw: &str) -> bool {
    let h: Option<String> =
        app.db.with(|c| c.query_row("SELECT password_hash FROM users WHERE id=?1", [user_id], |r| r.get(0)).optional()).ok().flatten();
    h.is_some_and(|h| auth::verify_password(pw, &h))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current: String,
    new: String,
}

pub async fn change_password(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<PasswordBody>) -> ApiResult<Json<Value>> {
    need_session(&actor)?;
    rate_limit(&app, &actor.ip)?;
    auth::validate_password(&b.new).map_err(bad)?;
    let (app2, uid, cur, new) = (app.clone(), actor.user.id, b.current.clone(), b.new.clone());
    let ok = tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        if !check_password(&app2, uid, &cur) {
            return Ok(false);
        }
        let h = auth::hash_password(&new)?;
        app2.db.with(|c| c.execute("UPDATE users SET password_hash=?2, password_changed_at=?3 WHERE id=?1", params![uid, h, now()]))?;
        Ok(true)
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    actor.audit(&app, "account.password", None, &actor.user.username, json!({}), ok);
    if !ok {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_credentials", "current password is wrong"));
    }
    auth::delete_user_sessions(&app.db, actor.user.id, actor.session_hash.as_deref());
    Ok(Json(json!({"ok": true, "other_sessions_revoked": true})))
}

#[derive(Deserialize)]
pub struct PwOnly {
    password: String,
}

pub async fn totp_setup(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<PwOnly>) -> ApiResult<Json<Value>> {
    need_session(&actor)?;
    rate_limit(&app, &actor.ip)?;
    if actor.user.totp_enabled {
        return Err(conflict("two-factor authentication is already enabled"));
    }
    if !check_password(&app, actor.user.id, &b.password) {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_credentials", "wrong password"));
    }
    let secret = auth::new_totp_secret();
    app.db.kv_set(&format!("totp_pending:{}", actor.user.id), &secret)?;
    let url = auth::otpauth_url(&secret, &actor.user.username, "mcrs-panel");
    Ok(Json(json!({"secret": secret, "otpauth_url": url, "qr_svg": auth::qr_svg(&url)})))
}

#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}

pub async fn totp_enable(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<CodeBody>) -> ApiResult<Json<Value>> {
    need_session(&actor)?;
    rate_limit(&app, &actor.ip)?;
    let key = format!("totp_pending:{}", actor.user.id);
    let secret = app.db.kv_get(&key).ok_or_else(|| bad("start the setup first"))?;
    let step = auth::totp_check(&secret, &b.code, now() as u64)
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "invalid_code", "code does not match; check the device clock"))?;
    let (codes, hashes) = auth::new_recovery_codes();
    app.db.with(|c| {
        c.execute(
            "UPDATE users SET totp_secret=?2, totp_enabled=1, totp_last_step=?3, recovery_codes=?4 WHERE id=?1",
            params![actor.user.id, secret, step as i64, hashes],
        )?;
        c.execute("DELETE FROM kv WHERE key=?1", [&key])
    })?;
    actor.audit(&app, "account.2fa.enable", None, &actor.user.username, json!({}), true);
    Ok(Json(json!({"ok": true, "recovery_codes": codes})))
}

#[derive(Deserialize)]
pub struct DisableBody {
    password: String,
    code: String,
}

pub async fn totp_disable(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<DisableBody>) -> ApiResult<Json<Value>> {
    need_session(&actor)?;
    rate_limit(&app, &actor.ip)?;
    if app.setting_bool("require_2fa") {
        return Err(forbidden("two-factor authentication is required by the panel policy"));
    }
    let ok = check_password(&app, actor.user.id, &b.password)
        && (auth::verify_user_totp(&app.db, actor.user.id, &b.code) || auth::use_recovery_code(&app.db, actor.user.id, &b.code));
    actor.audit(&app, "account.2fa.disable", None, &actor.user.username, json!({}), ok);
    if !ok {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_credentials", "wrong password or code"));
    }
    app.db.with(|c| c.execute("UPDATE users SET totp_secret=NULL, totp_enabled=0, recovery_codes='[]' WHERE id=?1", [actor.user.id]))?;
    Ok(Json(json!({"ok": true})))
}

pub async fn regen_recovery(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<PwOnly>) -> ApiResult<Json<Value>> {
    need_session(&actor)?;
    rate_limit(&app, &actor.ip)?;
    if !actor.user.totp_enabled {
        return Err(bad("enable two-factor authentication first"));
    }
    if !check_password(&app, actor.user.id, &b.password) {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_credentials", "wrong password"));
    }
    let (codes, hashes) = auth::new_recovery_codes();
    app.db.with(|c| c.execute("UPDATE users SET recovery_codes=?2 WHERE id=?1", params![actor.user.id, hashes]))?;
    actor.audit(&app, "account.2fa.recovery_codes", None, &actor.user.username, json!({}), true);
    Ok(Json(json!({"recovery_codes": codes})))
}

pub async fn sessions(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    let cur = actor.session_hash.clone().unwrap_or_default();
    let v: Vec<Value> = app.db.with(|c| {
        let mut st = c.prepare("SELECT id_hash, created_at, last_seen, expires_at, ip, user_agent FROM sessions WHERE user_id=?1 AND mfa_pending=0 ORDER BY last_seen DESC")?;
        let rows = st
            .query_map([actor.user.id], |r| {
                let h: String = r.get(0)?;
                Ok(json!({
                    "id": &h[..16], "current": h == cur, "created_at": r.get::<_, i64>(1)?, "last_seen": r.get::<_, i64>(2)?,
                    "expires_at": r.get::<_, i64>(3)?, "ip": r.get::<_, String>(4)?, "user_agent": r.get::<_, String>(5)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!(v)))
}

pub async fn revoke_session(State(app): State<Arc<App>>, actor: Actor, Path(sid): Path<String>) -> ApiResult<Json<Value>> {
    if sid.len() != 16 || !sid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("invalid session id"));
    }
    let n = app.db.with(|c| c.execute("DELETE FROM sessions WHERE user_id=?1 AND substr(id_hash,1,16)=?2", params![actor.user.id, sid]))?;
    actor.audit(&app, "account.session.revoke", None, &sid, json!({}), n > 0);
    if n == 0 {
        return Err(not_found("no such session"));
    }
    Ok(Json(json!({"ok": true})))
}

pub async fn tokens(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    let v: Vec<Value> = app.db.with(|c| {
        let mut st =
            c.prepare("SELECT id,name,prefix,read_only,created_at,last_used,expires_at FROM api_tokens WHERE user_id=?1 ORDER BY id")?;
        let rows = st
            .query_map([actor.user.id], |r| {
                Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "prefix": r.get::<_, String>(2)?,
                    "read_only": r.get::<_, i64>(3)? != 0, "created_at": r.get::<_, i64>(4)?, "last_used": r.get::<_, Option<i64>>(5)?,
                    "expires_at": r.get::<_, Option<i64>>(6)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
pub struct TokenBody {
    name: String,
    #[serde(default)]
    read_only: bool,
    expires_days: Option<i64>,
}

pub async fn create_token(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<TokenBody>) -> ApiResult<Json<Value>> {
    need_session(&actor)?;
    let name = b.name.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(bad("name must be 1-64 characters"));
    }
    let expires = b.expires_days.filter(|d| *d > 0).map(|d| now() + d.min(3650) * 86400);
    let (id, token) = auth::create_api_token(&app.db, actor.user.id, name, b.read_only, expires).map_err(internal)?;
    actor.audit(&app, "account.token.create", None, name, json!({"read_only": b.read_only, "expires_at": expires}), true);
    Ok(Json(json!({"id": id, "token": token, "note": "store this token now; it is shown only once"})))
}

pub async fn delete_token(State(app): State<Arc<App>>, actor: Actor, Path(tid): Path<i64>) -> ApiResult<Json<Value>> {
    let n = app.db.with(|c| c.execute("DELETE FROM api_tokens WHERE id=?1 AND user_id=?2", params![tid, actor.user.id]))?;
    actor.audit(&app, "account.token.delete", None, &tid.to_string(), json!({}), n > 0);
    if n == 0 {
        return Err(not_found("no such token"));
    }
    Ok(Json(json!({"ok": true})))
}
