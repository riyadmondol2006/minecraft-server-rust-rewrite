//! Skins page (docs/skins.md): built-in skin restoring on mcrs instances.
//! Running → `mcrs:skins/*` (applied live by the server, persisted by it to `mcrs.toml`);
//! stopped → the `[skins]` table of `mcrs.toml` is edited directly. Official-server instances
//! get an explicit "unsupported" answer (no fake toggle).

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use super::player_mgmt::not_transitional;
use super::{Actor, ApiError, ApiResult, access, bad, conflict, internal, unsupported, validation};
use crate::app::App;
use crate::instance::{Instance, Kind, Status};
use crate::player_actions::valid_name;
use crate::playerdata;
use crate::rbac::Perm;
use crate::skins::{self, ConfigWriteError};

pub const JAVA_UNSUPPORTED: &str = "Built-in skin restoring is only available on the mcrs server";
/// Most saved skins listed while the server is stopped.
const MAX_LIST: usize = 20_000;

fn rust_only(inst: &Instance) -> ApiResult<()> {
    if inst.cfg.read().kind != Kind::Rust {
        return Err(unsupported(JAVA_UNSUPPORTED));
    }
    Ok(())
}

fn live_client(inst: &Instance) -> Option<Arc<crate::rpc::RpcClient>> {
    inst.rpc_client().filter(|_| inst.status() == Status::Running)
}

fn skins_rpc_error(e: crate::rpc::RpcError) -> ApiError {
    if e.is_method_not_found() {
        return unsupported("this mcrs build does not provide built-in skin restoring (mcrs:skins/* not found)");
    }
    e.into()
}

/// `online-mode` of a stopped instance (`server.properties`, vanilla default true).
fn online_mode(dir: &std::path::Path) -> bool {
    let props = std::fs::read(dir.join("server.properties"))
        .map(|b| crate::properties::PropertiesFile::parse(&crate::instance::decode_properties(&b)))
        .unwrap_or_default();
    !props.get("online-mode").is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
}

/// The effective state of `[skins] enabled` reported by the server, or computed like the server
/// does (`SkinsConfig::effective`) from the instance's files (older mcrs builds, stopped server).
fn effective_of(reported: &Value, cfg: &Value, dir: &std::path::Path) -> Value {
    if reported.is_object() {
        return reported.clone();
    }
    let parsed = mc_skins::SkinsConfig::from_json(cfg.clone()).unwrap_or_default();
    serde_json::to_value(parsed.effective(online_mode(dir))).unwrap_or(Value::Null)
}

fn with_names(mut skins: Vec<Value>, names: &std::collections::HashMap<String, String>) -> Vec<Value> {
    for s in &mut skins {
        if let Some(u) = s["uuid"].as_str().map(str::to_ascii_lowercase) {
            s["name"] = json!(names.get(&u));
        }
    }
    skins
}

/// `GET /instances/{id}/skins`
pub async fn overview(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    rust_only(&inst)?;
    let dir = inst.cfg.read().dir.clone();
    let d2 = dir.clone();
    let names = tokio::task::spawn_blocking(move || playerdata::usercache(&d2)).await.map_err(internal)?;
    if let Some(c) = live_client(&inst) {
        let cfg = c.call("mcrs:skins/config", Value::Null).await.map_err(skins_rpc_error)?;
        let list = c.call("mcrs:skins/list", Value::Null).await.map_err(skins_rpc_error)?;
        let skins = with_names(list["skins"].as_array().cloned().unwrap_or_default(), &names);
        let effective = effective_of(&cfg["effective"], &cfg["config"], &dir);
        return Ok(Json(json!({"source": "live", "running": true, "config": cfg["config"], "warnings": cfg["warnings"],
            "effective": effective, "skins": skins})));
    }
    let world = super::player_mgmt::world_dir(&inst);
    let (cfg, skins, online) = tokio::task::spawn_blocking(move || -> Result<(mc_skins::SkinsConfig, Vec<Value>, bool), String> {
        let cfg = skins::read_config(&dir)?;
        let online = online_mode(&dir);
        let io = mc_skins::SkinIo::new(cfg.storage_dir(&world, &dir));
        let skins = io
            .list()
            .into_iter()
            .take(MAX_LIST)
            .map(|(u, v)| serde_json::to_value(mc_skins::SkinDetails::new(u, v)).unwrap_or(Value::Null))
            .collect();
        Ok((cfg, skins, online))
    })
    .await
    .map_err(internal)?
    .map_err(bad)?;
    Ok(Json(json!({"source": "file", "running": false, "file": skins::MCRS_TOML, "config": cfg.redacted().to_json(),
        "warnings": cfg.warnings(), "effective": cfg.effective(online), "skins": with_names(skins, &names)})))
}

/// Dotted paths whose values differ (for the audit log; values are not recorded).
fn changed_paths(a: &Value, b: &Value, prefix: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                changed_paths(x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), &p, out);
            }
        }
        _ if a != b => out.push(prefix.to_string()),
        _ => {}
    }
}

/// Apply a full config (`live` through the server, else `mcrs.toml`). Returns the new state.
async fn apply_config(inst: &Arc<Instance>, cfg: Value) -> ApiResult<(Value, Value, &'static str)> {
    if let Some(c) = live_client(inst) {
        let old = c.call("mcrs:skins/config", Value::Null).await.map_err(skins_rpc_error)?;
        let new = c.call("mcrs:skins/config/set", json!({"config": cfg})).await.map_err(skins_rpc_error)?;
        return Ok((old["config"].clone(), new, "live"));
    }
    if inst.is_alive() {
        return Err(conflict("the server is starting or stopping; try again shortly"));
    }
    let dir = inst.cfg.read().dir.clone();
    let r = tokio::task::spawn_blocking(move || {
        let old = skins::read_config(&dir).map(|c| c.redacted().to_json()).unwrap_or(Value::Null);
        skins::write_config(&dir, cfg).map(|c| (old, c))
    })
    .await
    .map_err(internal)?;
    match r {
        Ok((old, c)) => Ok((old, json!({"config": c.redacted().to_json(), "warnings": c.warnings()}), "file")),
        Err(ConfigWriteError::Invalid(errs)) => {
            let summary = errs.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("; ");
            Err(validation(summary).with_fields(serde_json::to_value(errs).unwrap_or(Value::Null)))
        }
        Err(ConfigWriteError::Other(e)) => Err(bad(e)),
    }
}

/// `PUT /instances/{id}/skins/config` `{config}` (admin: includes the MineSkin API key).
pub async fn set_config(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    rust_only(&inst)?;
    not_transitional(&inst)?;
    let cfg = b.get("config").filter(|c| c.is_object()).cloned().ok_or_else(|| bad("config (object) is required"))?;
    let r = apply_config(&inst, cfg).await;
    let (details, ok) = match &r {
        Ok((old, new, how)) => {
            let mut changed = Vec::new();
            changed_paths(old, &new["config"], "", &mut changed);
            (json!({"via": how, "changed": changed, "enabled": new["config"]["enabled"]}), true)
        }
        Err(e) => (json!({"error": e.message}), false),
    };
    actor.audit(&app, "skins.config", Some(&id), "[skins]", details, ok);
    let (_, new, how) = r?;
    let dir = inst.cfg.read().dir.clone();
    let effective = effective_of(&new["effective"], &new["config"], &dir);
    Ok(Json(json!({"source": how, "config": new["config"], "warnings": new["warnings"], "effective": effective})))
}

/// `POST /instances/{id}/skins/enabled` `{enabled: true|false|"auto"}` — the master switch
/// (operator). `auto` (the default) = active exactly when `online-mode=false`.
pub async fn set_enabled(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    rust_only(&inst)?;
    not_transitional(&inst)?;
    let enabled = match &b["enabled"] {
        Value::Bool(v) => json!(v),
        Value::String(v) if v.trim().eq_ignore_ascii_case("auto") => json!("auto"),
        _ => return Err(bad("enabled (true, false or \"auto\") is required")),
    };
    let current = match live_client(&inst) {
        Some(c) => c.call("mcrs:skins/config", Value::Null).await.map_err(skins_rpc_error)?["config"].clone(),
        None => {
            let dir = inst.cfg.read().dir.clone();
            tokio::task::spawn_blocking(move || skins::read_config(&dir)).await.map_err(internal)?.map_err(bad)?.redacted().to_json()
        }
    };
    let mut cfg = current;
    cfg["enabled"] = json!(enabled);
    let r = apply_config(&inst, cfg).await;
    actor.audit(
        &app,
        "skins.enabled",
        Some(&id),
        "[skins] enabled",
        json!({"enabled": enabled, "via": r.as_ref().ok().map(|x| x.2)}),
        r.is_ok(),
    );
    let (_, new, how) = r?;
    let dir = inst.cfg.read().dir.clone();
    let effective = effective_of(&new["effective"], &new["config"], &dir);
    Ok(Json(
        json!({"source": how, "enabled": new["config"]["enabled"], "effective": effective, "config": new["config"], "warnings": new["warnings"]}),
    ))
}

fn player_param(p: &str) -> ApiResult<String> {
    if valid_name(p) || (p.len() == 36 && uuid::Uuid::parse_str(p).is_ok()) {
        Ok(p.to_string())
    } else {
        Err(validation("player must be a player name or a hyphenated UUID"))
    }
}

/// Per-player actions need the server: it fetches/signs skins and refreshes online players.
fn need_live(inst: &Instance) -> ApiResult<Arc<crate::rpc::RpcClient>> {
    live_client(inst).ok_or_else(|| conflict("start the server to change skins: skins are fetched, signed and applied by the server"))
}

fn variant(v: Option<&str>) -> ApiResult<Option<&'static str>> {
    match v.map(str::trim) {
        None | Some("") | Some("auto") => Ok(None),
        Some("classic") => Ok(Some("classic")),
        Some("slim") => Ok(Some("slim")),
        Some(_) => Err(validation("variant must be classic or slim")),
    }
}

/// A skin image URL handed to the server (which downloads it with its own SSRF guard).
fn web_url(s: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.len() > 2048 {
        return Err(validation("URL is too long"));
    }
    let u = url::Url::parse(s).map_err(|_| validation("not a valid URL"))?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return Err(validation("only http(s) URLs are accepted"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(validation("credentials in the URL are not allowed"));
    }
    Ok(u.to_string())
}

async fn audited(
    app: &App,
    actor: &Actor,
    id: &str,
    action: &str,
    player: &str,
    details: Value,
    r: Result<Value, ApiError>,
) -> ApiResult<Json<Value>> {
    let mut d = details;
    if let Err(e) = &r {
        d["error"] = json!(e.message);
    }
    actor.audit(app, action, Some(id), player, d, r.is_ok());
    r.map(Json)
}

/// `POST /instances/{id}/skins/players/{player}/set` `{source: "mojang"|"url", value, variant?}`
pub async fn set_skin(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, player)): Path<(String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    rust_only(&inst)?;
    let player = player_param(&player)?;
    let c = need_live(&inst)?;
    let value = b["value"].as_str().unwrap_or("").trim().to_string();
    let var = variant(b["variant"].as_str())?;
    // provider names are configurable: use the server's current names
    let cfg = c.call("mcrs:skins/config", Value::Null).await.map_err(skins_rpc_error)?["config"].clone();
    let (provider, argument, src) = match b["source"].as_str() {
        Some("mojang") => {
            if !valid_name(&value) {
                return Err(validation("Mojang username must be 1-16 characters of A-Z, a-z, 0-9, _"));
            }
            (cfg["providers"]["mojang"]["name"].as_str().unwrap_or("mojang").to_string(), value, "mojang")
        }
        Some("url") => (cfg["providers"]["mineskin"]["name"].as_str().unwrap_or("web").to_string(), web_url(&value)?, "url"),
        _ => return Err(validation("source must be mojang or url")),
    };
    let mut params = json!({"player": player, "provider": provider, "argument": argument});
    if let Some(v) = var {
        params["variant"] = json!(v);
    }
    let r = c.call("mcrs:skins/set", params).await.map_err(skins_rpc_error);
    audited(&app, &actor, &id, "skins.set", &player, json!({"source": src, "argument": argument, "variant": var}), r).await
}

#[derive(Deserialize)]
pub struct UploadQuery {
    variant: Option<String>,
}

/// `POST /instances/{id}/skins/players/{player}/upload?variant=` (raw PNG body, ≤ 1 MiB)
pub async fn upload_skin(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, player)): Path<(String, String)>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    rust_only(&inst)?;
    let player = player_param(&player)?;
    let var = variant(q.variant.as_deref())?;
    if body.len() > mc_skins::png::MAX_SKIN_BYTES {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "skin PNG must be at most 1 MiB"));
    }
    let (w, h) = skins::validate_upload(&body).map_err(validation)?;
    let c = need_live(&inst)?;
    let mut params = json!({"player": player, "png": base64::engine::general_purpose::STANDARD.encode(&body)});
    if let Some(v) = var {
        params["variant"] = json!(v);
    }
    let r = c.call("mcrs:skins/upload", params).await.map_err(skins_rpc_error);
    audited(&app, &actor, &id, "skins.upload", &player, json!({"bytes": body.len(), "width": w, "height": h, "variant": var}), r).await
}

/// `POST /instances/{id}/skins/players/{player}/reset` — back to the player's own skin.
pub async fn reset_skin(State(app): State<Arc<App>>, actor: Actor, Path((id, player)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    rust_only(&inst)?;
    let player = player_param(&player)?;
    let c = need_live(&inst)?;
    let r = c.call("mcrs:skins/reset", json!({"player": player})).await.map_err(skins_rpc_error);
    audited(&app, &actor, &id, "skins.reset", &player, json!({}), r).await
}

/// `POST /instances/{id}/skins/players/{player}/clear` — no skin (default Steve/Alex).
pub async fn clear_skin(State(app): State<Arc<App>>, actor: Actor, Path((id, player)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    rust_only(&inst)?;
    let player = player_param(&player)?;
    let c = need_live(&inst)?;
    let r = c.call("mcrs:skins/set", json!({"player": player, "provider": mc_skins::config::names::EMPTY})).await.map_err(skins_rpc_error);
    audited(&app, &actor, &id, "skins.clear", &player, json!({}), r).await
}

#[derive(Deserialize)]
pub struct FaceQuery {
    url: String,
}

/// `GET /instances/{id}/skins/face?url=` — 8×8 head PNG from an allow-listed texture URL.
pub async fn face(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Query(q): Query<FaceQuery>) -> ApiResult<Response> {
    access(&app, &actor, &id, Perm::View)?;
    skins::canonical_texture_url(&q.url).map_err(bad)?;
    let png = app.textures.face(&q.url).await.map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "texture_error", e))?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=86400, immutable")], png.as_ref().clone())
        .into_response())
}
