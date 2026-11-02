//! Live updates over WebSocket: console lines, status, metrics, notifications, alerts, pregen.
//!
//! Client → server: `{"subscribe": ["<instance id>", ...]}` (or `["*"]` for all visible).
//! Server → client: `{"instance", "kind", "ts", "data"}` events (see app::Event), filtered by the
//! user's per-instance access. Console backlog is sent on subscribe.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{Value, json};

use super::{Actor, ApiResult, effective, forbidden, same_origin};
use crate::app::App;

pub async fn handler(
    State(app): State<Arc<App>>,
    actor: Actor,
    headers: HeaderMap,
    uri: axum::http::Uri,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    // Cross-site WebSocket hijacking protection (cookies would otherwise be sent).
    if actor.session_hash.is_some() && !same_origin(&headers, &uri) {
        return Err(forbidden("cross-origin WebSocket rejected"));
    }
    Ok(ws.max_message_size(64 * 1024).on_upgrade(move |socket| run(app, actor, socket)))
}

async fn run(app: Arc<App>, actor: Actor, mut socket: WebSocket) {
    let mut rx = app.events.subscribe();
    let mut subs: HashSet<String> = HashSet::new();
    let mut all = false;
    let mut recheck = tokio::time::interval(Duration::from_secs(30));
    recheck.tick().await;
    let _ = socket.send(Message::Text(json!({"kind": "hello", "data": {"user": actor.user.username}}).to_string().into())).await;
    loop {
        tokio::select! {
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                let Message::Text(t) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                if let Some(list) = v["subscribe"].as_array() {
                    subs.clear();
                    all = false;
                    for s in list.iter().filter_map(Value::as_str).take(256) {
                        if s == "*" { all = true; continue; }
                        if effective(&app, &actor, s).is_some() {
                            subs.insert(s.to_string());
                        }
                    }
                    // Backlog for explicitly subscribed instances.
                    let after = v["console_after"].as_u64().unwrap_or(0);
                    for id in &subs {
                        if let Some(inst) = app.instance(id) {
                            let lines = inst.console.backlog(after, 1000);
                            let ev = json!({"instance": id, "kind": "console_backlog", "data": lines, "status": inst.summary()});
                            if socket.send(Message::Text(ev.to_string().into())).await.is_err() { return; }
                        }
                    }
                }
            }
            ev = rx.recv() => {
                let ev = match ev {
                    Ok(e) => e,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        let _ = socket.send(Message::Text(json!({"kind": "lagged", "data": n}).to_string().into())).await;
                        continue;
                    }
                    Err(_) => break,
                };
                let visible = match &ev.instance {
                    None => true,
                    Some(id) => (all || subs.contains(id) || matches!(ev.kind, "status" | "alert")) && effective(&app, &actor, id).is_some(),
                };
                // Console lines only for explicitly subscribed instances.
                if !visible || (ev.kind == "console" && !ev.instance.as_ref().is_some_and(|i| subs.contains(i))) {
                    continue;
                }
                if socket.send(Message::Text(serde_json::to_string(&ev).unwrap_or_default().into())).await.is_err() {
                    break;
                }
            }
            _ = recheck.tick() => {
                // Revoked sessions / disabled users lose their live feed too.
                let still = match &actor.session_hash {
                    Some(h) => app.db.with(|c| c.query_row("SELECT COUNT(*) FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id_hash=?1 AND u.disabled=0 AND s.expires_at > ?2", rusqlite::params![h, crate::db::now()], |r| r.get::<_, i64>(0))).unwrap_or(0) > 0,
                    None => crate::auth::get_user(&app.db, actor.user.id).is_some_and(|u| !u.disabled),
                };
                if !still {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            }
        }
    }
}
