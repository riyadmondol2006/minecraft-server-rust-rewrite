//! Minecraft Server Management Protocol: JSON-RPC 2.0 over WebSocket (vanilla
//! `server/jsonrpc/ManagementServer`, `security/AuthenticationHandler`).
//!
//! Auth: `Authorization: Bearer <secret>`, or `Sec-WebSocket-Protocol: minecraft-v1,<secret>` from
//! an allowed Origin. TLS (`management-server-tls-enabled=true`) needs a Java keystore and is not
//! implemented; the server refuses to start the endpoint in that case.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tracing::{debug, error, info, warn};

use crate::shared::{GameMsg, RpcError, Shared};

const SUBPROTOCOL: &str = "minecraft-v1";

pub async fn run(shared: Arc<Shared>) {
    let (enabled, host, port, tls) = {
        let p = shared.props.read();
        (p.management_server_enabled, p.management_server_host.clone(), p.management_server_port, p.management_server_tls_enabled)
    };
    if !enabled {
        return;
    }
    if tls {
        error!(
            "unimplemented: management server TLS (Java keystore). Set management-server-tls-enabled=false to use plain ws://; the management server is NOT running"
        );
        return;
    }
    let listener = match TcpListener::bind((host.as_str(), port)).await {
        Ok(l) => l,
        Err(e) => {
            error!("Failed to bind management server on {host}:{port}: {e}");
            return;
        }
    };
    let addr = listener.local_addr().map(|a| a.to_string()).unwrap_or_default();
    info!("Json-RPC Management connection listening on ws://{addr}");
    tokio::spawn(heartbeat(shared.clone()));
    loop {
        let Ok((stream, peer)) = listener.accept().await else { continue };
        let shared = shared.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(shared, stream, peer).await {
                debug!("management connection {peer}: {e}");
            }
        });
    }
}

/// vanilla: status heartbeat notification every `status-heartbeat-interval` seconds (0 = off).
async fn heartbeat(shared: Arc<Shared>) {
    loop {
        let secs = shared.props.read().status_heartbeat_interval;
        if secs <= 0 {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        }
        tokio::time::sleep(Duration::from_secs(secs as u64)).await;
        shared.notify("minecraft:notification/server/status", json!({ "status": status_snapshot(&shared) }));
    }
}

fn status_snapshot(shared: &Shared) -> Value {
    let players: Vec<Value> = shared.online.read().iter().map(|p| json!({ "id": p.id.to_string(), "name": p.name })).collect();
    json!({
        "players": players,
        "started": shared.started.load(std::sync::atomic::Ordering::Relaxed),
        "version": { "name": mc_data::GAME_VERSION, "protocol": mc_protocol::PROTOCOL_VERSION },
    })
}

fn unauthorized(reason: &str) -> ErrorResponse {
    let body = format!("{{\"error\":\"Unauthorized\",\"message\":\"{reason}\"}}");
    let mut r = ErrorResponse::new(Some(body));
    *r.status_mut() = StatusCode::UNAUTHORIZED;
    r.headers_mut().insert("Content-Type", HeaderValue::from_static("application/json"));
    r
}

/// Constant-time comparison (vanilla uses `MessageDigest.isEqual`).
fn key_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// The handshake callback's error type is fixed by tungstenite's `Callback` trait.
#[allow(clippy::result_large_err)]
async fn handle(shared: Arc<Shared>, stream: TcpStream, peer: SocketAddr) -> anyhow::Result<()> {
    let (secret, origins) = {
        let p = shared.props.read();
        let origins: HashSet<String> = p.management_server_allowed_origins.split(',').map(|s| s.trim().to_owned()).collect();
        (p.management_server_secret.clone(), origins)
    };
    let callback = |req: &Request, mut resp: Response| -> Result<Response, ErrorResponse> {
        let h = req.headers();
        if let Some(auth) = h.get("authorization").and_then(|v| v.to_str().ok())
            && let Some(token) = auth.strip_prefix("Bearer ")
        {
            return if key_eq(token.trim(), &secret) { Ok(resp) } else { Err(unauthorized("Invalid API key")) };
        }
        if let Some(proto) = h.get("sec-websocket-protocol").and_then(|v| v.to_str().ok())
            && let Some(token) = proto.strip_prefix("minecraft-v1,")
        {
            let origin = h.get("origin").and_then(|v| v.to_str().ok()).unwrap_or("");
            if origin.is_empty() || !origins.contains(origin) {
                return Err(unauthorized("Origin Not Allowed"));
            }
            if !key_eq(token.trim(), &secret) {
                return Err(unauthorized("Invalid API key"));
            }
            resp.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static(SUBPROTOCOL));
            return Ok(resp);
        }
        Err(unauthorized("Missing API key"))
    };
    let ws = match tokio_tungstenite::accept_hdr_async(stream, callback).await {
        Ok(ws) => ws,
        Err(e) => {
            debug!("Authentication rejected for connection with ip {}: {e}", peer.ip());
            return Ok(());
        }
    };
    info!("Management client connected from {peer}");
    let (mut sink, mut source) = ws.split();
    let mut notifications = shared.notify.subscribe();
    loop {
        tokio::select! {
            msg = source.next() => {
                let Some(msg) = msg else { break };
                let msg = msg?;
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Binary(b) => String::from_utf8_lossy(&b).to_string(),
                    Message::Ping(p) => { sink.send(Message::Pong(p)).await?; continue; }
                    Message::Close(_) => break,
                    _ => continue,
                };
                if let Some(reply) = process(&shared, &text).await {
                    sink.send(Message::Text(reply.to_string().into())).await?;
                }
            }
            n = notifications.recv() => {
                match n {
                    Ok((method, params)) => {
                        // vanilla notifications carry positional params
                        let mut obj = json!({ "jsonrpc": "2.0", "method": method });
                        if params.as_object().is_some_and(|o| !o.is_empty()) {
                            let v: Vec<Value> = params.as_object().unwrap().values().cloned().collect();
                            obj["params"] = Value::Array(v);
                        }
                        sink.send(Message::Text(obj.to_string().into())).await?;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => warn!("management client lagged {n} notifications"),
                    Err(_) => break,
                }
            }
        }
    }
    Ok(())
}

fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message });
    if let Some(d) = data.filter(|d| d.as_str() != Some("")) {
        e["data"] = d;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": e })
}

async fn process(shared: &Arc<Shared>, text: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Some(error(Value::Null, -32700, "Parse error", Some(Value::String(e.to_string())))),
    };
    if let Value::Array(batch) = req {
        let mut out = Vec::new();
        for r in batch {
            if let Some(v) = call(shared, r).await {
                out.push(v);
            }
        }
        return (!out.is_empty()).then_some(Value::Array(out));
    }
    call(shared, req).await
}

async fn call(shared: &Arc<Shared>, req: Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let Some(method) = req.get("method").and_then(|m| m.as_str()).map(str::to_owned) else {
        return Some(error(id.unwrap_or(Value::Null), -32600, "Invalid Request", None));
    };
    let params = req.get("params").cloned().unwrap_or(Value::Array(vec![]));
    let started = std::time::Instant::now();
    let result = if method == "rpc.discover" {
        Ok(discovery())
    } else if method == "mcrs:metrics" && shared.engine.metrics.enabled {
        // served off the tick thread so it stays responsive under load
        Ok(shared.metrics.snapshot())
    } else if method.starts_with("mcrs:skins/") {
        // provider fetches are slow: run here and only hop onto the tick thread to apply
        crate::game::skins::rpc(shared.clone(), &method, params).await
    } else {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if shared.to_game.send(GameMsg::Rpc { method: method.clone(), params, reply: tx }).is_err() {
            Err(RpcError::internal("server is stopping"))
        } else {
            match tokio::time::timeout(Duration::from_secs(30), rx).await {
                Ok(Ok(r)) => r,
                _ => Err(RpcError::internal("timed out waiting for the server thread")),
            }
        }
    };
    // logging: method + outcome + duration, never the params (skins config may hold API keys)
    match &result {
        Err(e) => warn!("Management call {method} failed ({}): {}", e.code, e.message.chars().take(300).collect::<String>()),
        Ok(_) if method != "mcrs:metrics" && method != "minecraft:server/status" => {
            debug!("Management call {method} ok in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0)
        }
        Ok(_) => {}
    }
    let id = id?; // notifications get no response
    Some(match result {
        Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
        Err(e) => {
            let msg = match e.code {
                -32601 => "Method not found",
                -32602 => "Invalid params",
                -32600 => "Invalid Request",
                _ => "Internal error",
            };
            // structured data (e.g. field errors) when given, else the human-readable message
            error(id, e.code, msg, Some(e.data.unwrap_or(Value::String(e.message))))
        }
    })
}

/// Method names served by mcrs (vanilla `minecraft:*` plus `mcrs:*` extensions).
pub const METHODS: &[&str] = &[
    "minecraft:allowlist",
    "minecraft:allowlist/set",
    "minecraft:allowlist/add",
    "minecraft:allowlist/remove",
    "minecraft:allowlist/clear",
    "minecraft:bans",
    "minecraft:bans/set",
    "minecraft:bans/add",
    "minecraft:bans/remove",
    "minecraft:bans/clear",
    "minecraft:ip_bans",
    "minecraft:ip_bans/set",
    "minecraft:ip_bans/add",
    "minecraft:ip_bans/remove",
    "minecraft:ip_bans/clear",
    "minecraft:players",
    "minecraft:players/kick",
    "minecraft:operators",
    "minecraft:operators/set",
    "minecraft:operators/add",
    "minecraft:operators/remove",
    "minecraft:operators/clear",
    "minecraft:server/status",
    "minecraft:server/save",
    "minecraft:server/stop",
    "minecraft:server/system_message",
    "minecraft:serversettings/autosave",
    "minecraft:serversettings/autosave/set",
    "minecraft:serversettings/difficulty",
    "minecraft:serversettings/difficulty/set",
    "minecraft:serversettings/enforce_allowlist",
    "minecraft:serversettings/enforce_allowlist/set",
    "minecraft:serversettings/use_allowlist",
    "minecraft:serversettings/use_allowlist/set",
    "minecraft:serversettings/max_players",
    "minecraft:serversettings/max_players/set",
    "minecraft:serversettings/pause_when_empty_seconds",
    "minecraft:serversettings/pause_when_empty_seconds/set",
    "minecraft:serversettings/player_idle_timeout",
    "minecraft:serversettings/player_idle_timeout/set",
    "minecraft:serversettings/allow_flight",
    "minecraft:serversettings/allow_flight/set",
    "minecraft:serversettings/motd",
    "minecraft:serversettings/motd/set",
    "minecraft:serversettings/spawn_protection_radius",
    "minecraft:serversettings/spawn_protection_radius/set",
    "minecraft:serversettings/force_game_mode",
    "minecraft:serversettings/force_game_mode/set",
    "minecraft:serversettings/game_mode",
    "minecraft:serversettings/game_mode/set",
    "minecraft:serversettings/view_distance",
    "minecraft:serversettings/view_distance/set",
    "minecraft:serversettings/simulation_distance",
    "minecraft:serversettings/simulation_distance/set",
    "minecraft:serversettings/accept_transfers",
    "minecraft:serversettings/accept_transfers/set",
    "minecraft:serversettings/status_heartbeat_interval",
    "minecraft:serversettings/status_heartbeat_interval/set",
    "minecraft:serversettings/operator_user_permission_level",
    "minecraft:serversettings/operator_user_permission_level/set",
    "minecraft:serversettings/hide_online_players",
    "minecraft:serversettings/hide_online_players/set",
    "minecraft:serversettings/status_replies",
    "minecraft:serversettings/status_replies/set",
    "minecraft:serversettings/entity_broadcast_range",
    "minecraft:serversettings/entity_broadcast_range/set",
    "minecraft:gamerules",
    "minecraft:gamerules/update",
    "mcrs:metrics",
    "mcrs:perf/report",
    "mcrs:pregen/start",
    "mcrs:pregen/status",
    "mcrs:pregen/pause",
    "mcrs:pregen/resume",
    "mcrs:pregen/cancel",
    "mcrs:players/details",
    "mcrs:players/teleport",
    "mcrs:players/heal",
    "mcrs:players/feed",
    "mcrs:players/effects/give",
    "mcrs:players/effects/clear",
    "mcrs:players/gamemode",
    "mcrs:players/give",
    "mcrs:players/clear",
    "mcrs:players/xp",
    "mcrs:players/spawnpoint",
    "mcrs:players/kill",
    "mcrs:players/message",
    "mcrs:skins/config",
    "mcrs:skins/config/set",
    "mcrs:skins/get",
    "mcrs:skins/set",
    "mcrs:skins/upload",
    "mcrs:skins/reset",
    "mcrs:skins/list",
];

/// Minimal OpenRPC discovery document (method names only; parameter schemas follow vanilla).
fn discovery() -> Value {
    json!({
        "openrpc": "1.3.2",
        "info": { "title": "Minecraft Server JSON-RPC (mcrs)", "version": "3.1.0" },
        "methods": METHODS.iter().map(|m| json!({ "name": m })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq() {
        assert!(key_eq("abc", "abc"));
        assert!(!key_eq("abd", "abc"));
        assert!(!key_eq("", ""));
        assert!(!key_eq("ab", "abc"));
    }
}
