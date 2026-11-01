use crate::{CORE_PACK, Error, FeatureSet, KnownPack, ResourceSource, Result};
use regex::Regex;
use std::{collections::BTreeSet, path::Path, sync::Arc};
struct Layer {
    source: Arc<dyn ResourceSource>,
    prefix: String,
    filters: Vec<(Regex, Regex)>,
    /// Vanilla known pack this layer is, if any (`Pack.getKnownPackInfo`).
    known: Option<KnownPack>,
}
/// Increasing-priority pack layers. Tag stacks retain all surviving definitions.
#[derive(Default)]
pub struct PackStack {
    layers: Vec<Layer>,
}
impl PackStack {
    pub fn new(vanilla: Arc<dyn ResourceSource>) -> Self {
        Self {
            layers: vec![Layer {
                source: vanilla,
                prefix: String::new(),
                filters: vec![],
                known: Some(CORE_PACK),
            }],
        }
    }
    pub(crate) fn push_vanilla(&mut self, vanilla: Arc<dyn ResourceSource>) {
        self.layers.push(Layer { source: vanilla, prefix: String::new(), filters: vec![], known: Some(CORE_PACK) });
    }
    /// Add a data pack (world pack or built-in feature pack) on top. `features` in its
    /// `pack.mcmeta` are accepted here (selection/compatibility is the caller's concern, see
    /// [`crate::PackRepository`]); unknown feature ids invalidate the pack.
    pub fn push(&mut self, source: Arc<dyn ResourceSource>) -> Result<()> {
        self.push_known(source, None)
    }
    pub(crate) fn push_known(&mut self, source: Arc<dyn ResourceSource>, known: Option<KnownPack>) -> Result<()> {
        let meta = parse_meta(source.as_ref())?;
        if !meta.compatible {
            return Err(Error("pack does not support data format 121.0".into()));
        }
        let mut prefixes = vec![String::new()];
        prefixes.extend(meta.overlays);
        self.layers.push(Layer {
            source: Arc::new(OverlaySource { source, prefixes }),
            prefix: String::new(),
            filters: meta.filters,
            known,
        });
        Ok(())
    }
    /// Known packs of all layers (what the server offers in `clientbound select known packs`).
    pub fn known_packs(&self) -> Vec<KnownPack> {
        let mut out: Vec<KnownPack> = Vec::new();
        for l in &self.layers {
            if let Some(k) = &l.known
                && !out.contains(k) {
                    out.push(k.clone());
                }
        }
        out
    }
    /// Enabled IDs are level.dat DataPacks.Enabled order, e.g. `vanilla`, `trade_rebalance`
    /// (built-in feature pack of the vanilla jar), `file/example.zip` (world pack).
    pub fn from_world(
        vanilla: Arc<dyn ResourceSource>,
        world: &Path,
        enabled: &[String],
        disabled: &[String],
    ) -> Result<Self> {
        let mut repo = crate::PackRepository::new(vanilla, Some(&world.join("datapacks")))?;
        let selected: Vec<String> = enabled.iter().filter(|id| !disabled.contains(id)).cloned().collect();
        for id in &selected {
            if !repo.is_available(id) {
                return Err(Error(format!("data pack {id} is not available")));
            }
        }
        repo.set_selected(&selected);
        repo.build_stack()
    }
}
impl ResourceSource for PackStack {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_stack(path).pop()
    }
    fn read_stack(&self, path: &str) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for layer in &self.layers {
            if let Some((ns, rel)) = path.strip_prefix("data/").and_then(|p| p.split_once('/'))
                && layer
                    .filters
                    .iter()
                    .any(|(n, p)| n.is_match(ns) && p.is_match(rel))
            {
                out.clear();
            }
            if let Some(bytes) = layer.source.read(&format!("{}{path}", layer.prefix)) {
                out.push(bytes);
            }
        }
        out
    }
    fn known_pack(&self, path: &str) -> Option<KnownPack> {
        // the topmost layer providing the resource decides (a pack override replaces the entry)
        self.layers
            .iter()
            .rev()
            .find(|l| l.source.read(&format!("{}{path}", l.prefix)).is_some())
            .and_then(|l| l.known.clone())
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut paths = BTreeSet::new();
        for layer in &self.layers {
            for path in layer.source.list(&format!("{}{prefix}", layer.prefix)) {
                if let Some(p) = path.strip_prefix(&layer.prefix) {
                    paths.insert(p.to_owned());
                }
            }
        }
        paths
            .into_iter()
            .filter(|p| self.read(p).is_some())
            .collect()
    }
}

pub(crate) struct ParsedMeta {
    pub compatible: bool,
    pub features: FeatureSet,
    pub filters: Vec<(Regex, Regex)>,
    pub overlays: Vec<String>,
}

/// Parse `pack.mcmeta` (format range, `features.enabled`, `filter.block`, `overlays`).
pub(crate) fn parse_meta(source: &dyn ResourceSource) -> Result<ParsedMeta> {
    let meta = source
        .read_json("pack.mcmeta")
        .ok_or_else(|| Error("missing/invalid pack.mcmeta".into()))?;
    let pack = &meta["pack"];
    let compatible = supports(pack, false)?;
    let features = match meta.get("features") {
        None => FeatureSet::EMPTY,
        Some(f) => {
            let names: Vec<String> = f["enabled"]
                .as_array()
                .ok_or_else(|| Error("features.enabled must be a list".into()))?
                .iter()
                .map(|v| v.as_str().map(str::to_string).ok_or_else(|| Error("feature id must be a string".into())))
                .collect::<Result<_>>()?;
            FeatureSet::from_names(&names)?
        }
    };
    let mut filters = Vec::new();
    if let Some(blocks) = meta["filter"]["block"].as_array() {
        for b in blocks {
            let compile = |v: &serde_json::Value| {
                Regex::new(&format!("^(?:{})$", v.as_str().unwrap_or(".*"))).map_err(|e| Error(e.to_string()))
            };
            filters.push((compile(&b["namespace"])?, compile(&b["path"])?));
        }
    }
    let mut overlays = Vec::new();
    if let Some(entries) = meta["overlays"]["entries"].as_array() {
        for e in entries {
            if !supports(e, true)? {
                continue;
            }
            let d = e["directory"].as_str().ok_or_else(|| Error("missing overlay directory".into()))?;
            if d.is_empty() || !d.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)) {
                return Err(Error("invalid overlay directory".into()));
            }
            overlays.push(format!("{d}/"));
        }
    }
    Ok(ParsedMeta { compatible, features, filters, overlays })
}

fn supports(v: &serde_json::Value, overlay: bool) -> Result<bool> {
    fn format(v: &serde_json::Value, top: bool) -> Option<(u64, u64)> {
        if let Some(n) = v.as_u64() {
            Some((n, if top { u64::MAX } else { 0 }))
        } else {
            let a = v.as_array()?;
            if a.is_empty() || a.len() > 2 {
                return None;
            }
            Some((
                a[0].as_u64()?,
                a.get(1)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(if top { u64::MAX } else { 0 }),
            ))
        }
    }
    if v.get("min_format").is_some() || v.get("max_format").is_some() {
        let min =
            format(&v["min_format"], false).ok_or_else(|| Error("invalid min_format".into()))?;
        let max =
            format(&v["max_format"], true).ok_or_else(|| Error("invalid max_format".into()))?;
        return Ok(min <= (121, 0) && max >= (121, 0));
    }
    let supported = &v[if overlay {
        "formats"
    } else {
        "supported_formats"
    }];
    if !supported.is_null() {
        let (lo, hi) = if let Some(n) = supported.as_u64() {
            (n, n)
        } else if let Some(a) = supported.as_array() {
            if a.len() != 2 {
                return Err(Error("invalid format range".into()));
            }
            (
                a[0].as_u64().unwrap_or(u64::MAX),
                a[1].as_u64().unwrap_or(0),
            )
        } else {
            (
                supported["min_inclusive"].as_u64().unwrap_or(u64::MAX),
                supported["max_inclusive"].as_u64().unwrap_or(0),
            )
        };
        return Ok(lo <= 121 && hi >= 121);
    }
    Ok(v["pack_format"].as_u64() == Some(121))
}

// vanilla: CompositePackResources exposes one resource per path within a pack.
struct OverlaySource {
    source: Arc<dyn ResourceSource>,
    prefixes: Vec<String>,
}
impl ResourceSource for OverlaySource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.prefixes
            .iter()
            .rev()
            .find_map(|p| self.source.read(&format!("{p}{path}")))
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        for p in &self.prefixes {
            for path in self.source.list(&format!("{p}{prefix}")) {
                if let Some(path) = path.strip_prefix(p) {
                    out.insert(path.into());
                }
            }
        }
        out.into_iter().collect()
    }
}
