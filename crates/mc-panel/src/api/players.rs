//! Online players, kicks, player sessions and allowlist/bans/IP bans/operators — via the
//! management protocol while running, by editing the vanilla JSON files while stopped.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Actor, ApiResult, access, bad, conflict, str_field, unavailable};
use crate::app::App;
use crate::instance::Status;
use crate::players::{self, AddOptions, ListKind};
use crate::rbac::Perm;

pub async fn online(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let c = inst.rpc_client().filter(|_| inst.status() == Status::Running).ok_or_else(|| unavailable("the server is not running"))?;
    Ok(Json(c.call("minecraft:players", Value::Null).await?))
}

pub async fn kick(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Console)?;
    let name = str_field(&b, "name")?;
    let c = inst.rpc_client().ok_or_else(|| unavailable("the server is not running"))?;
    let mut player = json!({"name": name});
    if let Some(u) = b["id"].as_str() {
        player["id"] = json!(u);
    }
    let msg = b["message"].as_str().unwrap_or("Kicked by an operator");
    let r = c.call1("minecraft:players/kick", "kick", json!([{"player": player, "message": {"literal": msg}}])).await;
    actor.audit(&app, "player.kick", Some(&id), name, json!({"message": msg}), r.is_ok());
    Ok(Json(r?))
}

#[derive(Deserialize)]
pub struct SessQuery {
    limit: Option<i64>,
    player: Option<String>,
}

pub async fn sessions(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<SessQuery>,
) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::View)?;
    let rows: Vec<Value> = app.db.with(|c| {
        let mut st = c.prepare(
            "SELECT uuid, name, joined_at, left_at FROM player_sessions WHERE instance_id=?1 AND (?2 IS NULL OR name=?2 OR uuid=?2) ORDER BY joined_at DESC LIMIT ?3",
        )?;
        let v = st
            .query_map(rusqlite::params![id, q.player, q.limit.unwrap_or(200).clamp(1, 5000)], |r| {
                let joined: i64 = r.get(2)?;
                let left: Option<i64> = r.get(3)?;
                Ok(json!({"uuid": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "joined_at": joined, "left_at": left,
                    "duration_secs": left.map(|l| l - joined)}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    })?;
    Ok(Json(json!({"sessions": rows, "note": "recorded from management-protocol join/leave notifications while the panel was connected"})))
}

fn kind(list: &str) -> ApiResult<ListKind> {
    ListKind::parse(list).ok_or_else(|| bad("list must be allowlist, operators, bans or ip_bans"))
}

pub async fn list(State(app): State<Arc<App>>, actor: Actor, Path((id, list)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let k = kind(&list)?;
    if let Some(c) = inst.rpc_client().filter(|_| inst.status() == Status::Running) {
        return Ok(Json(json!({"source": "live", "entries": c.call(k.rpc(), Value::Null).await?})));
    }
    let dir = inst.cfg.read().dir.clone();
    Ok(Json(json!({"source": "file", "file": k.file(), "entries": players::list(&dir, k)})))
}

pub async fn add(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, list)): Path<(String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    let k = kind(&list)?;
    let reason = b["reason"].as_str().map(|s| s.chars().take(256).collect::<String>());
    let expires = b["expires"].as_str().map(str::to_string);
    if let Some(e) = &expires {
        // vanilla accepts an ISO-8601 instant in the protocol; files use "yyyy-MM-dd HH:mm:ss Z" or "forever".
        if e.len() > 64 {
            return Err(bad("invalid expires"));
        }
    }
    let running = inst.status() == Status::Running;
    if let Some(c) = inst.rpc_client().filter(|_| running) {
        let entry = match k {
            ListKind::IpBans => {
                let ip = str_field(&b, "ip")?;
                ip.parse::<std::net::IpAddr>().map_err(|_| bad("invalid IP address"))?;
                let mut e = json!({"ip": ip, "source": format!("panel:{}", actor.user.username)});
                if let Some(r) = &reason {
                    e["reason"] = json!(r);
                }
                if let Some(x) = &expires {
                    e["expires"] = json!(x);
                }
                e
            }
            _ => {
                let name = str_field(&b, "name")?;
                if !players::valid_player_name(name) {
                    return Err(bad("invalid player name"));
                }
                let player = players::player_ref(&inst.cfg.read().dir.clone(), name);
                match k {
                    ListKind::Allowlist => player,
                    ListKind::Operators => {
                        json!({"player": player, "permissionLevel": b["level"].as_i64().unwrap_or(4).clamp(0, 4), "bypassesPlayerLimit": b["bypass_player_limit"].as_bool().unwrap_or(false)})
                    }
                    _ => {
                        let mut e = json!({"player": player, "source": format!("panel:{}", actor.user.username)});
                        if let Some(r) = &reason {
                            e["reason"] = json!(r);
                        }
                        if let Some(x) = &expires {
                            e["expires"] = json!(x);
                        }
                        e
                    }
                }
            }
        };
        let r = c.call1(&format!("{}/add", k.rpc()), "add", json!([entry])).await;
        actor.audit(&app, &format!("players.{list}.add"), Some(&id), &entry.to_string(), json!({"live": true}), r.is_ok());
        return Ok(Json(json!({"source": "live", "entries": r?})));
    }
    if inst.is_alive() {
        return Err(conflict("the server is starting or stopping; try again shortly"));
    }
    let dir = inst.cfg.read().dir.clone();
    let opts = AddOptions {
        reason,
        expires,
        level: b["level"].as_i64(),
        bypass: b["bypass_player_limit"].as_bool(),
        source: format!("panel:{}", actor.user.username),
    };

    let target = match k {
        ListKind::IpBans => {
            let ip = str_field(&b, "ip")?;
            players::add_ip(&dir, ip, &opts).map_err(bad)?;
            ip.to_string()
        }
        _ => {
            let name = str_field(&b, "name")?;
            let (uuid, canonical) = players::resolve(&dir, &app.http, name).await.map_err(bad)?;
            players::add_player(&dir, k, &uuid, &canonical, &opts).map_err(super::internal)?;
            format!("{canonical} ({uuid})")
        }
    };
    actor.audit(&app, &format!("players.{list}.add"), Some(&id), &target, json!({"live": false}), true);
    Ok(Json(json!({"source": "file", "entries": players::list(&dir, k)})))
}

pub async fn remove(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, list)): Path<(String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Players)?;
    let k = kind(&list)?;
    let key = b["ip"].as_str().or(b["name"].as_str()).or(b["id"].as_str()).ok_or_else(|| bad("name, id or ip is required"))?.to_string();
    if let Some(c) = inst.rpc_client().filter(|_| inst.status() == Status::Running) {
        let param = match k {
            ListKind::IpBans => json!([key]),
            _ => {
                let mut p = json!({"name": key});
                if let Some(u) = b["id"].as_str() {
                    p = json!({"id": u, "name": b["name"].as_str().unwrap_or("")});
                }
                json!([p])
            }
        };
        let pname = if k == ListKind::IpBans { "ip" } else { "remove" };
        let r = c.call1(&format!("{}/remove", k.rpc()), pname, param).await;
        actor.audit(&app, &format!("players.{list}.remove"), Some(&id), &key, json!({"live": true}), r.is_ok());
        return Ok(Json(json!({"source": "live", "entries": r?})));
    }
    if inst.is_alive() {
        return Err(conflict("the server is starting or stopping; try again shortly"));
    }
    let dir = inst.cfg.read().dir.clone();
    let changed = players::remove(&dir, k, &key).map_err(super::internal)?;
    actor.audit(&app, &format!("players.{list}.remove"), Some(&id), &key, json!({"live": false}), changed);
    Ok(Json(json!({"source": "file", "removed": changed, "entries": players::list(&dir, k)})))
}
