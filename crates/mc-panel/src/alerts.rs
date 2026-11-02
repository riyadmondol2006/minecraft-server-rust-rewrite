//! Alerts: stored in SQLite, pushed to the UI, optionally delivered to webhooks
//! (Discord or generic JSON). Threshold rules are evaluated on each metrics sample.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use rusqlite::params;
use serde_json::{Value, json};

use crate::app::App;
use crate::db::now;
use crate::instance::Instance;

const COOLDOWN_SECS: i64 = 600;

#[derive(Default)]
struct RuleState {
    low_tps_streak: u32,
    last_fired: HashMap<&'static str, i64>,
}

static STATE: LazyLock<Mutex<HashMap<String, RuleState>>> = LazyLock::new(Default::default);

pub const ALERT_KINDS: &[&str] =
    &["crash", "tps_low", "memory_high", "disk_low", "player_join", "player_leave", "job_failed", "backup_failed", "test"];

/// Record and deliver an alert.
pub async fn raise(app: &Arc<App>, instance: Option<&str>, kind: &'static str, severity: &str, message: &str) {
    let ts = now();
    let id = app
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO alerts(ts, instance_id, kind, severity, message) VALUES(?1,?2,?3,?4,?5)",
                params![ts, instance, kind, severity, message],
            )?;
            // Keep the table bounded.
            c.execute("DELETE FROM alerts WHERE id <= (SELECT MAX(id) FROM alerts) - 20000", [])?;
            Ok(c.last_insert_rowid())
        })
        .unwrap_or(0);
    let payload = json!({"id": id, "ts": ts, "instance": instance, "kind": kind, "severity": severity, "message": message});
    app.emit(instance, "alert", payload.clone());
    deliver_webhooks(app, kind, payload);
}

fn deliver_webhooks(app: &Arc<App>, kind: &str, payload: Value) {
    let hooks: Vec<(i64, String, String, String)> = app
        .db
        .with(|c| {
            let mut st = c.prepare("SELECT id, url, kind, events FROM webhooks WHERE enabled=1")?;
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap_or_default();
    for (id, url, hook_kind, events) in hooks {
        let events: Vec<String> = serde_json::from_str(&events).unwrap_or_default();
        if !(events.is_empty() || events.iter().any(|e| e == "*" || e == kind)) {
            continue;
        }
        let app2 = app.clone();
        let payload = payload.clone();
        tokio::spawn(async move {
            let status = send_webhook(&app2.http, &url, &hook_kind, &payload).await;
            let _ = app2.db.with(|c| c.execute("UPDATE webhooks SET last_status=?2 WHERE id=?1", params![id, status]));
        });
    }
}

pub async fn send_webhook(http: &reqwest::Client, url: &str, kind: &str, p: &Value) -> String {
    let body = if kind == "discord" {
        let sev = p["severity"].as_str().unwrap_or("info");
        let inst = p["instance"].as_str().unwrap_or("panel");
        let msg: String = p["message"].as_str().unwrap_or("").chars().take(1800).collect();
        json!({"username": "mcrs-panel", "content": format!("**[{sev}] {inst}** — {msg}"), "allowed_mentions": {"parse": []}})
    } else {
        json!({"source": "mcrs-panel", "event": p})
    };
    match http.post(url).json(&body).timeout(std::time::Duration::from_secs(10)).send().await {
        Ok(r) => format!("{} at {}", r.status(), now()),
        Err(e) => format!("error: {e}"),
    }
}

fn fire_once(state: &mut RuleState, key: &'static str) -> bool {
    let t = now();
    let last = state.last_fired.get(key).copied().unwrap_or(0);
    if t - last >= COOLDOWN_SECS {
        state.last_fired.insert(key, t);
        true
    } else {
        false
    }
}

/// Evaluate threshold rules against a fresh sample.
pub async fn evaluate(app: &Arc<App>, inst: &Arc<Instance>, sample: &Value) {
    let (id, name, rules) = {
        let c = inst.cfg.read();
        (c.id.clone(), c.name.clone(), c.alerts.clone())
    };
    let mut fire: Vec<(&'static str, &'static str, String)> = Vec::new();
    {
        let mut all = STATE.lock();
        let st = all.entry(id.clone()).or_default();
        if let (Some(th), Some(tps)) = (rules.tps_below, sample["tps"].as_f64()) {
            if tps < th {
                st.low_tps_streak += 1;
                if st.low_tps_streak >= rules.tps_samples.max(1) && fire_once(st, "tps_low") {
                    fire.push(("tps_low", "warning", format!("{name}: TPS {tps:.1} below {th} for {} samples", st.low_tps_streak)));
                }
            } else {
                st.low_tps_streak = 0;
            }
        }
        if let (Some(th), Some(rss)) = (rules.memory_above_mb, sample["rss_bytes"].as_u64())
            && rss / (1 << 20) > th
            && fire_once(st, "memory_high")
        {
            fire.push(("memory_high", "warning", format!("{name}: memory {} MB above {th} MB", rss >> 20)));
        }
        if let (Some(th), Some(free)) = (rules.disk_free_below_mb, sample["disk_free_bytes"].as_u64())
            && free / (1 << 20) < th
            && fire_once(st, "disk_low")
        {
            fire.push(("disk_low", "critical", format!("{name}: only {} MB free on the instance disk (threshold {th} MB)", free >> 20)));
        }
    }
    for (kind, sev, msg) in fire {
        raise(app, Some(&id), kind, sev, &msg).await;
    }
}
