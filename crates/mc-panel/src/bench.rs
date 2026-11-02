//! Benchmark results (`bench-results/*.json`, schema in docs/bench-results-schema.md).

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

pub const SCHEMA: &str = "mcrs-bench/1";
const MAX_FILE: u64 = 16 << 20;

#[derive(Serialize)]
pub struct BenchFile {
    pub file: String,
    pub ok: bool,
    pub error: Option<String>,
    pub suite: Option<String>,
    pub title: Option<String>,
    pub timestamp: Option<String>,
    pub metrics: usize,
}

/// Validate structure; returns a list of problems (empty = valid).
pub fn validate(v: &Value) -> Vec<String> {
    let mut p = Vec::new();
    if v["schema"].as_str() != Some(SCHEMA) {
        p.push(format!("schema must be \"{SCHEMA}\""));
    }
    if v["suite"].as_str().is_none_or(str::is_empty) {
        p.push("suite (string) is required".into());
    }
    match v["metrics"].as_array() {
        None => p.push("metrics (array) is required".into()),
        Some(ms) => {
            for (i, m) in ms.iter().enumerate() {
                if m["name"].as_str().is_none() {
                    p.push(format!("metrics[{i}].name is required"));
                }
                if !matches!(m["better"].as_str(), Some("higher" | "lower")) {
                    p.push(format!("metrics[{i}].better must be \"higher\" or \"lower\""));
                }
                for side in ["java", "rust"] {
                    let s = &m[side];
                    if !s.is_null() && !s.is_object() {
                        p.push(format!("metrics[{i}].{side} must be an object or null"));
                    }
                    if s.is_object() && !(s["value"].is_number() || s["value"].is_null()) {
                        p.push(format!("metrics[{i}].{side}.value must be a number or null"));
                    }
                }
            }
        }
    }
    p
}

pub fn read(path: &Path) -> Result<Value, String> {
    let m = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !m.is_file() || m.len() > MAX_FILE {
        return Err("not a regular file or larger than 16 MiB".into());
    }
    let v: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?).map_err(|e| format!("invalid JSON: {e}"))?;
    Ok(v)
}

pub fn list(dir: &Path) -> Vec<BenchFile> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    let mut names: Vec<String> =
        rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".json")).collect();
    names.sort();
    for n in names {
        match read(&dir.join(&n)) {
            Ok(v) => {
                let probs = validate(&v);
                out.push(BenchFile {
                    file: n,
                    ok: probs.is_empty(),
                    error: (!probs.is_empty()).then(|| probs.join("; ")),
                    suite: v["suite"].as_str().map(str::to_string),
                    title: v["title"].as_str().map(str::to_string),
                    timestamp: v["timestamp"].as_str().map(str::to_string),
                    metrics: v["metrics"].as_array().map_or(0, Vec::len),
                })
            }
            Err(e) => out.push(BenchFile { file: n, ok: false, error: Some(e), suite: None, title: None, timestamp: None, metrics: 0 }),
        }
    }
    out
}

/// Comparison for one metric: ratio rust/java and which side is better.
pub fn compare(m: &Value) -> Value {
    let j = m["java"]["value"].as_f64();
    let r = m["rust"]["value"].as_f64();
    let higher = m["better"].as_str() == Some("higher");
    match (j, r) {
        (Some(j), Some(r)) if j != 0.0 => {
            let ratio = r / j;
            let winner = if (r > j) == higher && r != j {
                "rust"
            } else if r == j {
                "tie"
            } else {
                "java"
            };
            json!({"ratio": ratio, "winner": winner})
        }
        _ => json!({"ratio": null, "winner": null}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_and_compare() {
        let ok = json!({"schema": SCHEMA, "suite": "s", "metrics": [{"name": "tps", "better": "higher", "java": {"value": 19.0}, "rust": {"value": 20.0}}]});
        assert!(validate(&ok).is_empty());
        assert_eq!(compare(&ok["metrics"][0])["winner"], "rust");
        let lower = json!({"name": "mspt", "better": "lower", "java": {"value": 30.0}, "rust": {"value": 10.0}});
        assert_eq!(compare(&lower)["winner"], "rust");
        let missing = json!({"name": "x", "better": "lower", "java": {"value": 30.0}, "rust": null});
        assert!(compare(&missing)["winner"].is_null());
        assert!(!validate(&json!({"suite": "s"})).is_empty());
    }
}
