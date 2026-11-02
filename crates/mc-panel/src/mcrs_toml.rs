//! `mcrs.toml` engine configuration (Rust instances only). Key reference: docs/mcrs-toml.md.
//! Edits are format-preserving (toml_edit): comments, ordering and unknown sections (e.g.
//! `[skins]`) survive.

use serde::Serialize;
use toml_edit::{DocumentMut, Item, value};

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TKind {
    Int { min: i64, max: i64 },
    Bool,
    Enum { values: &'static [&'static str] },
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct TomlKey {
    /// `section.key`
    pub key: &'static str,
    pub kind: TKind,
    pub default: &'static str,
    pub description: &'static str,
    /// `false` = accepted by mcrs but without effect (labelled in the UI).
    pub effective: bool,
}

pub static KEYS: &[TomlKey] = &[
    TomlKey {
        key: "threads.worker-threads",
        kind: TKind::Int { min: 0, max: 1024 },
        default: "0",
        description: "Async network worker threads (0 = number of CPU cores).",
        effective: true,
    },
    TomlKey {
        key: "threads.chunk-gen-threads",
        kind: TKind::Int { min: 0, max: 1024 },
        default: "0",
        description: "World-generation worker threads (0 = cores - 1, at least 1).",
        effective: true,
    },
    TomlKey {
        key: "threads.io-threads",
        kind: TKind::Int { min: 1, max: 64 },
        default: "2",
        description: "Region-file IO threads.",
        effective: true,
    },
    TomlKey {
        key: "threads.lighting-threads",
        kind: TKind::Int { min: 0, max: 1024 },
        default: "0",
        description: "Light-engine worker threads. Accepted but NOT effective: mcrs lights on the tick thread and shares the worker pool.",
        effective: false,
    },
    TomlKey {
        key: "cache.chunk-cache-size",
        kind: TKind::Int { min: 0, max: 1_000_000 },
        default: "4096",
        description: "Chunks kept in memory after they leave every player's view.",
        effective: true,
    },
    TomlKey {
        key: "cache.region-cache-size",
        kind: TKind::Int { min: 8, max: 65536 },
        default: "256",
        description: "Open region file handles kept cached.",
        effective: true,
    },
    TomlKey {
        key: "storage.compression-level",
        kind: TKind::Int { min: 1, max: 9 },
        default: "6",
        description: "Deflate level for chunk data (algorithm comes from region-file-compression).",
        effective: true,
    },
    TomlKey {
        key: "storage.network-compression-level",
        kind: TKind::Int { min: 1, max: 9 },
        default: "6",
        description: "zlib level for compressed packets.",
        effective: true,
    },
    TomlKey {
        key: "limits.view-distance-cap",
        kind: TKind::Int { min: 2, max: 64 },
        default: "32",
        description: "Upper bound for view-distance / simulation-distance (vanilla: 32; mcrs allows up to 64).",
        effective: true,
    },
    TomlKey {
        key: "limits.max-pregen-radius",
        kind: TKind::Int { min: 1, max: 100_000 },
        default: "4000",
        description: "Largest radius (in chunks) accepted by mcrs:pregen/start.",
        effective: true,
    },
    TomlKey {
        key: "metrics.enabled",
        kind: TKind::Bool,
        default: "true",
        description: "Serve mcrs:metrics over the management protocol.",
        effective: true,
    },
    TomlKey {
        key: "world.bonus-chest",
        kind: TKind::Bool,
        default: "false",
        description: "Place a bonus chest at spawn when mcrs creates a new world (vanilla `generateBonusChest`).",
        effective: true,
    },
    TomlKey {
        key: "skins.enabled",
        kind: TKind::Bool,
        default: "true",
        description: "Built-in skin restoring: true, false or \"auto\" (see docs/skins.md; edit it on the Skins page).",
        effective: true,
    },
];

pub fn find(key: &str) -> Option<&'static TomlKey> {
    KEYS.iter().find(|k| k.key == key)
}

pub fn parse(text: &str) -> Result<DocumentMut, String> {
    if text.len() > 1 << 20 {
        return Err("mcrs.toml is too large".into());
    }
    text.parse::<DocumentMut>().map_err(|e| format!("invalid TOML: {e}"))
}

/// Current value of a dotted key as a JSON value (None if unset).
pub fn get(doc: &DocumentMut, key: &str) -> Option<serde_json::Value> {
    let (sec, k) = key.split_once('.')?;
    let item = doc.get(sec)?.get(k)?;
    let v = item.as_value()?;
    Some(if let Some(i) = v.as_integer() {
        serde_json::json!(i)
    } else if let Some(b) = v.as_bool() {
        serde_json::json!(b)
    } else if let Some(s) = v.as_str() {
        serde_json::json!(s)
    } else if let Some(f) = v.as_float() {
        serde_json::json!(f)
    } else {
        serde_json::Value::String(v.to_string())
    })
}

pub fn validate(key: &str, v: &serde_json::Value) -> Result<(), String> {
    let def = find(key).ok_or_else(|| format!("unknown key {key}"))?;
    // The skins master switch is tri-state (`true`, `false` or "auto", see docs/skins.md).
    if key == "skins.enabled" && v.as_str() == Some("auto") {
        return Ok(());
    }
    match def.kind {
        TKind::Int { min, max } => {
            let n = v.as_i64().ok_or("must be an integer")?;
            if n < min || n > max {
                return Err(format!("must be between {min} and {max}"));
            }
        }
        TKind::Bool => {
            v.as_bool().ok_or("must be true or false")?;
        }
        TKind::Enum { values } => {
            let s = v.as_str().ok_or("must be a string")?;
            if !values.contains(&s) {
                return Err(format!("must be one of {}", values.join(", ")));
            }
        }
    }
    Ok(())
}

/// Apply validated changes (`null` removes the key, restoring the engine default).
pub fn apply(doc: &mut DocumentMut, changes: &serde_json::Map<String, serde_json::Value>) -> Result<(), Vec<(String, String)>> {
    let errors: Vec<(String, String)> =
        changes.iter().filter(|(_, v)| !v.is_null()).filter_map(|(k, v)| validate(k, v).err().map(|e| (k.clone(), e))).collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    for (k, v) in changes {
        let Some((sec, key)) = k.split_once('.') else { continue };
        if v.is_null() {
            if let Some(t) = doc.get_mut(sec).and_then(Item::as_table_like_mut) {
                t.remove(key);
            }
            continue;
        }
        if doc.get(sec).is_none() {
            doc[sec] = toml_edit::table();
        }
        let val = if let Some(i) = v.as_i64() {
            value(i)
        } else if let Some(b) = v.as_bool() {
            value(b)
        } else {
            value(v.as_str().unwrap_or_default())
        };
        doc[sec][key] = val;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_comments_and_unknown_sections() {
        let src = "# engine tuning\n[threads]\nio-threads = 2 # keep low\n\n[skins]\nenabled = true\nmineskin-key = \"x\"\n";
        let mut doc = parse(src).unwrap();
        let mut ch = serde_json::Map::new();
        ch.insert("threads.io-threads".into(), serde_json::json!(4));
        ch.insert("limits.view-distance-cap".into(), serde_json::json!(48));
        apply(&mut doc, &ch).unwrap();
        let out = doc.to_string();
        assert!(out.contains("# engine tuning"));
        assert!(out.contains("io-threads = 4"));
        assert!(out.contains("mineskin-key = \"x\""));
        assert!(out.contains("view-distance-cap = 48"));
        assert_eq!(get(&parse(&out).unwrap(), "limits.view-distance-cap"), Some(serde_json::json!(48)));
        let mut bad = serde_json::Map::new();
        bad.insert("limits.view-distance-cap".into(), serde_json::json!(65));
        assert!(apply(&mut doc, &bad).is_err());
        assert!(validate("skins.enabled", &serde_json::json!("auto")).is_ok());
        assert!(validate("skins.enabled", &serde_json::json!("maybe")).is_err());
        assert!(!find("threads.lighting-threads").unwrap().effective);
        assert!(find("world.bonus-chest").is_some());
    }
}
