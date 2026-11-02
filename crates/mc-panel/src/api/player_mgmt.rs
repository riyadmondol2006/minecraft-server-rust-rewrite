//! Player management (docs/panel-players.md): live player table and details, offline player
//! data, and actions (teleport, heal, feed, game mode, give, clear, effects, xp, spawn point,
//! kill, message, kick, bans, ops, allowlist) for both server types.
//!
//! mcrs → `mcrs:players/*` (errors such as "not implemented yet" are passed through);
//! official server → validated console commands with their vanilla feedback, and
//! `/data get entity` replies for reading. Every action is audited per player.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};

use super::{Actor, ApiError, ApiResult, access, bad, conflict, not_found, unavailable, validation};
use crate::app::App;
use crate::db::{now, now_ms};
use crate::instance::{Instance, Kind, Status};
use crate::java_console::{self, Outcome};
use crate::player_actions::{Action, Route, Teleport, humanize, valid_name};
use crate::playerdata;
use crate::rbac::Perm;

/// Most players one bulk action may target.
const MAX_BULK: usize = 100;
/// Java snapshots younger than this are reused (several viewers, one console query each).
const JAVA_CACHE_MS: i64 = 3000;

fn kind(inst: &Instance) -> Kind {
    inst.cfg.read().kind
}

fn running_client(inst: &Instance) -> ApiResult<Arc<crate::rpc::RpcClient>> {
    inst.rpc_client().filter(|_| inst.status() == Status::Running).ok_or_else(|| unavailable("the server is not running"))
}

pub fn world_dir(inst: &Instance) -> std::path::PathBuf {
    let cfg = inst.cfg.read();
    let props = std::fs::read(cfg.properties_path())
        .map(|b| crate::properties::PropertiesFile::parse(&crate::instance::decode_properties(&b)))
        .unwrap_or_default();
    let name = props.get("level-name").filter(|n| crate::props_schema::validate_level_name(n).is_ok()).unwrap_or("world").to_string();
    cfg.dir.join(name)
}

/// Seconds since the open session of each online player started (from join notifications).
fn session_starts(app: &App, id: &str) -> HashMap<String, i64> {
    app.db
        .with(|c| {
            let mut st =
                c.prepare("SELECT uuid, name, MAX(joined_at) FROM player_sessions WHERE instance_id=?1 AND left_at IS NULL GROUP BY uuid")?;
            let rows = st
                .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut m = HashMap::new();
            for (u, n, t) in rows {
                m.insert(u.to_ascii_lowercase(), t);
                m.insert(n.to_ascii_lowercase(), t);
            }
            Ok(m)
        })
        .unwrap_or_default()
}

/// Online players via the management protocol: `[{id, name}]`.
async fn online_list(c: &crate::rpc::RpcClient) -> ApiResult<Vec<(String, String)>> {
    let v = c.call("minecraft:players", Value::Null).await?;
    Ok(v.as_array()
        .map(|a| a.iter().filter_map(|p| Some((p["id"].as_str().unwrap_or("").to_string(), p["name"].as_str()?.to_string()))).collect())
        .unwrap_or_default())
}

async fn op_levels(c: &crate::rpc::RpcClient) -> HashMap<String, i64> {
    let mut m = HashMap::new();
    if let Ok(Value::Array(a)) = c.call("minecraft:operators", Value::Null).await {
        for o in a {
            let lvl = o["permissionLevel"].as_i64().unwrap_or(0);
            if let Some(u) = o["player"]["id"].as_str() {
                m.insert(u.to_ascii_lowercase(), lvl);
            }
            if let Some(n) = o["player"]["name"].as_str() {
                m.insert(n.to_ascii_lowercase(), lvl);
            }
        }
    }
    m
}

/// Details of one online Java player from `/data get entity`.
async fn java_details(inst: &Arc<Instance>, uuid: &str, name: &str, ops: &HashMap<String, i64>, sessions: &HashMap<String, i64>) -> Value {
    let mut v = match java_console::query_entity(inst, name).await {
        Ok(c) => playerdata::details_from_nbt(&c),
        Err(e) => json!({"error": e}),
    };
    let op = ops.get(&uuid.to_ascii_lowercase()).or_else(|| ops.get(&name.to_ascii_lowercase())).copied().unwrap_or(0);
    v["uuid"] = json!(uuid);
    v["name"] = json!(name);
    v["op_level"] = json!(op);
    v["ping_ms"] = Value::Null;
    v["skin"] = Value::Null;
    let since = sessions.get(&uuid.to_ascii_lowercase()).or_else(|| sessions.get(&name.to_ascii_lowercase()));
    v["session_seconds"] = json!(since.map(|t| (now() - t).max(0)));
    v["unsupported"] = json!(["ping_ms", "skin"]);
    v
}

/// `GET /instances/{id}/players/live`
pub async fn live(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let Ok(c) = running_client(&inst) else {
        return Ok(Json(json!({"running": false, "players": []})));
    };
    match kind(&inst) {
        Kind::Rust => {
            let players = c.call("mcrs:players/details", Value::Null).await?;
            Ok(Json(json!({"running": true, "source": "mcrs", "players": players, "at": now_ms()})))
        }
        Kind::Java => {
            if let Some((t, v)) = inst.players_cache.lock().clone()
                && now_ms() - t < JAVA_CACHE_MS
            {
                return Ok(Json(v));
            }
            let list = online_list(&c).await?;
            let ops = op_levels(&c).await;
            let sessions = session_starts(&app, &id);
            let mut players = Vec::new();
            for (uuid, name) in list.iter().take(200) {
                if !valid_name(name) {
                    players.push(json!({"uuid": uuid, "name": name, "error": "name cannot be queried safely on the console"}));
                    continue;
                }
                players.push(java_details(&inst, uuid, name, &ops, &sessions).await);
            }
            let v = json!({"running": true, "source": "java", "players": players, "at": now_ms(),
                "note": "read with `data get entity` on the server console (the replies are hidden in the panel console but appear in the server's own log); ping and skins are not available from the official server"});
            *inst.players_cache.lock() = Some((now_ms(), v.clone()));
            Ok(Json(v))
        }
    }
}

/// Validate a `{player}` path segment (name or UUID).
fn player_ref(p: &str) -> ApiResult<String> {
    if valid_name(p) || uuid::Uuid::parse_str(p).is_ok_and(|_| p.len() == 36) {
        Ok(p.to_string())
    } else {
        Err(bad("player must be a player name or a hyphenated UUID"))
    }
}

/// `GET /instances/{id}/players/online/{player}`
pub async fn detail(State(app): State<Arc<App>>, actor: Actor, Path((id, player)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let player = player_ref(&player)?;
    let c = running_client(&inst)?;
    match kind(&inst) {
        Kind::Rust => {
            let v = c.call("mcrs:players/details", json!({"player": player})).await?;
            v.as_array().and_then(|a| a.first().cloned()).map(Json).ok_or_else(|| not_found("player is not online"))
        }
        Kind::Java => {
            let list = online_list(&c).await?;
            let (uuid, name) = list
                .into_iter()
                .find(|(u, n)| n.eq_ignore_ascii_case(&player) || u.eq_ignore_ascii_case(&player))
                .ok_or_else(|| not_found(format!("{player} is not online")))?;
            if !valid_name(&name) {
                return Err(bad("this player's name cannot be queried safely on the console"));
            }
            let ops = op_levels(&c).await;
            Ok(Json(java_details(&inst, &uuid, &name, &ops, &session_starts(&app, &id)).await))
        }
    }
}

/// `GET /instances/{id}/players/offline`
pub async fn offline(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let world = world_dir(&inst);
    let dir = inst.cfg.read().dir.clone();
    let running = inst.is_alive();
    let (players, truncated) = tokio::task::spawn_blocking(move || {
        let names = playerdata::usercache(&dir);
        playerdata::list_offline(&world, &names)
    })
    .await
    .map_err(super::internal)?;
    Ok(Json(json!({"players": players, "truncated": truncated, "read_only": true, "server_running": running,
        "note": "read from players/data/*.dat (as last saved by the server)"})))
}

/// `GET /instances/{id}/players/offline/{uuid}`
pub async fn offline_detail(State(app): State<Arc<App>>, actor: Actor, Path((id, uuid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let u = uuid::Uuid::parse_str(&uuid).ok().filter(|_| uuid.len() == 36).ok_or_else(|| bad("invalid UUID"))?.to_string();
    let world = world_dir(&inst);
    let dir = inst.cfg.read().dir.clone();
    let u2 = u.clone();
    let (c, names) = tokio::task::spawn_blocking(move || (playerdata::read_player(&world, &u2), playerdata::usercache(&dir)))
        .await
        .map_err(super::internal)?;
    let c = c.map_err(not_found)?;
    let mut v = playerdata::details_from_nbt(&c);
    v["uuid"] = json!(u);
    v["name"] = json!(names.get(&u));
    v["source"] = json!("file");
    v["read_only"] = json!(true);
    Ok(Json(v))
}

/// `GET /meta/items` — item registry (ids from mc-data, names derived from the ids).
pub async fn meta_items(_actor: Actor) -> Json<Value> {
    let r = &mc_data::registries::ITEM;
    let items: Vec<Value> = (0..r.len() as u32)
        .filter_map(|i| r.name_of(i))
        .filter(|n| *n != "minecraft:air")
        .map(|n| json!({"id": n, "name": humanize(n), "max_stack": mc_data::Item::from_name(n).map(|i| i.max_stack_size()).unwrap_or(64)}))
        .collect();
    Json(json!({"items": items}))
}

/// `GET /meta/effects` — mob effect registry.
pub async fn meta_effects(_actor: Actor) -> Json<Value> {
    let r = &mc_data::registries::MOB_EFFECT;
    let effects: Vec<Value> = (0..r.len() as u32).filter_map(|i| r.name_of(i)).map(|n| json!({"id": n, "name": humanize(n)})).collect();
    Json(json!({"effects": effects}))
}

fn result(player: &str, ok: bool, status: &str, message: impl Into<String>) -> Value {
    json!({"player": player, "ok": ok, "status": status, "message": message.into()})
}

fn api_err_result(player: &str, e: ApiError) -> Value {
    let status = if e.code == "unsupported" { "unsupported" } else { "failed" };
    let mut r = result(player, false, status, e.message);
    if let Some(f) = e.fields {
        r["fields"] = f;
    }
    r
}

/// `POST /instances/{id}/players/action` `{action, players: [name…], params, confirm?}`
pub async fn action(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    let name = b["action"].as_str().ok_or_else(|| bad("action is required"))?;
    let params = b.get("params").cloned().unwrap_or(json!({}));
    let act = Action::parse(name, &params).map_err(validation)?;
    let players: Vec<String> = match &b["players"] {
        Value::Array(a) if !a.is_empty() && a.len() <= MAX_BULK => {
            a.iter().map(|v| v.as_str().map(str::to_string)).collect::<Option<_>>().ok_or_else(|| bad("players must be names"))?
        }
        Value::String(s) => vec![s.clone()],
        _ => return Err(bad(format!("players must be a list of 1-{MAX_BULK} player names"))),
    };
    if let Some(bad_name) = players.iter().find(|p| !valid_name(p)) {
        return Err(validation(format!("invalid player name {bad_name:?} (A-Z, a-z, 0-9, _; at most 16)")));
    }
    if act.destructive() && b["confirm"].as_bool() != Some(true) {
        return Err(bad(format!("{} is destructive: send \"confirm\": true", act.name())));
    }
    let c = running_client(&inst)?;
    let k = kind(&inst);
    let online = online_list(&c).await?;
    let find = |n: &str| online.iter().find(|(_, on)| on.eq_ignore_ascii_case(n)).cloned();
    // Java needs the canonical online name for console commands and teleport targets.
    if let (Kind::Java, Action::Teleport(Teleport::ToPlayer(t))) = (k, &act)
        && find(t).is_none()
    {
        return Err(validation(format!("target player {t} is not online")));
    }
    let act = match (k, act) {
        (Kind::Java, Action::Teleport(Teleport::ToPlayer(t))) => Action::Teleport(Teleport::ToPlayer(find(&t).map(|x| x.1).unwrap_or(t))),
        (_, a) => a,
    };
    let spawn = match (&act, k) {
        (Action::Teleport(Teleport::Spawn), Kind::Java) => {
            let w = world_dir(&inst);
            tokio::task::spawn_blocking(move || playerdata::world_spawn(&w)).await.map_err(super::internal)?
        }
        _ => None,
    };
    let source = format!("panel:{}", actor.user.username);
    let mut results = Vec::new();
    for p in &players {
        let on = find(p);
        let canonical = on.as_ref().map(|x| x.1.clone()).unwrap_or_else(|| p.clone());
        let r = if act.needs_online() && on.is_none() {
            result(p, false, "failed", format!("{p} is not online"))
        } else {
            match act.route() {
                Route::Management => {
                    let player = match &on {
                        Some((u, n)) if !u.is_empty() => json!({"id": u, "name": n}),
                        _ => crate::players::player_ref(&inst.cfg.read().dir.clone(), &canonical),
                    };
                    let (method, pname, param) =
                        act.management_call(&player, &source).ok_or_else(|| super::internal("no management call"))?;
                    match c.call1(method, pname, param).await {
                        Ok(_) => result(&canonical, true, "confirmed", "done"),
                        Err(e) => api_err_result(&canonical, e.into()),
                    }
                }
                Route::Gameplay => match k {
                    Kind::Rust => {
                        let (method, param) = act.mcrs_rpc(&canonical).ok_or_else(|| super::internal("no mcrs method"))?;
                        match c.call(method, param).await {
                            Ok(v) => {
                                let note = if v["changed"] == json!(false) { "no change" } else { "done" };
                                result(&canonical, true, "confirmed", note)
                            }
                            Err(e) => api_err_result(&canonical, e.into()),
                        }
                    }
                    Kind::Java => match act.java_commands(&canonical, spawn.as_ref().map(|(d, p)| (d.as_str(), *p))) {
                        Err(e) => result(&canonical, false, "failed", e),
                        Ok(cmds) => {
                            let mut last = result(&canonical, true, "confirmed", "");
                            for cmd in &cmds {
                                last = match java_console::run(&inst, cmd, &actor.user.username).await {
                                    Ok(Outcome::Confirmed(m)) => result(&canonical, true, "confirmed", m),
                                    Ok(Outcome::Failed(m)) => result(&canonical, false, "failed", m),
                                    Ok(Outcome::NoReply) => {
                                        result(&canonical, true, "no_reply", "command sent; the server printed no confirmation")
                                    }
                                    Err(e) => result(&canonical, false, "failed", e),
                                };
                                if last["ok"] == false {
                                    break;
                                }
                            }
                            last
                        }
                    },
                },
            }
        };
        let mut details = act.audit_details();
        details["action"] = json!(act.name());
        details["outcome"] = r["status"].clone();
        details["message"] = r["message"].clone();
        actor.audit(&app, &format!("player.{}", act.name()), Some(&id), &canonical, details, r["ok"] == true);
        results.push(r);
    }
    *inst.players_cache.lock() = None;
    let ok = results.iter().filter(|r| r["ok"] == true).count();
    Ok(Json(json!({"action": act.name(), "ok": ok, "failed": results.len() - ok, "results": results})))
}

/// Refuse writes while the server is starting or stopping.
pub fn not_transitional(inst: &Instance) -> ApiResult<()> {
    if matches!(inst.status(), Status::Starting | Status::Stopping) {
        return Err(conflict("the server is starting or stopping; try again shortly"));
    }
    Ok(())
}
