//! Management protocol methods that need game state (vanilla `server/jsonrpc/methods/*`),
//! executed on the tick thread. Params may be positional (`[x]`) or named (`{"name": x}`) like
//! vanilla's `IncomingRpcMethod`.

use serde_json::{Value, json};
use uuid::Uuid;

use super::Game;
use super::world::RuleValue;
use crate::config::lists::{IpBan, PlayerBan, now_string};
use crate::config::properties::{Difficulty, GameMode};
use crate::shared::RpcError;

type R = Result<Value, RpcError>;

/// vanilla: single-param methods accept `[value]` or `{"<name>": value}`.
fn param(params: &Value, name: &str) -> Option<Value> {
    match params {
        Value::Array(a) if a.len() == 1 => Some(a[0].clone()),
        Value::Object(o) => o.get(name).cloned(),
        _ => None,
    }
}

fn req(params: &Value, name: &str) -> Result<Value, RpcError> {
    param(params, name).ok_or_else(|| RpcError::invalid_params(format!("missing parameter '{name}'")))
}

fn player_json(id: &Uuid, name: &str) -> Value {
    json!({ "id": id.to_string(), "name": name })
}

/// Resolve a `player` object ({id?, name?}) to (uuid, name).
fn resolve_player(g: &Game, v: &Value) -> Result<(Uuid, String), RpcError> {
    let id = v.get("id").and_then(|x| x.as_str()).and_then(|s| Uuid::parse_str(s).ok());
    let name = v.get("name").and_then(|x| x.as_str()).map(str::to_owned);
    if let Some(id) = id {
        let name = name
            .or_else(|| g.players.iter().find(|p| p.profile.id == id).map(|p| p.profile.name.clone()))
            .or_else(|| g.shared.lists.lock().usercache.entries.iter().find(|e| e.uuid == id.to_string()).map(|e| e.name.clone()))
            .unwrap_or_default();
        return Ok((id, name));
    }
    let Some(name) = name else { return Err(RpcError::invalid_params("player needs id or name")) };
    if let Some(p) = g.players.iter().find(|p| p.profile.name.eq_ignore_ascii_case(&name)) {
        return Ok((p.profile.id, p.profile.name.clone()));
    }
    if let Some((id, n)) = g.shared.lists.lock().usercache.by_name(&name) {
        return Ok((id, n));
    }
    if !g.shared.props.read().online_mode && mc_protocol::profile::is_valid_player_name(&name) {
        return Ok((mc_protocol::profile::offline_uuid(&name), name));
    }
    Err(RpcError::invalid_params(format!("unknown player {name}")))
}

fn players_list(g: &Game, key: &str) -> Result<Vec<Value>, RpcError> {
    Ok(match key {
        "allowlist" => g.shared.lists.lock().whitelist.entries.iter().map(|e| json!({ "id": e.uuid, "name": e.name })).collect(),
        _ => Vec::new(),
    })
}

fn bans_json(g: &Game) -> Value {
    Value::Array(
        g.shared
            .lists
            .lock()
            .banned_players
            .entries
            .iter()
            .map(|b| json!({ "player": { "id": b.uuid, "name": b.name }, "reason": b.reason, "source": b.source, "expires": b.expires }))
            .collect(),
    )
}

fn ip_bans_json(g: &Game) -> Value {
    Value::Array(
        g.shared
            .lists
            .lock()
            .banned_ips
            .entries
            .iter()
            .map(|b| json!({ "ip": b.ip, "reason": b.reason, "source": b.source, "expires": b.expires }))
            .collect(),
    )
}

fn ops_json(g: &Game) -> Value {
    Value::Array(
        g.shared
            .lists
            .lock()
            .ops
            .entries
            .iter()
            .map(|o| {
                json!({ "player": { "id": o.uuid, "name": o.name }, "permissionLevel": o.level, "bypassesPlayerLimit": o.bypasses_player_limit })
            })
            .collect(),
    )
}

pub fn rule_json(key: &str, v: &RuleValue) -> Value {
    match v {
        RuleValue::Bool(b) => json!({ "type": "boolean", "key": key, "value": b }),
        RuleValue::Int(i) => json!({ "type": "integer", "key": key, "value": i }),
    }
}

pub fn server_state(g: &Game) -> Value {
    json!({
        "players": g.players.iter().map(|p| player_json(&p.profile.id, &p.profile.name)).collect::<Vec<_>>(),
        "started": true,
        "version": { "name": mc_data::GAME_VERSION, "protocol": mc_protocol::PROTOCOL_VERSION },
    })
}

/// vanilla `message` schema → component (literal, or translatable with string params).
fn message_component(v: &Value) -> mc_protocol::Component {
    if let Some(l) = v.get("literal").and_then(|x| x.as_str()) {
        return mc_protocol::Component::text(l.to_owned());
    }
    if let Some(k) = v.get("translatable").and_then(|x| x.as_str()) {
        let args = v
            .get("translatableParams")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(|s| mc_protocol::Component::text(s.to_owned())).collect())
            .unwrap_or_default();
        return mc_protocol::Component::translatable(k, args);
    }
    mc_protocol::Component::text(String::new())
}

fn kick_online(g: &mut Game, id: &Uuid, reason: mc_protocol::Component) -> bool {
    if let Some(i) = g.players.iter().position(|p| p.profile.id == *id) {
        g.players[i].out.disconnect(reason.clone());
        g.remove_player(i, &reason.to_plain());
        true
    } else {
        false
    }
}

fn save_lists(g: &Game) {
    let _ = g.shared.lists.lock().save_all();
}

/// Persist one server.properties change (mutable settings).
fn set_prop(g: &mut Game, key: &str, value: String) {
    let mut p = g.shared.props.write();
    p.set(key, &value);
    let _ = p.store(&g.shared.dir.join("server.properties"));
}

macro_rules! setting {
    ($g:expr, $method:expr, $params:expr, $key:literal, $field:ident, $pname:literal, $rname:literal, bool) => {{
        if $method.ends_with("/set") {
            let v = req(&$params, $pname)?.as_bool().ok_or_else(|| RpcError::invalid_params("expected boolean"))?;
            set_prop($g, $key, v.to_string());
        }
        Ok(Value::from($g.shared.props.read().$field))
    }};
    ($g:expr, $method:expr, $params:expr, $key:literal, $field:ident, $pname:literal, $rname:literal, int) => {{
        if $method.ends_with("/set") {
            let v = req(&$params, $pname)?.as_i64().ok_or_else(|| RpcError::invalid_params("expected integer"))?;
            set_prop($g, $key, v.to_string());
        }
        Ok(Value::from($g.shared.props.read().$field))
    }};
}

pub fn handle(g: &mut Game, method: &str, params: Value) -> R {
    match method {
        // ---- allowlist ----
        "minecraft:allowlist" => Ok(Value::Array(players_list(g, "allowlist")?)),
        "minecraft:allowlist/set" | "minecraft:allowlist/add" | "minecraft:allowlist/remove" => {
            let pname = match method {
                "minecraft:allowlist/set" => "players",
                "minecraft:allowlist/add" => "add",
                _ => "remove",
            };
            let arr = req(&params, pname)?;
            let list = arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))?;
            let resolved: Vec<(Uuid, String)> = list.iter().map(|v| resolve_player(g, v)).collect::<Result<_, _>>()?;
            {
                let mut l = g.shared.lists.lock();
                if method.ends_with("/set") {
                    l.whitelist.entries.clear();
                }
                for (id, name) in &resolved {
                    if method.ends_with("/remove") {
                        l.whitelist.remove(id);
                    } else {
                        l.whitelist.add(id, name);
                    }
                }
            }
            for (id, name) in &resolved {
                g.shared.notify(
                    if method.ends_with("/remove") {
                        "minecraft:notification/allowlist/removed"
                    } else {
                        "minecraft:notification/allowlist/added"
                    },
                    json!({ "player": player_json(id, name) }),
                );
            }
            save_lists(g);
            enforce_allowlist(g);
            Ok(Value::Array(players_list(g, "allowlist")?))
        }
        "minecraft:allowlist/clear" => {
            g.shared.lists.lock().whitelist.entries.clear();
            save_lists(g);
            enforce_allowlist(g);
            Ok(Value::Array(vec![]))
        }
        // ---- bans ----
        "minecraft:bans" => Ok(bans_json(g)),
        "minecraft:bans/set" | "minecraft:bans/add" => {
            let pname = if method.ends_with("/set") { "bans" } else { "add" };
            let arr = req(&params, pname)?;
            let list = arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))?.clone();
            if method.ends_with("/set") {
                g.shared.lists.lock().banned_players.entries.clear();
            }
            for b in &list {
                let (id, name) = resolve_player(g, b.get("player").unwrap_or(&Value::Null))?;
                let ban = PlayerBan {
                    uuid: id.to_string(),
                    name: name.clone(),
                    created: now_string(),
                    source: b.get("source").and_then(|s| s.as_str()).unwrap_or("Management server").to_owned(),
                    expires: b.get("expires").and_then(|s| s.as_str()).unwrap_or("forever").to_owned(),
                    reason: b.get("reason").and_then(|s| s.as_str()).unwrap_or("Banned by an operator.").to_owned(),
                };
                g.shared.lists.lock().banned_players.add(ban);
                g.shared.notify("minecraft:notification/bans/added", json!({ "player": player_json(&id, &name) }));
                kick_online(g, &id, mc_protocol::Component::translatable("multiplayer.disconnect.banned", vec![]));
            }
            save_lists(g);
            Ok(bans_json(g))
        }
        "minecraft:bans/remove" => {
            let arr = req(&params, "remove")?;
            for v in arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))? {
                let (id, name) = resolve_player(g, v)?;
                if g.shared.lists.lock().banned_players.remove(&id) {
                    g.shared.notify("minecraft:notification/bans/removed", json!({ "player": player_json(&id, &name) }));
                }
            }
            save_lists(g);
            Ok(bans_json(g))
        }
        "minecraft:bans/clear" => {
            g.shared.lists.lock().banned_players.entries.clear();
            save_lists(g);
            Ok(bans_json(g))
        }
        // ---- ip bans ----
        "minecraft:ip_bans" => Ok(ip_bans_json(g)),
        "minecraft:ip_bans/set" | "minecraft:ip_bans/add" => {
            let pname = if method.ends_with("/set") { "banlist" } else { "add" };
            let arr = req(&params, pname)?;
            let list = arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))?.clone();
            if method.ends_with("/set") {
                g.shared.lists.lock().banned_ips.entries.clear();
            }
            for b in &list {
                // incoming_ip_ban may name an online player instead of an ip
                let ip = match b.get("ip").and_then(|s| s.as_str()) {
                    Some(ip) => ip.to_owned(),
                    None => {
                        let (id, _) = resolve_player(g, b.get("player").unwrap_or(&Value::Null))?;
                        g.players
                            .iter()
                            .find(|p| p.profile.id == id)
                            .map(|p| p.addr.ip().to_string())
                            .ok_or_else(|| RpcError::invalid_params("player is not online"))?
                    }
                };
                if ip.parse::<std::net::IpAddr>().is_err() {
                    return Err(RpcError::invalid_params(format!("invalid ip {ip}")));
                }
                let ban = IpBan {
                    ip: ip.clone(),
                    created: now_string(),
                    source: b.get("source").and_then(|s| s.as_str()).unwrap_or("Management server").to_owned(),
                    expires: b.get("expires").and_then(|s| s.as_str()).unwrap_or("forever").to_owned(),
                    reason: b.get("reason").and_then(|s| s.as_str()).unwrap_or("Banned by an operator.").to_owned(),
                };
                let notif = json!({ "ip": ban.ip, "reason": ban.reason, "source": ban.source, "expires": ban.expires });
                g.shared.lists.lock().banned_ips.add(ban);
                g.shared.notify("minecraft:notification/ip_bans/added", json!({ "player": notif }));
                let victims: Vec<Uuid> = g.players.iter().filter(|p| p.addr.ip().to_string() == ip).map(|p| p.profile.id).collect();
                for v in victims {
                    kick_online(g, &v, mc_protocol::Component::translatable("multiplayer.disconnect.ip_banned", vec![]));
                }
            }
            save_lists(g);
            Ok(ip_bans_json(g))
        }
        "minecraft:ip_bans/remove" => {
            let arr = req(&params, "ip")?;
            for v in arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array of ips"))? {
                if let Some(ip) = v.as_str()
                    && g.shared.lists.lock().banned_ips.remove(ip)
                {
                    g.shared.notify("minecraft:notification/ip_bans/removed", json!({ "player": ip }));
                }
            }
            save_lists(g);
            Ok(ip_bans_json(g))
        }
        "minecraft:ip_bans/clear" => {
            g.shared.lists.lock().banned_ips.entries.clear();
            save_lists(g);
            Ok(ip_bans_json(g))
        }
        // ---- players ----
        "minecraft:players" => Ok(Value::Array(g.players.iter().map(|p| player_json(&p.profile.id, &p.profile.name)).collect())),
        "minecraft:players/kick" => {
            let arr = req(&params, "kick")?;
            let mut kicked = Vec::new();
            for k in arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))?.clone() {
                let (id, name) = resolve_player(g, k.get("player").unwrap_or(&Value::Null))?;
                let reason = k
                    .get("message")
                    .map(message_component)
                    .unwrap_or_else(|| mc_protocol::Component::translatable("multiplayer.disconnect.kicked", vec![]));
                if kick_online(g, &id, reason) {
                    kicked.push(player_json(&id, &name));
                }
            }
            Ok(Value::Array(kicked))
        }
        // ---- operators ----
        "minecraft:operators" => Ok(ops_json(g)),
        "minecraft:operators/set" | "minecraft:operators/add" => {
            let pname = if method.ends_with("/set") { "operators" } else { "add" };
            let arr = req(&params, pname)?;
            let default_level = g.shared.props.read().op_permission_level;
            if method.ends_with("/set") {
                g.shared.lists.lock().ops.entries.clear();
            }
            for o in arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))?.clone() {
                let (id, name) = resolve_player(g, o.get("player").unwrap_or(&Value::Null))?;
                let level = o.get("permissionLevel").and_then(|v| v.as_i64()).map(|v| v as i32).unwrap_or(default_level);
                if !(0..=4).contains(&level) {
                    return Err(RpcError::invalid_params("permissionLevel must be 0..4"));
                }
                let bypass = o.get("bypassesPlayerLimit").and_then(|v| v.as_bool()).unwrap_or(false);
                g.shared.lists.lock().ops.add(&id, &name, level, bypass);
                g.shared.notify("minecraft:notification/operators/added", json!({ "player": player_json(&id, &name) }));
                if let Some(i) = g.players.iter().position(|p| p.profile.id == id) {
                    super::commands::refresh_permissions(g, i, level);
                }
            }
            save_lists(g);
            Ok(ops_json(g))
        }
        "minecraft:operators/remove" => {
            let arr = req(&params, "remove")?;
            for v in arr.as_array().ok_or_else(|| RpcError::invalid_params("expected array"))?.clone() {
                let (id, name) = resolve_player(g, &v)?;
                if g.shared.lists.lock().ops.remove(&id) {
                    g.shared.notify("minecraft:notification/operators/removed", json!({ "player": player_json(&id, &name) }));
                    if let Some(i) = g.players.iter().position(|p| p.profile.id == id) {
                        super::commands::refresh_permissions(g, i, 0);
                    }
                }
            }
            save_lists(g);
            Ok(ops_json(g))
        }
        "minecraft:operators/clear" => {
            let ids: Vec<Uuid> = g.shared.lists.lock().ops.entries.iter().filter_map(|e| Uuid::parse_str(&e.uuid).ok()).collect();
            g.shared.lists.lock().ops.entries.clear();
            for id in ids {
                if let Some(i) = g.players.iter().position(|p| p.profile.id == id) {
                    super::commands::refresh_permissions(g, i, 0);
                }
            }
            save_lists(g);
            Ok(ops_json(g))
        }
        // ---- server ----
        "minecraft:server/status" => Ok(server_state(g)),
        "minecraft:server/save" => {
            let flush = param(&params, "flush").and_then(|v| v.as_bool()).unwrap_or(false);
            g.save_all(flush, true);
            Ok(Value::Bool(true))
        }
        "minecraft:server/stop" => {
            g.stopping = true;
            Ok(Value::Bool(true))
        }
        "minecraft:server/system_message" => {
            let m = req(&params, "message")?;
            let c = m.get("message").map(message_component).unwrap_or_else(|| mc_protocol::Component::text(""));
            let overlay = m.get("overlay").and_then(|v| v.as_bool()).unwrap_or(false);
            let pkt = mc_protocol::packets::play::SystemChat { content: c, overlay };
            match m.get("receivingPlayers").and_then(|v| v.as_array()) {
                Some(rs) => {
                    let mut sent = false;
                    for r in rs {
                        let (id, _) = resolve_player(g, r)?;
                        if let Some(p) = g.players.iter().find(|p| p.profile.id == id) {
                            p.send(&pkt);
                            sent = true;
                        }
                    }
                    Ok(Value::Bool(sent))
                }
                None => {
                    g.broadcast(&pkt);
                    Ok(Value::Bool(true))
                }
            }
        }
        // ---- settings ----
        "minecraft:serversettings/autosave" | "minecraft:serversettings/autosave/set" => {
            if method.ends_with("/set") {
                g.autosave_enabled = req(&params, "enable")?.as_bool().ok_or_else(|| RpcError::invalid_params("expected boolean"))?;
            }
            Ok(Value::Bool(g.autosave_enabled))
        }
        "minecraft:serversettings/difficulty" | "minecraft:serversettings/difficulty/set" => {
            if method.ends_with("/set") {
                let s = req(&params, "difficulty")?;
                let d = s.as_str().and_then(Difficulty::parse).ok_or_else(|| RpcError::invalid_params("bad difficulty"))?;
                g.world.difficulty = d;
                let locked = g.world.difficulty_locked;
                g.broadcast(&mc_protocol::packets::play::ChangeDifficulty { difficulty: d as i32, locked });
                set_prop(g, "difficulty", d.name().into());
            }
            Ok(Value::String(g.world.difficulty.name().into()))
        }
        "minecraft:serversettings/enforce_allowlist" | "minecraft:serversettings/enforce_allowlist/set" => {
            let r = setting!(g, method, params, "enforce-whitelist", enforce_whitelist, "enforce", "enforced", bool);
            enforce_allowlist(g);
            r
        }
        "minecraft:serversettings/use_allowlist" | "minecraft:serversettings/use_allowlist/set" => {
            let r = setting!(g, method, params, "white-list", white_list, "use", "used", bool);
            enforce_allowlist(g);
            r
        }
        "minecraft:serversettings/max_players" | "minecraft:serversettings/max_players/set" => {
            setting!(g, method, params, "max-players", max_players, "max", "max", int)
        }
        "minecraft:serversettings/pause_when_empty_seconds" | "minecraft:serversettings/pause_when_empty_seconds/set" => {
            setting!(g, method, params, "pause-when-empty-seconds", pause_when_empty_seconds, "seconds", "seconds", int)
        }
        "minecraft:serversettings/player_idle_timeout" | "minecraft:serversettings/player_idle_timeout/set" => {
            setting!(g, method, params, "player-idle-timeout", player_idle_timeout, "seconds", "seconds", int)
        }
        "minecraft:serversettings/allow_flight" | "minecraft:serversettings/allow_flight/set" => {
            setting!(g, method, params, "allow-flight", allow_flight, "allow", "allowed", bool)
        }
        "minecraft:serversettings/motd" | "minecraft:serversettings/motd/set" => {
            if method.ends_with("/set") {
                let m = req(&params, "message")?.as_str().ok_or_else(|| RpcError::invalid_params("expected string"))?.to_owned();
                set_prop(g, "motd", m);
            }
            Ok(Value::String(g.shared.props.read().motd.clone()))
        }
        "minecraft:serversettings/spawn_protection_radius" | "minecraft:serversettings/spawn_protection_radius/set" => {
            setting!(g, method, params, "spawn-protection", spawn_protection, "radius", "radius", int)
        }
        "minecraft:serversettings/force_game_mode" | "minecraft:serversettings/force_game_mode/set" => {
            setting!(g, method, params, "force-gamemode", force_gamemode, "force", "forced", bool)
        }
        "minecraft:serversettings/game_mode" | "minecraft:serversettings/game_mode/set" => {
            if method.ends_with("/set") {
                let m = req(&params, "mode")?;
                let gm = m.as_str().and_then(GameMode::parse).ok_or_else(|| RpcError::invalid_params("bad game mode"))?;
                g.world.default_game_mode = gm;
                set_prop(g, "gamemode", gm.name().into());
                if g.shared.props.read().force_gamemode {
                    for i in 0..g.players.len() {
                        super::commands::set_game_mode(g, i, gm);
                    }
                }
            }
            Ok(Value::String(g.world.default_game_mode.name().into()))
        }
        "minecraft:serversettings/view_distance" | "minecraft:serversettings/view_distance/set" => {
            if method.ends_with("/set") {
                let d = req(&params, "distance")?.as_i64().ok_or_else(|| RpcError::invalid_params("expected integer"))? as i32;
                let d = d.clamp(2, g.shared.engine.limits.view_distance_cap.clamp(2, super::MAX_VIEW_DISTANCE));
                set_prop(g, "view-distance", d.to_string());
                g.view_distance = d;
                g.broadcast(&mc_protocol::packets::play::SetChunkCacheRadius { radius: d });
                for i in 0..g.players.len() {
                    g.update_view(i);
                }
            }
            Ok(Value::from(g.view_distance))
        }
        "minecraft:serversettings/simulation_distance" | "minecraft:serversettings/simulation_distance/set" => {
            if method.ends_with("/set") {
                let d = req(&params, "distance")?.as_i64().ok_or_else(|| RpcError::invalid_params("expected integer"))? as i32;
                let d = d.clamp(2, g.shared.engine.limits.view_distance_cap.clamp(2, super::MAX_VIEW_DISTANCE));
                set_prop(g, "simulation-distance", d.to_string());
                g.simulation_distance = d;
                g.broadcast(&mc_protocol::packets::play::SetSimulationDistance { distance: d });
            }
            Ok(Value::from(g.simulation_distance))
        }
        "minecraft:serversettings/accept_transfers" | "minecraft:serversettings/accept_transfers/set" => {
            setting!(g, method, params, "accepts-transfers", accepts_transfers, "accept", "accepted", bool)
        }
        "minecraft:serversettings/status_heartbeat_interval" | "minecraft:serversettings/status_heartbeat_interval/set" => {
            setting!(g, method, params, "status-heartbeat-interval", status_heartbeat_interval, "seconds", "seconds", int)
        }
        "minecraft:serversettings/operator_user_permission_level" | "minecraft:serversettings/operator_user_permission_level/set" => {
            setting!(g, method, params, "op-permission-level", op_permission_level, "level", "level", int)
        }
        "minecraft:serversettings/hide_online_players" | "minecraft:serversettings/hide_online_players/set" => {
            setting!(g, method, params, "hide-online-players", hide_online_players, "hide", "hidden", bool)
        }
        "minecraft:serversettings/status_replies" | "minecraft:serversettings/status_replies/set" => {
            setting!(g, method, params, "enable-status", enable_status, "enable", "enabled", bool)
        }
        "minecraft:serversettings/entity_broadcast_range" | "minecraft:serversettings/entity_broadcast_range/set" => {
            setting!(
                g,
                method,
                params,
                "entity-broadcast-range-percentage",
                entity_broadcast_range_percentage,
                "percentage_points",
                "percentage_points",
                int
            )
        }
        // ---- game rules ----
        "minecraft:gamerules" => Ok(Value::Array(g.world.rules.rules.iter().map(|(k, v)| rule_json(k, v)).collect())),
        "minecraft:gamerules/update" => {
            let r = req(&params, "gamerule")?;
            let key = r.get("key").and_then(|k| k.as_str()).ok_or_else(|| RpcError::invalid_params("missing key"))?;
            let key = mc_registry::qualified(key);
            let val = match (g.world.rules.get(&key), r.get("value")) {
                (Some(RuleValue::Bool(_)), Some(Value::Bool(b))) => RuleValue::Bool(*b),
                (Some(RuleValue::Int(_)), Some(Value::Number(n))) => {
                    RuleValue::Int(n.as_i64().ok_or_else(|| RpcError::invalid_params("bad integer"))? as i32)
                }
                (None, _) => return Err(RpcError::invalid_params(format!("unknown game rule {key}"))),
                _ => return Err(RpcError::invalid_params("value type does not match rule")),
            };
            g.world.rules.set(&key, val).map_err(RpcError::invalid_params)?;
            let out = rule_json(&key, g.world.rules.get(&key).unwrap());
            g.shared.notify("minecraft:notification/gamerules/updated", json!({ "gamerule": out }));
            Ok(out)
        }
        // ---- mcrs extensions ----
        "mcrs:metrics" if !g.shared.engine.metrics.enabled => {
            Err(RpcError::not_found("mcrs:metrics is disabled in mcrs.toml ([metrics] enabled = false)"))
        }
        "mcrs:metrics" => Ok(g.shared.metrics.snapshot()),
        "mcrs:perf/report" => Ok(super::perf_report::report(g)), // feature D
        m if m.starts_with("mcrs:pregen/") => super::pregen::rpc(g, m, &params),
        m if m.starts_with("mcrs:players/") => super::admin::rpc(g, m, &params),
        _ => Err(RpcError::not_found(format!("Method not found: {method}"))),
    }
}

/// vanilla: MinecraftServer.kickUnlistedPlayers when enforce-whitelist is on.
fn enforce_allowlist(g: &mut Game) {
    let (use_wl, enforce) = {
        let p = g.shared.props.read();
        (p.white_list, p.enforce_whitelist)
    };
    if !(use_wl && enforce) {
        return;
    }
    let victims: Vec<Uuid> = {
        let props = g.shared.props.read();
        let lists = g.shared.lists.lock();
        g.players.iter().filter(|p| !crate::net::login::is_whitelisted(&props, &lists, &p.profile.id)).map(|p| p.profile.id).collect()
    };
    for id in victims {
        kick_online(g, &id, mc_protocol::Component::translatable("multiplayer.disconnect.not_whitelisted", vec![]));
    }
}
