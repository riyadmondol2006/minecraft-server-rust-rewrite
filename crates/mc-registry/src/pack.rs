use crate::{DirSource, Error, JarSource, ResourceSource, Result};
use regex::Regex;
use std::{collections::BTreeSet, path::Path, sync::Arc};
struct Layer {
    source: Arc<dyn ResourceSource>,
    prefix: String,
    filters: Vec<(Regex, Regex)>,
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
            }],
        }
    }
    pub fn push(&mut self, source: Arc<dyn ResourceSource>) -> Result<()> {
        let meta = source
            .read_json("pack.mcmeta")
            .ok_or_else(|| Error("missing/invalid pack.mcmeta".into()))?;
        let pack = &meta["pack"];
        if !supports(pack, false)? {
            return Err(Error("pack does not support data format 121.0".into()));
        }
        if meta.get("features").is_some() {
            return Err(Error("unimplemented: feature-flag pack activation".into()));
        }
        let mut filters = Vec::new();
        if let Some(blocks) = meta["filter"]["block"].as_array() {
            for b in blocks {
                let compile = |v: &serde_json::Value| {
                    Regex::new(&format!("^(?:{})$", v.as_str().unwrap_or(".*")))
                        .map_err(|e| Error(e.to_string()))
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
                let d = e["directory"]
                    .as_str()
                    .ok_or_else(|| Error("missing overlay directory".into()))?;
                if d.is_empty()
                    || !d
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                {
                    return Err(Error("invalid overlay directory".into()));
                }
                overlays.push(format!("{d}/"));
            }
        }
        let mut prefixes = vec![String::new()];
        prefixes.extend(overlays);
        self.layers.push(Layer {
            source: Arc::new(OverlaySource { source, prefixes }),
            prefix: String::new(),
            filters,
        });
        Ok(())
    }
    /// Enabled IDs are level.dat DataPacks.Enabled order, e.g. vanilla, file/example.zip.
    pub fn from_world(
        vanilla: Arc<dyn ResourceSource>,
        world: &Path,
        enabled: &[String],
        disabled: &[String],
    ) -> Result<Self> {
        let mut out = Self::default();
        for id in enabled {
            if disabled.contains(id) {
                continue;
            }
            if id == "vanilla" {
                out.layers.push(Layer {
                    source: vanilla.clone(),
                    prefix: String::new(),
                    filters: vec![],
                });
                continue;
            }
            let name = id
                .strip_prefix("file/")
                .ok_or_else(|| Error(format!("unimplemented: built-in pack {id}")))?;
            if name.contains('/') || name.contains('\\') || name == ".." {
                return Err(Error("invalid datapack name".into()));
            }
            let path = world.join("datapacks").join(name);
            let source: Arc<dyn ResourceSource> = if path.is_dir() {
                Arc::new(DirSource::new(path))
            } else {
                Arc::new(JarSource::new(path).map_err(|e| Error(e.to_string()))?)
            };
            out.push(source)?;
        }
        Ok(out)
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
