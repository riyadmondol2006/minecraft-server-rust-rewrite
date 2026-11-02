//! `collection`: a fixed set of skins picked by name or by hashing the argument.
//!
//! Sources (mod-compatible): PNG files relative to the skins config directory or URLs, signed
//! through MineSkin on first use. Extension: `directory` with pre-signed property files
//! `<id>.json` that need no network round trip; `<id>` is the argument.
//!
//! The argument selects `named[arg]` when present, otherwise
//! `floorMod(arg.hashCode(), count)` (Java string hash) — so auto-fetching with this provider
//! gives every player a stable pseudo-random skin.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use reqwest::Url;

use super::mineskin::MineSkinClient;
use super::{ParameterType, SkinProvider, java_string_hash};
use crate::cache::{MAX_CACHE_SIZE, TtlCache};
use crate::config::{CollectionConfig, names};
use crate::error::SkinError;
use crate::http::Downloader;
use crate::png::{MAX_SKIN_BYTES, validate_skin_png};
use crate::property::{Property, TEXTURES_KEY};
use crate::ssrf::check_url;
use crate::value::SkinVariant;

/// Pre-signed property files are tiny.
const MAX_PRESIGNED_BYTES: u64 = 64 * 1024;
/// At most this many files are indexed from `directory`.
const MAX_DIRECTORY_ENTRIES: usize = 10_000;

enum Item {
    Url { url: Url, variant: Option<SkinVariant> },
    File { path: PathBuf, variant: Option<SkinVariant> },
    Presigned { path: PathBuf },
}

pub struct CollectionProvider {
    items: Vec<Item>,
    named: HashMap<String, usize>,
    cache: TtlCache<usize, Option<Property>>,
    downloader: Downloader,
    mineskin: Arc<MineSkinClient>,
}

impl CollectionProvider {
    /// Index the configured sources. Invalid entries are skipped with a warning (like the mod).
    pub fn new(cfg: &CollectionConfig, config_dir: &Path, downloader: Downloader, mineskin: Arc<MineSkinClient>) -> Self {
        let mut items = Vec::new();
        let mut named: HashMap<String, usize> = HashMap::new();
        for src in &cfg.sources {
            let item = match (&src.url, &src.path) {
                (Some(u), None) => match Url::parse(u) {
                    Ok(url) if check_url(&url).is_ok() => Some(Item::Url { url, variant: src.variant }),
                    _ => {
                        tracing::warn!("invalid collection url: {u}");
                        None
                    }
                },
                (None, Some(p)) => resolve_file(config_dir, p).map(|path| Item::File { path, variant: src.variant }),
                _ => None,
            };
            if let Some(item) = item {
                items.push(item);
                if let Some(n) = &src.name {
                    let idx = items.len() - 1;
                    if let Some(prev) = named.get(n) {
                        tracing::warn!("duplicate collection skin name: {n} (keeping #{prev})");
                    } else {
                        named.insert(n.clone(), idx);
                    }
                }
            }
        }
        if !cfg.directory.trim().is_empty() {
            match resolve_dir(config_dir, &cfg.directory) {
                Some(dir) => index_presigned(&dir, &mut items, &mut named),
                None => tracing::warn!("collection directory is not usable: {}", cfg.directory),
            }
        }
        Self { items, named, cache: TtlCache::new(cfg.cache.ttl(), MAX_CACHE_SIZE), downloader, mineskin }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Index chosen for an argument (`getCacheKey`). `None` when the collection is empty.
    pub fn index_for(&self, argument: &str) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        if let Some(i) = self.named.get(argument) {
            return Some(*i);
        }
        Some(java_string_hash(argument).rem_euclid(self.items.len() as i32) as usize)
    }

    async fn load(&self, index: usize) -> Result<Option<Property>, SkinError> {
        match &self.items[index] {
            Item::Url { url, variant } => {
                let png = self.downloader.fetch_png(url).await?;
                self.mineskin.generate(png, *variant).await.map(Some)
            }
            Item::File { path, variant } => {
                let meta = tokio::fs::metadata(path).await.map_err(|e| SkinError::Storage(format!("{}: {e}", path.display())))?;
                if meta.len() > MAX_SKIN_BYTES as u64 {
                    return Err(SkinError::InvalidArgument("collection file is larger than 1 MiB".into()));
                }
                let png = tokio::fs::read(path).await.map_err(|e| SkinError::Storage(format!("{}: {e}", path.display())))?;
                validate_skin_png(&png)?;
                self.mineskin.generate(png, *variant).await.map(Some)
            }
            Item::Presigned { path } => read_presigned(path).await.map(Some),
        }
    }
}

fn resolve_file(base: &Path, rel: &str) -> Option<PathBuf> {
    let p = base.join(rel);
    if rel.contains("..") || !rel.to_ascii_lowercase().ends_with(".png") {
        tracing::warn!("skin file is not a PNG inside the skins directory: {rel}");
        return None;
    }
    if !p.is_file() {
        tracing::warn!("skin file does not exist: {rel}");
        return None;
    }
    Some(p)
}

fn resolve_dir(base: &Path, rel: &str) -> Option<PathBuf> {
    if rel.contains("..") {
        return None;
    }
    let p = base.join(rel);
    p.is_dir().then_some(p)
}

fn index_presigned(dir: &Path, items: &mut Vec<Item>, named: &mut HashMap<String, usize>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .take(MAX_DIRECTORY_ENTRIES)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json") && p.is_file())
        .collect();
    files.sort();
    for path in files {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { continue };
        items.push(Item::Presigned { path });
        named.entry(id).or_insert(items.len() - 1);
    }
}

/// `{"value","signature"}` or a full property; a skin file saved by SkinRestorer
/// (`"value": { ... }`) is accepted too. A signature is mandatory: clients ignore unsigned textures.
async fn read_presigned(path: &Path) -> Result<Property, SkinError> {
    let meta = tokio::fs::metadata(path).await.map_err(|e| SkinError::Storage(format!("{}: {e}", path.display())))?;
    if meta.len() > MAX_PRESIGNED_BYTES {
        return Err(SkinError::InvalidArgument("pre-signed skin file is too large".into()));
    }
    let text = tokio::fs::read_to_string(path).await.map_err(|e| SkinError::Storage(format!("{}: {e}", path.display())))?;
    parse_presigned(&text)
}

pub(crate) fn parse_presigned(text: &str) -> Result<Property, SkinError> {
    let bad = |m: &str| SkinError::InvalidArgument(format!("invalid pre-signed skin file: {m}"));
    let json: serde_json::Value = serde_json::from_str(text).map_err(|e| bad(&e.to_string()))?;
    let obj = json.as_object().ok_or_else(|| bad("not an object"))?;
    let obj = match obj.get("value") {
        Some(serde_json::Value::Object(inner)) => inner,
        _ => obj,
    };
    let value = obj.get("value").and_then(|v| v.as_str()).ok_or_else(|| bad("missing 'value'"))?;
    let signature = obj.get("signature").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).ok_or_else(|| bad("missing 'signature'"))?;
    let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or(TEXTURES_KEY);
    if name != TEXTURES_KEY {
        return Err(bad("property is not 'textures'"));
    }
    Ok(Property::textures(value, Some(signature.to_owned())))
}

#[async_trait]
impl SkinProvider for CollectionProvider {
    fn name(&self) -> &'static str {
        names::COLLECTION
    }
    fn parameter_type(&self) -> ParameterType {
        ParameterType::Username
    }
    fn argument_name(&self) -> &'static str {
        "seed"
    }
    fn has_variant_support(&self) -> bool {
        false
    }
    fn argument_suggestions(&self) -> Vec<String> {
        let mut v: Vec<String> = self.named.keys().cloned().collect();
        v.sort();
        v
    }

    async fn fetch(&self, argument: &str, _variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError> {
        let index = self.index_for(argument).ok_or_else(|| SkinError::InvalidArgument("no collection skins configured".into()))?;
        self.cache.get_or_load(index, || self.load(index)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CacheConfig, CollectionSource};
    use crate::http::HttpSettings;

    fn provider(cfg: &CollectionConfig, dir: &Path) -> CollectionProvider {
        let dl = Downloader::new(&HttpSettings::default()).unwrap();
        let ms = Arc::new(MineSkinClient::new(reqwest::Client::new(), "", std::time::Duration::from_secs(5)));
        CollectionProvider::new(cfg, dir, dl, ms)
    }

    fn write_presigned(dir: &Path, id: &str, value: &str) {
        std::fs::write(dir.join(format!("{id}.json")), format!(r#"{{"value":"{value}","signature":"c2ln"}}"#)).unwrap();
    }

    #[tokio::test]
    async fn presigned_directory_selects_by_id_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("signed");
        std::fs::create_dir(&sub).unwrap();
        write_presigned(&sub, "alpha", "YQ==");
        write_presigned(&sub, "beta", "Yg==");
        write_presigned(&sub, "gamma", "Yw==");
        std::fs::write(sub.join("notes.txt"), "ignored").unwrap();
        let cfg = CollectionConfig { directory: "signed".into(), cache: CacheConfig::new(true, 60), ..Default::default() };
        let p = provider(&cfg, dir.path());
        assert_eq!(p.len(), 3);
        assert_eq!(p.argument_suggestions(), vec!["alpha", "beta", "gamma"]);
        assert_eq!(p.fetch("beta", None).await.unwrap().unwrap().value, "Yg==");
        // an unnamed seed maps deterministically by Java hash: "Notch" => floorMod(hash, 3)
        let idx = java_string_hash("Notch").rem_euclid(3) as usize;
        let expect = ["YQ==", "Yg==", "Yw=="][idx];
        assert_eq!(p.fetch("Notch", None).await.unwrap().unwrap().value, expect);
        assert_eq!(p.fetch("Notch", None).await.unwrap().unwrap().value, expect);
    }

    #[tokio::test]
    async fn empty_collection_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = provider(&CollectionConfig::default(), dir.path());
        assert!(p.is_empty());
        assert!(matches!(p.fetch("x", None).await, Err(SkinError::InvalidArgument(_))));
    }

    #[test]
    fn sources_are_filtered_and_named() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.png"), crate::png::test_png(64, 64)).unwrap();
        let cfg = CollectionConfig {
            sources: vec![
                CollectionSource { path: Some("a.png".into()), name: Some("a".into()), ..Default::default() },
                CollectionSource { path: Some("missing.png".into()), ..Default::default() },
                CollectionSource { path: Some("../escape.png".into()), ..Default::default() },
                CollectionSource { url: Some("http://127.0.0.1/x.png".into()), ..Default::default() },
                CollectionSource {
                    url: Some("https://example.com/b.png".into()),
                    name: Some("b".into()),
                    variant: Some(SkinVariant::Slim),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let p = provider(&cfg, dir.path());
        assert_eq!(p.len(), 2);
        assert_eq!(p.index_for("a"), Some(0));
        assert_eq!(p.index_for("b"), Some(1));
    }

    #[test]
    fn presigned_parsing() {
        let ok = parse_presigned(r#"{"value":"dg==","signature":"cw=="}"#).unwrap();
        assert_eq!(ok.name, "textures");
        // a SkinRestorer saved-skin file works too
        let saved =
            parse_presigned(r#"{"provider":"mojang","value":{"name":"textures","value":"dg==","signature":"cw=="},"version":1}"#).unwrap();
        assert_eq!(saved.value, "dg==");
        for bad in [
            r#"{"value":"dg=="}"#,
            r#"{"value":"dg==","signature":""}"#,
            r#"{"signature":"cw=="}"#,
            "[]",
            "x",
            r#"{"name":"other","value":"v","signature":"s"}"#,
        ] {
            assert!(parse_presigned(bad).is_err(), "{bad}");
        }
    }
}
