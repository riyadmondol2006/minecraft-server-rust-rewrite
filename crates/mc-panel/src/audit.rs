//! Audit log of every mutating action.

use rusqlite::params;
use serde::Serialize;
use serde_json::Value;

use crate::app::App;
use crate::db::now;

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub id: i64,
    pub ts: i64,
    pub user_id: Option<i64>,
    pub username: String,
    pub ip: String,
    pub action: String,
    pub instance_id: Option<String>,
    pub target: String,
    pub details: Value,
    pub success: bool,
}

/// Secrets never go into the audit log.
fn redact(mut v: Value) -> Value {
    if let Value::Object(m) = &mut v {
        for (k, val) in m.iter_mut() {
            let kl = k.to_ascii_lowercase();
            if kl.contains("password") || kl.contains("secret") || kl.contains("token") || kl == "code" || kl == "recovery_code" {
                *val = Value::String("[redacted]".into());
            } else {
                *val = redact(val.take());
            }
        }
    }
    v
}

#[allow(clippy::too_many_arguments)]
pub fn record(
    app: &App,
    user_id: Option<i64>,
    username: &str,
    ip: &str,
    action: &str,
    instance: Option<&str>,
    target: &str,
    details: Value,
    success: bool,
) {
    let details = redact(details).to_string();
    let details: String = details.chars().take(8000).collect();
    let _ = app.db.with(|c| {
        c.execute(
            "INSERT INTO audit(ts,user_id,username,ip,action,instance_id,target,details,success) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![now(), user_id, username, ip, action, instance, target, details, success as i64],
        )
    });
}

pub fn record_system(app: &App, action: &str, instance: Option<&str>, target: &str, details: Value, success: bool) {
    record(app, None, "system", "", action, instance, target, details, success);
}

pub struct Query {
    pub limit: i64,
    pub before_id: Option<i64>,
    pub user: Option<String>,
    pub action: Option<String>,
    pub instance: Option<String>,
    pub restrict_user_id: Option<i64>,
}

pub fn query(app: &App, q: &Query) -> Vec<Entry> {
    app.db
        .with(|c| {
            let mut st = c.prepare(
                "SELECT id,ts,user_id,username,ip,action,instance_id,target,details,success FROM audit
                 WHERE (?1 IS NULL OR id < ?1) AND (?2 IS NULL OR username = ?2) AND (?3 IS NULL OR action LIKE ?3 || '%')
                   AND (?4 IS NULL OR instance_id = ?4) AND (?5 IS NULL OR user_id = ?5)
                 ORDER BY id DESC LIMIT ?6",
            )?;
            let v = st
                .query_map(params![q.before_id, q.user, q.action, q.instance, q.restrict_user_id, q.limit.clamp(1, 1000)], |r| {
                    let d: String = r.get(8)?;
                    Ok(Entry {
                        id: r.get(0)?,
                        ts: r.get(1)?,
                        user_id: r.get(2)?,
                        username: r.get(3)?,
                        ip: r.get(4)?,
                        action: r.get(5)?,
                        instance_id: r.get(6)?,
                        target: r.get(7)?,
                        details: serde_json::from_str(&d).unwrap_or(Value::Null),
                        success: r.get::<_, i64>(9)? != 0,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redacts() {
        let v = redact(serde_json::json!({"username": "a", "password": "p", "nested": {"api_token": "t"}}));
        assert_eq!(v["password"], "[redacted]");
        assert_eq!(v["nested"]["api_token"], "[redacted]");
        assert_eq!(v["username"], "a");
    }
}
