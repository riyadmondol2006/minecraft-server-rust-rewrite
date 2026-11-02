//! Handling of management-protocol notifications from a running server.

use std::sync::Arc;

use rusqlite::params;
use serde_json::json;

use crate::app::App;
use crate::db::now;
use crate::instance::{Instance, Status};
use crate::rpc::Notification;

pub async fn handle(app: &Arc<App>, inst: &Arc<Instance>, n: Notification) {
    let id = inst.id();
    let short = n.method.strip_prefix("minecraft:notification/").unwrap_or(&n.method).to_string();
    match short.as_str() {
        "players/joined" | "players/left" => {
            let uuid = n.params["id"].as_str().unwrap_or("").to_string();
            let name = n.params["name"].as_str().unwrap_or("").to_string();
            let joined = short == "players/joined";
            let _ = app.db.with(|c| {
                if joined {
                    c.execute(
                        "INSERT INTO player_sessions(instance_id, uuid, name, joined_at) VALUES(?1,?2,?3,?4)",
                        params![id, uuid, name, now()],
                    )
                } else {
                    c.execute(
                        "UPDATE player_sessions SET left_at=?4 WHERE id = (SELECT id FROM player_sessions
                           WHERE instance_id=?1 AND (uuid=?2 OR name=?3) AND left_at IS NULL ORDER BY joined_at DESC LIMIT 1)",
                        params![id, uuid, name, now()],
                    )
                }
            });
            let rules = inst.cfg.read().alerts.clone();
            let inst_name = inst.cfg.read().name.clone();
            if joined && rules.on_player_join {
                crate::alerts::raise(app, Some(&id), "player_join", "info", &format!("{name} joined {inst_name}")).await;
            }
            if !joined && rules.on_player_leave {
                crate::alerts::raise(app, Some(&id), "player_leave", "info", &format!("{name} left {inst_name}")).await;
            }
        }
        "server/started" => {
            let mut rt = inst.rt.lock();
            if rt.status == Status::Starting {
                rt.status = Status::Running;
                rt.ready_at = Some(now());
            }
            drop(rt);
            app.emit(Some(&id), "status", inst.summary());
        }
        "server/stopping" => {
            let mut rt = inst.rt.lock();
            if rt.status == Status::Running {
                rt.status = Status::Stopping;
            }
            drop(rt);
            app.emit(Some(&id), "status", inst.summary());
        }
        _ => {}
    }
    if n.method == "mcrs:notification/players/updated" {
        // params: {players: [...]} (older builds: the array itself)
        let players = match &n.params {
            serde_json::Value::Array(_) => n.params.clone(),
            v => v.get("players").cloned().unwrap_or(serde_json::Value::Null),
        };
        if players.is_array() {
            app.emit(Some(&id), "players", json!({"source": "mcrs", "players": players}));
        }
        // Not re-broadcast as a raw notification: it can arrive every second.
        return;
    }
    if n.method == "mcrs:notification/pregen/progress" {
        app.emit(Some(&id), "pregen", n.params.clone());
    }
    app.emit(Some(&id), "notification", json!({"method": n.method, "params": n.params}));
}
