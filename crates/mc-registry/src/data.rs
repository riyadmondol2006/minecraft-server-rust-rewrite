use crate::{ResourceSource, order::*};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, thiserror::Error)]
#[error("registry resource error: {0}")]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;
pub type TagPayload = BTreeMap<String, BTreeMap<String, Vec<u32>>>;
#[derive(Clone, Debug, PartialEq)]
pub struct RegistryEntry {
    pub id: String,
    pub data: Option<mc_nbt::Tag>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SyncedRegistry {
    pub id: String,
    pub entries: Vec<RegistryEntry>,
}
#[derive(Debug, PartialEq)]
pub struct DataRegistries {
    pub registries: BTreeMap<String, BTreeMap<String, Value>>,
    tags: TagPayload,
}
pub fn qualified(s: &str) -> String {
    if s.contains(':') {
        s.into()
    } else {
        format!("minecraft:{s}")
    }
}
impl DataRegistries {
    pub fn load(source: &dyn ResourceSource) -> Result<Self> {
        let mut out = Self {
            registries: BTreeMap::new(),
            tags: BTreeMap::new(),
        };
        let paths = source.list("data/");
        for &registry in WORLD_REGISTRIES.iter().chain(DIMENSION_REGISTRIES) {
            let suffix = registry.strip_prefix("minecraft:").unwrap_or(registry);
            let mut entries = BTreeMap::new();
            for path in &paths {
                let Some((ns, rel)) = path.strip_prefix("data/").and_then(|p| p.split_once('/'))
                else {
                    continue;
                };
                if let Some(id) = rel
                    .strip_prefix(&format!("{suffix}/"))
                    .and_then(|p| p.strip_suffix(".json"))
                {
                    let bytes = source
                        .read(path)
                        .ok_or_else(|| Error(format!("missing {path}")))?;
                    let value = serde_json::from_slice(&bytes)
                        .map_err(|e| Error(format!("{path}: {e}")))?;
                    entries.insert(format!("{ns}:{id}"), value);
                }
            }
            out.registries.insert(registry.into(), entries);
        }
        out.load_tags(source, &paths)?;
        Ok(out)
    }
    pub fn id_of(&self, registry: &str, entry: &str) -> Option<u32> {
        let r = qualified(registry);
        let e = qualified(entry);
        if let Some(entries) = self.registries.get(&r) {
            ordered(entries)
                .iter()
                .position(|k| *k == &e)
                .map(|i| i as u32)
        } else {
            mc_data::registry::by_name(&r)?.id_of(&e)
        }
    }
    pub fn entry_names(&self, registry: &str) -> Option<Vec<&str>> {
        Some(
            ordered(self.registries.get(&qualified(registry))?)
                .into_iter()
                .map(String::as_str)
                .collect(),
        )
    }
    pub fn biome_id(&self, name: &str) -> Option<u16> {
        self.id_of("minecraft:worldgen/biome", name)?
            .try_into()
            .ok()
    }
    pub fn biome_name(&self, id: u16) -> Option<&str> {
        ordered(self.registries.get("minecraft:worldgen/biome")?)
            .get(id as usize)
            .map(|s| s.as_str())
    }
    pub fn get_json(&self, registry: &str, entry: &str) -> Option<&Value> {
        self.registries
            .get(&qualified(registry))?
            .get(&qualified(entry))
    }
    /// Known-pack entries only. Callers MUST negotiate minecraft:core/26.3 first.
    pub fn synced(&self) -> Vec<SyncedRegistry> {
        SYNCHRONIZED_REGISTRIES
            .iter()
            .map(|&id| SyncedRegistry {
                id: id.into(),
                entries: self
                    .registries
                    .get(id)
                    .into_iter()
                    .flat_map(ordered)
                    .map(|id| RegistryEntry {
                        id: id.clone(),
                        data: None,
                    })
                    .collect(),
            })
            .collect()
    }
    /// Full network codec encoding is not yet implemented; never substitute generic JSON NBT.
    pub fn synced_with_data(&self) -> Result<Vec<SyncedRegistry>> {
        Err(Error("unimplemented: registry-specific network NBT codecs; client must acknowledge minecraft:core/26.3".into()))
    }
    pub fn tags_for_sync(&self) -> &TagPayload {
        &self.tags
    }
    fn load_tags(&mut self, source: &dyn ResourceSource, paths: &[String]) -> Result<()> {
        let mut defs: BTreeMap<(String, String), Vec<(String, bool)>> = BTreeMap::new();
        let registries: BTreeSet<_> = self
            .registries
            .keys()
            .cloned()
            .chain(mc_data::registries::ALL.iter().map(|r| r.name.to_owned()))
            .collect();
        // Longest registry paths first to disambiguate worldgen/*.
        let mut registries: Vec<_> = registries.into_iter().collect();
        registries.sort_by_key(|r| std::cmp::Reverse(r.len()));
        for path in paths {
            let Some((ns, rel)) = path.strip_prefix("data/").and_then(|p| p.split_once('/')) else {
                continue;
            };
            let Some(rel) = rel.strip_prefix("tags/") else {
                continue;
            };
            let Some((r, name)) = registries.iter().find_map(|r| {
                rel.strip_prefix(&format!("{}/", r.trim_start_matches("minecraft:")))
                    .and_then(|p| p.strip_suffix(".json"))
                    .map(|p| (r.clone(), format!("{ns}:{p}")))
            }) else {
                continue;
            };
            let def = defs.entry((r, name)).or_default();
            for bytes in source.read_stack(path) {
                let v: Value =
                    serde_json::from_slice(&bytes).map_err(|e| Error(format!("{path}: {e}")))?;
                if v["replace"].as_bool() == Some(true) {
                    def.clear();
                }
                for e in v["values"]
                    .as_array()
                    .ok_or_else(|| Error(format!("{path}: missing values")))?
                {
                    let id = e
                        .as_str()
                        .or_else(|| e["id"].as_str())
                        .ok_or_else(|| Error(format!("{path}: invalid entry")))?;
                    def.push((id.into(), e["required"].as_bool().unwrap_or(true)));
                }
            }
        }
        fn resolve(
            db: &DataRegistries,
            defs: &BTreeMap<(String, String), Vec<(String, bool)>>,
            key: &(String, String),
            active: &mut BTreeSet<(String, String)>,
            cache: &mut BTreeMap<(String, String), Vec<u32>>,
        ) -> Result<Vec<u32>> {
            if let Some(v) = cache.get(key) {
                return Ok(v.clone());
            }
            if active.len() >= 512 || !active.insert(key.clone()) {
                return Err(Error(format!("cyclic/deep tag {key:?}")));
            }
            let mut out = Vec::new();
            for (id, required) in &defs[key] {
                let values = if let Some(tag) = id.strip_prefix('#') {
                    let next = (key.0.clone(), qualified(tag));
                    if defs.contains_key(&next) {
                        resolve(db, defs, &next, active, cache).ok()
                    } else {
                        None
                    }
                } else {
                    db.id_of(&key.0, id).map(|v| vec![v])
                };
                match values {
                    Some(v) => {
                        for i in v {
                            if !out.contains(&i) {
                                out.push(i);
                            }
                        }
                    }
                    None if *required => {
                        return Err(Error(format!("missing required tag entry {id} in {key:?}")));
                    }
                    None => {}
                }
            }
            active.remove(key);
            cache.insert(key.clone(), out.clone());
            Ok(out)
        }
        let mut cache = BTreeMap::new();
        for key in defs.keys() {
            let ids = resolve(self, &defs, key, &mut BTreeSet::new(), &mut cache)?;
            self.tags
                .entry(key.0.clone())
                .or_default()
                .insert(key.1.clone(), ids);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownPack {
    pub namespace: &'static str,
    pub id: &'static str,
    pub version: &'static str,
}
pub const CORE_PACK: KnownPack = KnownPack {
    namespace: "minecraft",
    id: "core",
    version: "26.3",
};

// vanilla: Identifier.compareTo compares path first, namespace second.
fn ordered(entries: &BTreeMap<String, Value>) -> Vec<&String> {
    let mut keys: Vec<_> = entries.keys().collect();
    keys.sort_by(|a, b| {
        let (an, ap) = a.split_once(':').unwrap_or(("minecraft", a));
        let (bn, bp) = b.split_once(':').unwrap_or(("minecraft", b));
        ap.cmp(bp).then_with(|| an.cmp(bn))
    });
    keys
}
