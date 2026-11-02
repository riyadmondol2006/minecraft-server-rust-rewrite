//! REST API (`/api/v1`) and router assembly. Reference: docs/panel-api.md.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router, middleware};
use serde_json::{Value, json};

use crate::app::App;
use crate::auth::{self, User};
use crate::instance::Instance;
use crate::rbac::{self, Perm, Role};

mod account;
mod files;
mod instances;
mod performance; // feature D: performance advisor
mod player_mgmt;
mod players;
mod skins;
mod system;
mod worlds;
mod ws;

pub fn validate_command(c: &str) -> Result<(), String> {
    if c.trim().is_empty() || c.len() > 1000 || c.contains(['\n', '\r', '\0']) {
        return Err("command must be 1-1000 characters on one line".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Errors

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    /// Field errors (`[{field, message}]`) for `validation` errors.
    pub fields: Option<Value>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        ApiError { status, code, message: message.into(), fields: None }
    }

    pub fn with_fields(mut self, fields: Value) -> Self {
        self.fields = Some(fields);
        self
    }
}

pub fn validation(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "validation", m)
}

pub fn bad(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", m)
}
pub fn forbidden(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", m)
}
pub fn not_found(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", m)
}
pub fn conflict(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "conflict", m)
}
pub fn unsupported(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::NOT_IMPLEMENTED, "unsupported", m)
}
pub fn unavailable(m: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", m)
}
pub fn internal(m: impl std::fmt::Display) -> ApiError {
    tracing::error!("internal error: {m}");
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", m.to_string())
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({"error": self.code, "message": self.message});
        if let Some(f) = self.fields {
            body["fields"] = f;
        }
        (self.status, Json(body)).into_response()
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        internal(e)
    }
}

impl From<crate::fsutil::PathError> for ApiError {
    fn from(e: crate::fsutil::PathError) -> Self {
        ApiError::new(StatusCode::BAD_REQUEST, "invalid_path", e.to_string())
    }
}

impl From<crate::rpc::RpcError> for ApiError {
    fn from(e: crate::rpc::RpcError) -> Self {
        match e {
            crate::rpc::RpcError::Remote { code: -32601, .. } => unsupported("the server does not implement this management method"),
            crate::rpc::RpcError::Remote { code, message, data } => {
                // mcrs puts the human-readable reason (or field errors) into `error.data`.
                let human = match &data {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    _ => message,
                };
                let fields =
                    data.filter(|d| d.as_array().is_some_and(|a| a.iter().all(|f| f["field"].is_string() && f["message"].is_string())));
                if let Some(f) = fields {
                    let summary = f
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| Some(format!("{}: {}", x["field"].as_str()?, x["message"].as_str()?)))
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .unwrap_or_default();
                    validation(summary).with_fields(f)
                } else if human.starts_with("not implemented yet") {
                    unsupported(format!("mcrs: {human}"))
                } else if code == -32602 {
                    validation(human)
                } else {
                    ApiError::new(StatusCode::BAD_GATEWAY, "server_error", human)
                }
            }
            other => ApiError::new(StatusCode::BAD_GATEWAY, "rpc_error", other.to_string()),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Authentication extractor

#[derive(Clone, Debug)]
pub struct Actor {
    pub user: User,
    pub ip: String,
    pub session_hash: Option<String>,
    pub token_id: Option<i64>,
}

pub fn client_ip(app: &App, parts: &Parts) -> String {
    if app.cfg.trust_proxy_headers
        && let Some(xff) = parts.headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = xff.split(',').next()
        && let Ok(ip) = first.trim().parse::<IpAddr>()
    {
        return ip.to_string();
    }
    parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip().to_string()).unwrap_or_else(|| "unknown".into())
}

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for v in headers.get_all(header::COOKIE) {
        let Ok(s) = v.to_str() else { continue };
        for part in s.split(';') {
            if let Some((k, val)) = part.trim().split_once('=')
                && k == name
            {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Reject cross-origin state-changing requests: if Origin is present its host[:port] must match the
/// request's authority. HTTP/1.1 carries it in `Host`; HTTP/2 and HTTP/3 carry it in the `:authority`
/// pseudo-header, which axum exposes as the request URI's authority (there is no `Host` header).
pub fn same_origin(headers: &HeaderMap, uri: &axum::http::Uri) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        // No Origin (non-browser clients, same-origin GETs): rely on CSRF token + SameSite.
        return headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_none_or(|s| s == "same-origin" || s == "none");
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| uri.authority().map(|a| a.as_str().to_owned()));
    let Some(host) = host else { return false };
    let o = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://")).unwrap_or("");
    !o.is_empty() && o.eq_ignore_ascii_case(&host)
}

fn is_mutating(m: &Method) -> bool {
    !matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Paths reachable while the panel enforces 2FA but the user has not set it up yet.
fn allowed_without_2fa(path: &str) -> bool {
    path.starts_with("/api/v1/auth/") || path.starts_with("/api/v1/account/2fa") || path == "/api/v1/account"
}

impl FromRequestParts<Arc<App>> for Actor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Self::Rejection> {
        let ip = client_ip(app, parts);
        let path = parts.uri.path().to_string();
        let mutating = is_mutating(&parts.method);
        // API token
        if let Some(authz) = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            let token = authz
                .strip_prefix("Bearer ")
                .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "malformed Authorization header"))?;
            let t = auth::lookup_api_token(&app.db, token.trim())
                .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "invalid API token"))?;
            if t.read_only && mutating {
                return Err(forbidden("this API token is read-only"));
            }
            if path.starts_with("/api/v1/account") && mutating {
                return Err(forbidden("account changes require an interactive session"));
            }
            return Ok(Actor { user: t.user, ip, session_hash: None, token_id: Some(t.token_id) });
        }
        // Session cookie
        let token = cookie(&parts.headers, auth::SESSION_COOKIE)
            .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "not logged in"))?;
        let s = auth::lookup_session(&app.db, &token)
            .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "session expired"))?;
        if s.mfa_pending {
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "mfa_required", "two-factor authentication required"));
        }
        if mutating {
            let sent = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
            if !auth::ct_eq(sent, &s.csrf) {
                return Err(ApiError::new(StatusCode::FORBIDDEN, "csrf", "missing or invalid CSRF token"));
            }
            if !same_origin(&parts.headers, &parts.uri) {
                return Err(ApiError::new(StatusCode::FORBIDDEN, "csrf", "cross-origin request rejected"));
            }
        }
        if app.setting_bool("require_2fa") && !s.user.totp_enabled && !allowed_without_2fa(&path) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "2fa_setup_required",
                "this panel requires two-factor authentication; set it up under Account",
            ));
        }
        Ok(Actor { user: s.user, ip, session_hash: Some(s.id_hash), token_id: None })
    }
}

impl Actor {
    pub fn audit(&self, app: &App, action: &str, instance: Option<&str>, target: &str, details: Value, success: bool) {
        crate::audit::record(app, Some(self.user.id), &self.user.username, &self.ip, action, instance, target, details, success);
    }

    pub fn require_panel(&self, p: rbac::PanelPerm) -> ApiResult<()> {
        if rbac::panel_allows(self.user.role, p) { Ok(()) } else { Err(forbidden("insufficient role")) }
    }
}

pub fn granted_role(app: &App, user_id: i64, instance_id: &str) -> Option<Role> {
    app.db
        .with(|c| {
            use rusqlite::OptionalExtension;
            c.query_row(
                "SELECT role FROM instance_access WHERE user_id=?1 AND instance_id=?2",
                rusqlite::params![user_id, instance_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
        })
        .ok()
        .flatten()
        .and_then(|r| Role::parse(&r))
}

pub fn effective(app: &App, actor: &Actor, instance_id: &str) -> Option<Role> {
    rbac::effective_role(actor.user.role, granted_role(app, actor.user.id, instance_id))
}

/// Look up an instance and check a permission on it.
pub fn access(app: &App, actor: &Actor, id: &str, perm: Perm) -> ApiResult<Arc<Instance>> {
    let inst = app.instance(id).ok_or_else(|| not_found("no such instance"))?;
    let role = effective(app, actor, id).ok_or_else(|| not_found("no such instance"))?;
    if !rbac::role_allows(role, perm) {
        return Err(forbidden(format!("your role on this instance ({}) does not allow this", role.as_str())));
    }
    Ok(inst)
}

// ---------------------------------------------------------------------------------------------
// Middleware

async fn security_headers(req: axum::extract::Request, next: middleware::Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let tls = req.extensions().get::<TlsFlag>().map(|t| t.0).unwrap_or(false);
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let set = |h: &mut HeaderMap, k: &'static str, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(
        h,
        "content-security-policy",
        "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    );
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", "DENY");
    set(h, "referrer-policy", "no-referrer");
    set(h, "cross-origin-opener-policy", "same-origin");
    set(h, "cross-origin-resource-policy", "same-origin");
    set(h, "permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()");
    if tls {
        set(h, "strict-transport-security", "max-age=31536000");
    }
    if is_api && !h.contains_key(header::CACHE_CONTROL) {
        set(h, "cache-control", "no-store");
    }
    res
}

#[derive(Clone, Copy)]
pub struct TlsFlag(pub bool);

async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

async fn api_not_found() -> ApiError {
    not_found("no such API endpoint")
}

pub fn router(app: Arc<App>) -> Router {
    let tls = app.tls_enabled;
    let api = Router::new()
        .route("/health", get(health))
        // setup + auth
        .route("/setup", get(account::setup_status).post(account::setup))
        .route("/auth/login", post(account::login))
        .route("/auth/2fa", post(account::login_2fa))
        .route("/auth/logout", post(account::logout))
        .route("/auth/me", get(account::me))
        // account
        .route("/account", get(account::me))
        .route("/account/password", post(account::change_password))
        .route("/account/2fa/setup", post(account::totp_setup))
        .route("/account/2fa/enable", post(account::totp_enable))
        .route("/account/2fa/disable", post(account::totp_disable))
        .route("/account/2fa/recovery-codes", post(account::regen_recovery))
        .route("/account/sessions", get(account::sessions))
        .route("/account/sessions/{sid}", delete(account::revoke_session))
        .route("/account/tokens", get(account::tokens).post(account::create_token))
        .route("/account/tokens/{tid}", delete(account::delete_token))
        // users
        .route("/users", get(system::users).post(system::create_user))
        .route("/users/{uid}", patch(system::update_user).delete(system::delete_user))
        .route("/users/{uid}/access", put(system::set_access))
        .route("/users/{uid}/reset-2fa", post(system::reset_2fa))
        .route("/users/{uid}/sessions", delete(system::revoke_user_sessions))
        // panel
        .route("/audit", get(system::audit))
        .route("/alerts", get(system::alerts))
        .route("/alerts/ack", post(system::ack_alerts))
        .route("/webhooks", get(system::webhooks).post(system::create_webhook))
        .route("/webhooks/{wid}", patch(system::update_webhook).delete(system::delete_webhook))
        .route("/webhooks/{wid}/test", post(system::test_webhook))
        .route("/settings", get(system::panel_settings).put(system::update_panel_settings))
        .route("/host", get(system::host))
        .route("/host/metrics", get(system::host_metrics))
        .route("/bench", get(system::bench_list))
        .route("/bench/{file}", get(system::bench_file))
        .route("/meta/properties", get(system::meta_properties))
        .route("/meta/gamerules", get(system::meta_gamerules))
        .route("/meta/mcrs-toml", get(system::meta_mcrs_toml))
        .route("/meta/items", get(player_mgmt::meta_items))
        .route("/meta/seed", get(worlds::seed_preview))
        .route("/meta/effects", get(player_mgmt::meta_effects))
        .route("/jobs", get(system::all_jobs))
        // instances
        .route("/instances", get(instances::list).post(instances::create))
        .route("/instances/{id}", get(instances::get_one).patch(instances::update).delete(instances::remove))
        .route("/instances/{id}/start", post(instances::start))
        .route("/instances/{id}/stop", post(instances::stop))
        .route("/instances/{id}/restart", post(instances::restart))
        .route("/instances/{id}/kill", post(instances::kill))
        .route("/instances/{id}/eula", post(instances::accept_eula))
        .route("/instances/{id}/console", get(instances::console))
        .route("/instances/{id}/command", post(instances::command))
        .route("/instances/{id}/message", post(instances::system_message))
        .route("/instances/{id}/metrics", get(instances::metrics))
        .route("/instances/{id}/logs", get(instances::logs))
        .route("/instances/{id}/logs/file", get(instances::log_file))
        .route("/instances/{id}/logs/download", get(instances::log_download))
        .route("/instances/{id}/diagnostics/bundle", get(instances::diagnostic_bundle))
        .route("/instances/{id}/logs/search", get(instances::log_search))
        .route("/instances/{id}/diagnostics", get(instances::diagnostics))
        .route("/instances/{id}/performance", get(performance::overview))
        .route("/instances/{id}/performance/report", get(performance::report))
        .route("/instances/{id}/crash-reports/{name}", get(instances::crash_report))
        .route("/instances/{id}/properties", get(instances::properties).put(instances::save_properties))
        .route("/instances/{id}/join", get(instances::join_info))
        .route("/instances/{id}/properties/preview", post(instances::preview_properties))
        .route("/instances/{id}/mcrs-toml", get(instances::mcrs_toml).put(instances::save_mcrs_toml))
        .route("/instances/{id}/mcrs-toml/preview", post(instances::preview_mcrs_toml))
        .route("/instances/{id}/gamerules", get(instances::gamerules).put(instances::set_gamerule))
        .route("/instances/{id}/profile", get(instances::export_profile))
        .route("/instances/{id}/profile/preview", post(instances::preview_profile))
        .route("/instances/{id}/profile/apply", post(instances::apply_profile))
        .route("/instances/{id}/pregen", get(instances::pregen_status).post(instances::pregen_start))
        .route("/instances/{id}/pregen/{pid}/{action}", post(instances::pregen_action))
        .route("/instances/{id}/jobs", get(instances::jobs).post(instances::create_job))
        .route("/instances/{id}/jobs/{jid}", patch(instances::update_job).delete(instances::delete_job))
        .route("/instances/{id}/jobs/{jid}/run", post(instances::run_job))
        .route("/instances/{id}/backups", get(instances::backups).post(instances::create_backup))
        .route("/instances/{id}/backups/{bid}", delete(instances::delete_backup))
        .route("/instances/{id}/backups/{bid}/download", get(instances::download_backup))
        .route("/instances/{id}/backups/{bid}/verify", post(instances::verify_backup))
        .route("/instances/{id}/backups/{bid}/restore", post(instances::restore_backup))
        // players
        .route("/instances/{id}/players", get(players::online))
        .route("/instances/{id}/players/kick", post(players::kick))
        .route("/instances/{id}/players/sessions", get(players::sessions))
        .route("/instances/{id}/players/live", get(player_mgmt::live))
        .route("/instances/{id}/players/online/{player}", get(player_mgmt::detail))
        .route("/instances/{id}/players/offline", get(player_mgmt::offline))
        .route("/instances/{id}/players/offline/{uuid}", get(player_mgmt::offline_detail))
        .route("/instances/{id}/players/action", post(player_mgmt::action))
        // skins (mcrs built-in skin restoring)
        .route("/instances/{id}/skins", get(skins::overview))
        .route("/instances/{id}/skins/config", put(skins::set_config))
        .route("/instances/{id}/skins/enabled", post(skins::set_enabled))
        .route("/instances/{id}/skins/face", get(skins::face))
        .route("/instances/{id}/skins/players/{player}/set", post(skins::set_skin))
        .route("/instances/{id}/skins/players/{player}/upload", post(skins::upload_skin))
        .route("/instances/{id}/skins/players/{player}/reset", post(skins::reset_skin))
        .route("/instances/{id}/skins/players/{player}/clear", post(skins::clear_skin))
        .route("/instances/{id}/lists/{list}", get(players::list).post(players::add))
        .route("/instances/{id}/lists/{list}/remove", post(players::remove))
        // worlds
        .route("/instances/{id}/worlds", get(worlds::list).post(worlds::create))
        .route("/instances/{id}/worlds/import", post(worlds::import))
        .route("/instances/{id}/worlds/{world}", delete(worlds::delete))
        .route("/instances/{id}/worlds/{world}/activate", post(worlds::activate))
        .route("/instances/{id}/worlds/{world}/clone", post(worlds::clone))
        .route("/instances/{id}/worlds/{world}/rename", post(worlds::rename))
        .route("/instances/{id}/worlds/{world}/export", get(worlds::export))
        .route("/instances/{id}/worlds/{world}/validate", get(worlds::validate))
        .route("/instances/{id}/worlds/{world}/reset-dimension", post(worlds::reset_dimension))
        .route("/instances/{id}/worlds/{world}/datapacks", get(worlds::datapacks).post(worlds::upload_datapack))
        .route("/instances/{id}/worlds/{world}/datapacks/{pack}", post(worlds::toggle_datapack).delete(worlds::delete_datapack))
        .route("/instances/{id}/border", post(worlds::border))
        .route("/instances/{id}/spawn", post(worlds::spawn))
        // files
        .route("/instances/{id}/files", get(files::list).delete(files::delete))
        .route("/instances/{id}/files/content", get(files::read).put(files::write))
        .route("/instances/{id}/files/download", get(files::download))
        .route("/instances/{id}/files/upload", post(files::upload))
        .route("/instances/{id}/files/mkdir", post(files::mkdir))
        .route("/instances/{id}/files/rename", post(files::rename))
        // live
        .route("/ws", get(ws::handler))
        .fallback(api_not_found)
        .layer(axum::extract::DefaultBodyLimit::max(JSON_LIMIT));
    Router::new()
        .nest("/api/v1", api)
        .fallback(crate::web::serve)
        .layer(middleware::from_fn(security_headers))
        .layer(axum::Extension(TlsFlag(tls)))
        .with_state(app)
}

/// Body limit for buffered extractors (JSON). Upload handlers take the raw `Body` stream and
/// enforce their own limits while writing to disk.
pub const JSON_LIMIT: usize = 2 << 20;

pub fn json_body(v: &axum::body::Bytes) -> ApiResult<Value> {
    if v.len() > JSON_LIMIT {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "request body too large"));
    }
    serde_json::from_slice(v).map_err(|e| bad(format!("invalid JSON: {e}")))
}

pub fn str_field<'a>(v: &'a Value, k: &str) -> ApiResult<&'a str> {
    v[k].as_str().ok_or_else(|| bad(format!("{k} is required")))
}

#[cfg(test)]
mod origin_tests {
    use super::same_origin;
    use axum::http::{HeaderMap, HeaderValue, Uri, header};

    fn h(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(k.clone(), HeaderValue::from_str(v).unwrap());
        }
        m
    }

    #[test]
    fn http1_host_header() {
        let uri: Uri = "/api/v1/x".parse().unwrap();
        assert!(same_origin(&h(&[(header::ORIGIN, "https://panel.example:8443"), (header::HOST, "panel.example:8443")]), &uri));
        assert!(!same_origin(&h(&[(header::ORIGIN, "https://evil.example"), (header::HOST, "panel.example:8443")]), &uri));
    }

    #[test]
    fn http2_authority_without_host_header() {
        // HTTP/2: no Host header; the authority is in the request URI.
        let uri: Uri = "https://panel.example:8443/api/v1/x".parse().unwrap();
        assert!(same_origin(&h(&[(header::ORIGIN, "https://panel.example:8443")]), &uri));
        assert!(!same_origin(&h(&[(header::ORIGIN, "https://evil.example:8443")]), &uri));
    }

    #[test]
    fn missing_authority_or_bad_origin_rejected() {
        let uri: Uri = "/api/v1/x".parse().unwrap();
        assert!(!same_origin(&h(&[(header::ORIGIN, "https://panel.example")]), &uri));
        assert!(!same_origin(&h(&[(header::ORIGIN, "null"), (header::HOST, "panel.example")]), &uri));
    }
}
