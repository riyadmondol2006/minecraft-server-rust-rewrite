//! Per-player skin files, byte-compatible with the SkinRestorer mod.
//!
//! File: `<dir>/<uuid>.json`, written like Gson's pretty printer (2-space indent, `"key": value`,
//! nulls omitted, HTML-safe escapes such as `=` for `=`, no trailing newline), keys in
//! record order `provider, argument, variant, value, originalValue`, then `version`:
//!
//! ```json
//! {
//!   "provider": "mojang",
//!   "argument": "Notch",
//!   "value": { "name": "textures", "value": "...=", "signature": "..." },
//!   "originalValue": { ... },
//!   "version": 1
//! }
//! ```
//!
//! `variant` is the Java enum name (`"CLASSIC"` / `"SLIM"`); both cases are accepted on read.
//! Missing `version` means 1 (`JsonMigrator.detectVersion`); there are no migrations yet so
//! the current version is 1 and newer files are refused (treated as unreadable).

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde_json::Value;
use uuid::Uuid;

use crate::error::SkinError;
use crate::property::{Property, skin_properties_equal};
use crate::value::{SkinValue, SkinVariant};

/// Newest file version this crate reads and the one it writes.
pub const CURRENT_VERSION: i64 = 1;
/// Skin files are a few KiB; anything larger is not ours.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// Upper bound of the in-memory cache (entries are evicted oldest-first).
const DEFAULT_CACHE_CAPACITY: usize = 2048;
/// Upper bound of files returned by [`SkinStore::list`].
const MAX_LIST_ENTRIES: usize = 20_000;

// ---------------------------------------------------------------------------------------------
// Gson-compatible writer

/// Gson string escaping with `htmlSafe = true` (the default of `GsonBuilder`).
fn gson_escape(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' | '=' | '\'' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_property(out: &mut String, key: &str, p: &Property, indent: &str) {
    out.push_str(indent);
    gson_escape(key, out);
    out.push_str(": {\n");
    let inner = format!("{indent}  ");
    let mut fields: Vec<(&str, &str)> = vec![("name", &p.name), ("value", &p.value)];
    if let Some(sig) = &p.signature {
        fields.push(("signature", sig));
    }
    for (i, (k, v)) in fields.iter().enumerate() {
        out.push_str(&inner);
        gson_escape(k, out);
        out.push_str(": ");
        gson_escape(v, out);
        if i + 1 < fields.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str(indent);
    out.push('}');
}

/// Serialize exactly like `JsonUtils.toJson(stampVersion(toJsonObject(skin)))`.
pub fn serialize_skin_value(skin: &SkinValue) -> String {
    let mut out = String::from("{\n");
    let mut first = true;
    let mut sep = |out: &mut String| {
        if !first {
            out.push_str(",\n");
        }
        first = false;
    };
    sep(&mut out);
    out.push_str("  \"provider\": ");
    gson_escape(&skin.provider, &mut out);
    if let Some(arg) = &skin.argument {
        sep(&mut out);
        out.push_str("  \"argument\": ");
        gson_escape(arg, &mut out);
    }
    if let Some(v) = skin.variant {
        sep(&mut out);
        out.push_str("  \"variant\": ");
        gson_escape(v.java_name(), &mut out);
    }
    if let Some(p) = &skin.value {
        sep(&mut out);
        write_property(&mut out, "value", p, "  ");
    }
    if let Some(p) = &skin.original_value {
        sep(&mut out);
        write_property(&mut out, "originalValue", p, "  ");
    }
    sep(&mut out);
    out.push_str(&format!("  \"version\": {CURRENT_VERSION}"));
    out.push_str("\n}");
    out
}

// ---------------------------------------------------------------------------------------------
// Reader

/// Why a skin file could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("not valid JSON: {0}")]
    Json(String),
    #[error("skin data is not a JSON object")]
    NotObject,
    #[error("skin data version {found} is newer than supported version {supported}")]
    NewerVersion { found: i64, supported: i64 },
    #[error("invalid skin data: {0}")]
    Invalid(String),
}

fn parse_property(v: &Value, field: &str) -> Result<Option<Property>, ParseError> {
    match v {
        Value::Null => Ok(None),
        Value::Object(o) => {
            let get = |k: &str| match o.get(k) {
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(Value::Null) | None => Ok(None),
                Some(_) => Err(ParseError::Invalid(format!("{field}.{k} is not a string"))),
            };
            let name = get("name")?.ok_or_else(|| ParseError::Invalid(format!("{field}.name missing")))?;
            let value = get("value")?.ok_or_else(|| ParseError::Invalid(format!("{field}.value missing")))?;
            Ok(Some(Property { name, value, signature: get("signature")? }))
        }
        _ => Err(ParseError::Invalid(format!("{field} is not an object"))),
    }
}

/// Parse and "migrate" (no migrations exist yet) the text of a skin file.
pub fn parse_skin_value(text: &str) -> Result<SkinValue, ParseError> {
    let json: Value = serde_json::from_str(text).map_err(|e| ParseError::Json(e.to_string()))?;
    let obj = json.as_object().ok_or(ParseError::NotObject)?;
    // JsonMigrator.detectVersion: absent => 1; present => getAsInt.
    let version = match obj.get("version") {
        None => 1,
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
            .ok_or_else(|| ParseError::Invalid("version is not an integer".into()))?,
        Some(_) => return Err(ParseError::Invalid("version is not a number".into())),
    };
    if version > CURRENT_VERSION {
        return Err(ParseError::NewerVersion { found: version, supported: CURRENT_VERSION });
    }
    // Versions below 1 cannot be migrated (no migration is registered for them).
    if version < 1 {
        return Err(ParseError::Invalid(format!("unsupported version {version}")));
    }
    let provider = match obj.get("provider") {
        Some(Value::String(s)) => s.clone(),
        _ => return Err(ParseError::Invalid("provider is missing".into())),
    };
    let argument = match obj.get("argument") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(ParseError::Invalid("argument is not a string".into())),
    };
    let variant = match obj.get("variant") {
        None | Some(Value::Null) => None,
        // Gson maps unknown enum names to null.
        Some(Value::String(s)) => SkinVariant::parse(s),
        Some(_) => return Err(ParseError::Invalid("variant is not a string".into())),
    };
    let value = parse_property(obj.get("value").unwrap_or(&Value::Null), "value")?;
    let original_value = parse_property(obj.get("originalValue").unwrap_or(&Value::Null), "originalValue")?;
    Ok(SkinValue { provider, argument, variant, value, original_value })
}

// ---------------------------------------------------------------------------------------------
// Atomic file writes

fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("skin");
    let tmp = dir.join(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
    let result = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

// ---------------------------------------------------------------------------------------------
// SkinIo

/// Reads and writes `<dir>/<uuid>.json`.
#[derive(Debug, Clone)]
pub struct SkinIo {
    dir: PathBuf,
}

impl SkinIo {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, uuid: Uuid) -> PathBuf {
        self.dir.join(format!("{}.json", uuid.hyphenated()))
    }

    /// File exists *and* is a readable, current-version skin file. Corrupt files are
    /// logged and count as absent.
    pub fn exists(&self, uuid: Uuid) -> bool {
        self.load(uuid).is_some()
    }

    /// Load a skin; `None` when the file is absent or unusable (the latter is logged).
    pub fn load(&self, uuid: Uuid) -> Option<SkinValue> {
        let path = self.path_for(uuid);
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                tracing::error!("skin file {} unreadable: {e}", path.display());
                return None;
            }
        };
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            tracing::error!("skin file {} is not a regular file of reasonable size; ignoring it", path.display());
            return None;
        }
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("failed to read skin file {}: {e}", path.display());
                return None;
            }
        };
        match parse_skin_value(&text) {
            Ok(v) => Some(v),
            Err(e) => {
                tracing::error!("failed to parse or migrate skin data from {}: {e}; treating it as absent", path.display());
                None
            }
        }
    }

    pub fn save(&self, uuid: Uuid, skin: &SkinValue) -> Result<(), SkinError> {
        let path = self.path_for(uuid);
        write_atomic(&path, &serialize_skin_value(skin))
            .map_err(|e| SkinError::Storage(format!("failed to write {}: {e}", path.display())))
    }

    pub fn delete(&self, uuid: Uuid) -> Result<(), SkinError> {
        let path = self.path_for(uuid);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(SkinError::Storage(format!("failed to delete {}: {e}", path.display()))),
        }
    }

    /// All readable skin files (bounded).
    pub fn list(&self) -> Vec<(Uuid, SkinValue)> {
        let Ok(rd) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out = Vec::new();
        for entry in rd.flatten().take(MAX_LIST_ENTRIES) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(uuid) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok()) else {
                continue;
            };
            if let Some(v) = self.load(uuid) {
                out.push((uuid, v));
            }
        }
        out.sort_by_key(|(u, _)| *u);
        out
    }
}

// ---------------------------------------------------------------------------------------------
// SkinStore

#[derive(Default)]
struct Cache {
    map: HashMap<Uuid, SkinValue>,
    order: VecDeque<Uuid>,
}

impl Cache {
    fn put(&mut self, uuid: Uuid, v: SkinValue, cap: usize) {
        if self.map.insert(uuid, v).is_none() {
            self.order.push_back(uuid);
        }
        while self.map.len() > cap {
            match self.order.pop_front() {
                Some(old) => {
                    self.map.remove(&old);
                }
                None => break,
            }
        }
    }

    fn remove(&mut self, uuid: &Uuid) {
        if self.map.remove(uuid).is_some() {
            self.order.retain(|u| u != uuid);
        }
    }
}

/// `SkinStorage.areSkinValuesEqual`.
pub fn skin_values_equal(a: &SkinValue, b: &SkinValue) -> bool {
    a.provider == b.provider
        && a.argument == b.argument
        && a.variant == b.variant
        && skin_properties_equal(a.value.as_ref(), b.value.as_ref())
        && skin_properties_equal(a.original_value.as_ref(), b.original_value.as_ref())
}

/// In-memory cache (evicted on disconnect, bounded) in front of [`SkinIo`].
pub struct SkinStore {
    io: SkinIo,
    cache: Mutex<Cache>,
    capacity: usize,
}

impl SkinStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_capacity(dir, DEFAULT_CACHE_CAPACITY)
    }

    pub fn with_capacity(dir: impl Into<PathBuf>, capacity: usize) -> Self {
        Self { io: SkinIo::new(dir), cache: Mutex::new(Cache::default()), capacity: capacity.max(1) }
    }

    pub fn dir(&self) -> &Path {
        self.io.dir()
    }

    pub fn io(&self) -> &SkinIo {
        &self.io
    }

    /// `hasSavedSkin`: cached or a readable file exists (loads and caches it).
    pub fn has_saved(&self, uuid: Uuid) -> bool {
        self.get(uuid).is_some()
    }

    /// Saved skin, cached after the first read.
    pub fn get(&self, uuid: Uuid) -> Option<SkinValue> {
        if let Some(v) = self.cache.lock().map.get(&uuid) {
            return Some(v.clone());
        }
        let v = self.io.load(uuid)?;
        self.cache.lock().put(uuid, v.clone(), self.capacity);
        Some(v)
    }

    /// Saved skin without touching the cache (offline players).
    pub fn get_uncached(&self, uuid: Uuid) -> Option<SkinValue> {
        if let Some(v) = self.cache.lock().map.get(&uuid) {
            return Some(v.clone());
        }
        self.io.load(uuid)
    }

    /// `SkinStorage.setSkin`: keeps the previous `originalValue` when the new value has
    /// none, skips the write when nothing changed. Returns `true` when a file was written.
    pub fn set(&self, uuid: Uuid, skin: SkinValue, cache: bool) -> Result<bool, SkinError> {
        let previous = self.get_uncached(uuid);
        let mut skin = skin;
        if let Some(prev) = &previous
            && skin.original_value.is_none()
        {
            skin.original_value = prev.original_value.clone();
        }
        if !cache {
            self.cache.lock().remove(&uuid);
        }
        if previous.as_ref().is_some_and(|p| skin_values_equal(&skin, p)) {
            return Ok(false);
        }
        self.io.save(uuid, &skin)?;
        if cache {
            self.cache.lock().put(uuid, skin, self.capacity);
        }
        Ok(true)
    }

    /// `removeSkin`: drop from memory only (player disconnected).
    pub fn evict(&self, uuid: Uuid) {
        self.cache.lock().remove(&uuid);
    }

    /// `deleteSkin`: remove from memory and disk.
    pub fn delete(&self, uuid: Uuid) -> Result<(), SkinError> {
        self.evict(uuid);
        self.io.delete(uuid)
    }

    /// Number of cached entries (diagnostics/tests).
    pub fn cached_len(&self) -> usize {
        self.cache.lock().map.len()
    }

    pub fn list(&self) -> Vec<(Uuid, SkinValue)> {
        self.io.list()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::property::encode_textures_json;
    use serde_json::json;

    fn textures(url: &str, sig: &str) -> Property {
        Property::textures(
            encode_textures_json(&json!({"timestamp": 1, "textures": {"SKIN": {"url": url}}})),
            Some(sig.into()),
        )
    }

    /// What the Java mod writes for `new SkinValue("mojang","Notch",null,value,original)`.
    /// Derived from Gson pretty printing of the record layout (htmlSafe escapes `=` as =).
    const GOLDEN_FULL: &str = "{\n  \"provider\": \"mojang\",\n  \"argument\": \"Notch\",\n  \"value\": {\n    \"name\": \"textures\",\n    \"value\": \"dGVzdA\\u003d\\u003d\",\n    \"signature\": \"c2ln\\u003d\"\n  },\n  \"originalValue\": {\n    \"name\": \"textures\",\n    \"value\": \"b3JpZw\\u003d\\u003d\"\n  },\n  \"version\": 1\n}";

    #[test]
    fn writes_gson_compatible_bytes() {
        let v = SkinValue {
            provider: "mojang".into(),
            argument: Some("Notch".into()),
            variant: None,
            value: Some(Property::textures("dGVzdA==", Some("c2ln=".into()))),
            original_value: Some(Property::textures("b3JpZw==", None)),
        };
        assert_eq!(serialize_skin_value(&v), GOLDEN_FULL);
    }

    #[test]
    fn writes_empty_and_variant_samples() {
        assert_eq!(serialize_skin_value(&SkinValue::empty()), "{\n  \"provider\": \"empty\",\n  \"version\": 1\n}");
        let web = SkinValue {
            provider: "web".into(),
            argument: Some("https://example.com/a.png?x=1&y=<2>".into()),
            variant: Some(SkinVariant::Slim),
            value: None,
            original_value: None,
        };
        assert_eq!(
            serialize_skin_value(&web),
            "{\n  \"provider\": \"web\",\n  \"argument\": \"https://example.com/a.png?x\\u003d1\\u0026y\\u003d\\u003c2\\u003e\",\n  \"variant\": \"SLIM\",\n  \"version\": 1\n}"
        );
    }

    #[test]
    fn reads_what_java_wrote() {
        let v = parse_skin_value(GOLDEN_FULL).unwrap();
        assert_eq!(v.provider, "mojang");
        assert_eq!(v.argument.as_deref(), Some("Notch"));
        assert_eq!(v.value.unwrap().value, "dGVzdA==");
        assert_eq!(v.original_value.unwrap().signature, None);
    }

    #[test]
    fn round_trips_unicode_and_escapes() {
        let v = SkinValue {
            provider: "collection".into(),
            argument: Some("naïve \"seed\" \\ \n ✓ 😀 \u{2028}".into()),
            variant: Some(SkinVariant::Classic),
            value: None,
            original_value: None,
        };
        assert_eq!(parse_skin_value(&serialize_skin_value(&v)).unwrap(), v);
    }

    #[test]
    fn version_rules() {
        // absent version == 1
        assert!(parse_skin_value(r#"{"provider":"empty"}"#).is_ok());
        assert!(parse_skin_value(r#"{"provider":"empty","version":1}"#).is_ok());
        // newer files are refused
        assert!(matches!(
            parse_skin_value(r#"{"provider":"empty","version":2}"#),
            Err(ParseError::NewerVersion { found: 2, supported: 1 })
        ));
        assert!(parse_skin_value(r#"{"provider":"empty","version":"1"}"#).is_err());
        assert!(parse_skin_value(r#"{"version":1}"#).is_err(), "provider is required");
        assert!(parse_skin_value("[]").is_err());
        assert!(parse_skin_value("not json").is_err());
        assert!(parse_skin_value(r#"{"provider":"x","value":{"name":"textures"}}"#).is_err());
        // unknown enum name => null, like Gson
        assert_eq!(parse_skin_value(r#"{"provider":"x","variant":"AUTO"}"#).unwrap().variant, None);
        assert_eq!(parse_skin_value(r#"{"provider":"x","variant":"slim"}"#).unwrap().variant, Some(SkinVariant::Slim));
    }

    #[test]
    fn corrupt_files_are_absent_not_panics() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkinStore::new(dir.path());
        let id = Uuid::from_u128(7);
        std::fs::write(store.io().path_for(id), "{ this is not json").unwrap();
        assert!(!store.has_saved(id));
        assert_eq!(store.get(id), None);
        // and can be overwritten afterwards
        assert!(store.set(id, SkinValue::empty(), true).unwrap());
        assert!(store.has_saved(id));
        // oversized file
        let big = Uuid::from_u128(8);
        std::fs::write(store.io().path_for(big), vec![b' '; 300 * 1024]).unwrap();
        assert!(!store.has_saved(big));
        // directory in place of a file
        let d = Uuid::from_u128(9);
        std::fs::create_dir(store.io().path_for(d)).unwrap();
        assert!(!store.has_saved(d));
    }

    #[test]
    fn set_get_delete_and_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkinStore::new(dir.path().join("nested").join("skins"));
        let id = Uuid::from_u128(1);
        assert!(!store.has_saved(id));
        let v = SkinValue::from_context(
            &crate::value::SkinContext::new("mojang", Some("Notch".into()), None),
            Some(textures("http://a", "s1")),
        );
        assert!(store.set(id, v.clone(), true).unwrap());
        // same value (timestamp differs but JSON equal) => no write
        let mut same = v.clone();
        same.value = Some(Property::textures(
            encode_textures_json(&json!({"timestamp": 999, "textures": {"SKIN": {"url": "http://a"}}})),
            Some("other-sig".into()),
        ));
        assert!(!store.set(id, same, true).unwrap());
        // different value is written, original is inherited when absent
        let with_orig = v.clone().with_original(Some(textures("http://orig", "o")));
        assert!(store.set(id, with_orig.clone(), true).unwrap());
        let newer = SkinValue::from_context(
            &crate::value::SkinContext::new("mojang", Some("Notch".into()), None),
            Some(textures("http://b", "s2")),
        );
        assert!(store.set(id, newer, true).unwrap());
        let got = store.get(id).unwrap();
        assert_eq!(got.original_value, with_orig.original_value, "originalValue survives a refresh");
        // evict keeps the file
        store.evict(id);
        assert_eq!(store.cached_len(), 0);
        assert!(store.has_saved(id));
        // fresh store reads the file back
        let store2 = SkinStore::new(store.dir());
        assert_eq!(store2.get(id), Some(got));
        store.delete(id).unwrap();
        assert!(!store2.io().exists(id));
        store.delete(id).unwrap(); // idempotent
    }

    #[test]
    fn uncached_set_does_not_populate_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkinStore::new(dir.path());
        let id = Uuid::from_u128(2);
        assert!(store.set(id, SkinValue::empty(), false).unwrap());
        assert_eq!(store.cached_len(), 0);
        assert!(store.get_uncached(id).is_some());
        assert_eq!(store.cached_len(), 0);
    }

    #[test]
    fn cache_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkinStore::with_capacity(dir.path(), 3);
        for i in 0..10u128 {
            store.set(Uuid::from_u128(i), SkinValue::empty(), true).unwrap();
        }
        assert_eq!(store.cached_len(), 3);
        // evicted entries are still on disk
        assert!(store.has_saved(Uuid::from_u128(0)));
    }

    #[test]
    fn writes_leave_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkinStore::new(dir.path());
        for i in 0..5u128 {
            store.set(Uuid::from_u128(i), SkinValue::empty(), true).unwrap();
        }
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        assert_eq!(names.len(), 5);
        assert!(names.iter().all(|n| n.ends_with(".json") && !n.starts_with('.')));
        assert_eq!(store.list().len(), 5);
    }

    #[test]
    fn file_name_is_hyphenated_lowercase_uuid() {
        let io = SkinIo::new("/x");
        let id = Uuid::parse_str("069A79F4-44E9-4726-A5BE-FCA90FC45E1F").unwrap();
        assert_eq!(io.path_for(id), PathBuf::from("/x/069a79f4-44e9-4726-a5be-fca90fc45e1f.json"));
    }

    #[test]
    fn concurrent_writers_never_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(SkinStore::new(dir.path()));
        let id = Uuid::from_u128(5);
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for i in 0..30 {
                        let v = SkinValue::from_context(
                            &crate::value::SkinContext::new("mojang", Some(format!("n{t}-{i}")), None),
                            Some(textures(&format!("http://t/{t}/{i}"), "s")),
                        );
                        store.set(id, v, false).unwrap();
                        assert!(SkinIo::new(store.dir()).load(id).is_some());
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(SkinIo::new(dir.path()).load(id).is_some());
    }
}
