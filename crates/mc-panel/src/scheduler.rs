//! Cron-scheduled jobs: restart, start, stop, backup, console command, system message, pregen.
//! Cron syntax: 5 fields (min hour dom month dow) or 6 with leading seconds; evaluated in the
//! panel host's local time zone.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use chrono::TimeZone;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::App;
use crate::db::now;

pub const JOB_KINDS: &[&str] = &["restart", "start", "stop", "backup", "command", "message", "pregen"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: i64,
    pub instance_id: String,
    pub name: String,
    pub kind: String,
    pub cron: String,
    pub params: Value,
    pub enabled: bool,
    pub last_run: Option<i64>,
    pub last_status: Option<String>,
    pub last_message: Option<String>,
    pub next_run: Option<i64>,
    pub created_by: String,
}

pub fn parse_cron(expr: &str) -> Result<croner::Cron, String> {
    if expr.len() > 128 {
        return Err("cron expression too long".into());
    }
    croner::Cron::from_str(expr.trim()).map_err(|e| format!("invalid cron expression: {e}"))
}

pub fn next_after(expr: &str, after: i64) -> Option<i64> {
    let c = parse_cron(expr).ok()?;
    let start = chrono::Local.timestamp_opt(after, 0).single()?;
    c.find_next_occurrence(&start, false).ok().map(|d| d.timestamp())
}

pub fn validate_job(kind: &str, cron: &str, params: &Value) -> Result<(), String> {
    if !JOB_KINDS.contains(&kind) {
        return Err(format!("kind must be one of {}", JOB_KINDS.join(", ")));
    }
    parse_cron(cron)?;
    match kind {
        "command" => {
            let c = params["command"].as_str().ok_or("params.command is required")?;
            crate::api::validate_command(c)?;
        }
        "message" => {
            let m = params["message"].as_str().ok_or("params.message is required")?;
            if m.is_empty() || m.len() > 1000 {
                return Err("message must be 1-1000 characters".into());
            }
        }
        "pregen" => {
            params["radius_chunks"].as_u64().filter(|r| (1..=4000).contains(r)).ok_or("params.radius_chunks must be 1..4000")?;
        }
        "backup" => {
            if let Some(s) = params.get("scope").and_then(Value::as_str)
                && s != "world"
                && s != "full"
            {
                return Err("params.scope must be world or full".into());
            }
        }
        _ => {}
    }
    Ok(())
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Job> {
    let cron: String = r.get("cron")?;
    let last_run: Option<i64> = r.get("last_run")?;
    let enabled = r.get::<_, i64>("enabled")? != 0;
    let params: String = r.get("params")?;
    Ok(Job {
        id: r.get("id")?,
        instance_id: r.get("instance_id")?,
        name: r.get("name")?,
        kind: r.get("kind")?,
        next_run: if enabled { next_after(&cron, last_run.unwrap_or_else(now).max(now() - 1)) } else { None },
        cron,
        params: serde_json::from_str(&params).unwrap_or(Value::Null),
        enabled,
        last_run,
        last_status: r.get("last_status")?,
        last_message: r.get("last_message")?,
        created_by: r.get("created_by")?,
    })
}

pub fn list(app: &App, instance_id: Option<&str>) -> Vec<Job> {
    app.db
        .with(|c| {
            let mut st = c.prepare("SELECT * FROM jobs WHERE (?1 IS NULL OR instance_id=?1) ORDER BY id")?;
            let v = st.query_map([instance_id], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap_or_default()
}

/// Execute a job now. Returns a human-readable result.
pub async fn run_job(app: &Arc<App>, job: &Job) -> Result<String, String> {
    let inst = app.instance(&job.instance_id).ok_or("instance no longer exists")?;
    match job.kind.as_str() {
        "restart" => {
            let _g = inst.op.lock().await;
            if let Some(warn) = job.params.get("warn_message").and_then(Value::as_str)
                && let Some(c) = inst.rpc_client()
            {
                let _ =
                    c.call1("minecraft:server/system_message", "message", json!({"message": {"literal": warn}, "overlay": false})).await;
                tokio::time::sleep(Duration::from_secs(job.params["warn_seconds"].as_u64().unwrap_or(10).min(300))).await;
            }
            crate::instance::restart(app, &inst).await
        }
        "start" => {
            let _g = inst.op.lock().await;
            crate::instance::start(app, &inst).await.map(|_| "started".into())
        }
        "stop" => {
            let _g = inst.op.lock().await;
            crate::instance::stop(app, &inst).await
        }
        "backup" => {
            let _g = inst.op.lock().await;
            let scope = job.params.get("scope").and_then(Value::as_str);
            crate::backup::create(app, &inst, "scheduled", &job.name, scope).await.map(|b| format!("backup {} ({} bytes)", b.file, b.size))
        }
        "command" => {
            let cmd = job.params["command"].as_str().unwrap_or_default();
            inst.console.push("cmd", &format!("> {cmd}  (scheduled: {})", job.name), false);
            inst.send_stdin(cmd).await.map(|_| "command sent".into())
        }
        "message" => {
            let c = inst.rpc_client().ok_or("management connection not available")?;
            let msg = job.params["message"].as_str().unwrap_or_default();
            c.call1("minecraft:server/system_message", "message", json!({"message": {"literal": msg}, "overlay": false}))
                .await
                .map(|_| "message sent".into())
                .map_err(|e| e.to_string())
        }
        "pregen" => {
            if inst.cfg.read().kind != crate::instance::Kind::Rust {
                return Err("chunk pre-generation is not supported by the official server".into());
            }
            let c = inst.rpc_client().ok_or("management connection not available")?;
            let p = json!({
                "dimension": job.params.get("dimension").and_then(Value::as_str).unwrap_or("minecraft:overworld"),
                "center_x": job.params["center_x"].as_i64().unwrap_or(0),
                "center_z": job.params["center_z"].as_i64().unwrap_or(0),
                "radius_chunks": job.params["radius_chunks"].as_u64().unwrap_or(32),
            });
            c.call("mcrs:pregen/start", p).await.map(|r| format!("pregen started: {r}")).map_err(|e| e.to_string())
        }
        k => Err(format!("unknown job kind {k}")),
    }
}

pub async fn run_and_record(app: &Arc<App>, job: &Job) {
    let res = run_job(app, job).await;
    let (status, msg) = match &res {
        Ok(m) => ("ok", m.clone()),
        Err(e) => ("error", e.clone()),
    };
    let _ = app.db.with(|c| {
        c.execute("UPDATE jobs SET last_run=?2, last_status=?3, last_message=?4 WHERE id=?1", params![job.id, now(), status, msg])
    });
    crate::audit::record_system(app, "job.run", Some(&job.instance_id), &job.name, json!({"kind": job.kind, "result": msg}), res.is_ok());
    app.emit(Some(&job.instance_id), "job", json!({"id": job.id, "name": job.name, "status": status, "message": msg}));
    if res.is_err() {
        let kind = if job.kind == "backup" { "backup_failed" } else { "job_failed" };
        crate::alerts::raise(app, Some(&job.instance_id), kind, "warning", &format!("Scheduled job '{}' failed: {msg}", job.name)).await;
    }
}

/// Misfire grace window: an occurrence that is more than this many seconds overdue (the panel
/// was down, or the job was disabled at the time) is skipped instead of run late.
pub const MISFIRE_GRACE_SECS: i64 = 60;

#[derive(Debug, PartialEq, Eq)]
pub enum Due {
    No,
    Run,
    /// Every occurrence since `base` is older than the grace window; the value is the first one.
    Missed(i64),
}

/// Whether a job whose previous run (or creation) was at `base` is due at `now`. At most one
/// run per check, however many occurrences passed.
pub fn due(cron: &str, base: i64, now: i64) -> Due {
    let Some(first) = next_after(cron, base) else { return Due::No };
    if first > now {
        return Due::No;
    }
    match next_after(cron, base.max(now - MISFIRE_GRACE_SECS - 1)) {
        Some(n) if n <= now => Due::Run,
        _ => Due::Missed(first),
    }
}

/// One scheduler pass at time `t`. Returns the handles of the jobs it started.
pub fn tick_jobs(app: &Arc<App>, t: i64) -> Vec<tokio::task::JoinHandle<()>> {
    let mut started = Vec::new();
    for job in list(app, None) {
        if !job.enabled {
            continue;
        }
        let epoch_key = format!("job_epoch:{}", job.id);
        let base = match (job.last_run, app.db.kv_get(&epoch_key).and_then(|v| v.parse().ok())) {
            (Some(r), _) => r,
            (None, Some(e)) => e,
            (None, None) => {
                // First sight of the job: occurrences count from now on.
                let _ = app.db.kv_set(&epoch_key, &t.to_string());
                continue;
            }
        };
        match due(&job.cron, base, t) {
            Due::No => {}
            Due::Run => {
                // Mark as run first so a slow job is not started twice.
                let _ = app.db.with(|c| c.execute("UPDATE jobs SET last_run=?2, last_status='running' WHERE id=?1", params![job.id, t]));
                let app2 = app.clone();
                started.push(tokio::spawn(async move { run_and_record(&app2, &job).await }));
            }
            Due::Missed(at) => {
                let when = chrono::Local
                    .timestamp_opt(at, 0)
                    .single()
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| at.to_string());
                let msg = format!("missed run skipped: due at {when}, more than {MISFIRE_GRACE_SECS}s ago (panel down or job disabled)");
                tracing::warn!("job '{}' ({}): {msg}", job.name, job.instance_id);
                let _ = app.db.with(|c| {
                    c.execute("UPDATE jobs SET last_run=?2, last_status='skipped', last_message=?3 WHERE id=?1", params![job.id, t, msg])
                });
                crate::audit::record_system(
                    app,
                    "job.missed",
                    Some(&job.instance_id),
                    &job.name,
                    json!({"kind": job.kind, "due_at": at, "result": msg}),
                    true,
                );
                app.emit(Some(&job.instance_id), "job", json!({"id": job.id, "name": job.name, "status": "skipped", "message": msg}));
            }
        }
    }
    started
}

pub async fn run_scheduler(app: Arc<App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tick.tick().await;
        tick_jobs(&app, now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cron_parsing() {
        assert!(parse_cron("0 4 * * *").is_ok());
        assert!(parse_cron("*/5 * * * *").is_ok());
        assert!(parse_cron("not cron").is_err());
        let base = chrono::Local.with_ymd_and_hms(2026, 1, 1, 3, 59, 0).unwrap().timestamp();
        let n = next_after("0 4 * * *", base).unwrap();
        assert_eq!(n - base, 60);
        assert!(validate_job("command", "0 * * * *", &json!({"command": "say hi"})).is_ok());
        assert!(validate_job("command", "0 * * * *", &json!({"command": "say\nstop"})).is_err());
        assert!(validate_job("nope", "0 * * * *", &json!({})).is_err());
    }

    #[test]
    fn misfire_policy_with_fake_clock() {
        let at = |h, m, s| chrono::Local.with_ymd_and_hms(2026, 3, 10, h, m, s).unwrap().timestamp();
        let daily = "0 4 * * *";
        // last run yesterday-ish (03:00); checks at various "now" values
        assert_eq!(due(daily, at(3, 0, 0), at(3, 59, 59)), Due::No);
        assert_eq!(due(daily, at(3, 0, 0), at(4, 0, 0)), Due::Run);
        assert_eq!(due(daily, at(3, 0, 0), at(4, 1, 0)), Due::Run, "exactly at the grace limit");
        assert_eq!(due(daily, at(3, 0, 0), at(4, 1, 1)), Due::Missed(at(4, 0, 0)));
        // panel down for hours: the 04:00 run is skipped, not run at 09:00
        assert_eq!(due(daily, at(3, 0, 0), at(9, 0, 0)), Due::Missed(at(4, 0, 0)));
        // several missed occurrences, the latest still within grace: one run
        assert_eq!(due("*/10 * * * *", at(3, 0, 0), at(4, 0, 30)), Due::Run);
        assert_eq!(due("*/10 * * * *", at(3, 0, 0), at(4, 5, 0)), Due::Missed(at(3, 10, 0)));
        assert_eq!(due("not cron", at(3, 0, 0), at(9, 0, 0)), Due::No);
    }
}
