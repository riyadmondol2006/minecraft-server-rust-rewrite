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
#[derive(Debug)]
pub struct DataRegistries {
    pub registries: BTreeMap<String, BTreeMap<String, Value>>,
    /// Tags of every registry (static, world, dimension).
    tags: TagPayload,
    /// `tags` restricted to `RegistrySynchronization.networkSafeRegistries`.
    sync_tags: TagPayload,
    /// Known pack of the pack that provided each entry (`RegistrationInfo.knownPackInfo`).
    origins: BTreeMap<(String, String), KnownPack>,
    /// Tag files/tags vanilla would log and skip (`TagLoader`).
    warnings: Vec<String>,
}
impl PartialEq for DataRegistries {
    /// Content equality; provenance is metadata of the source, not of the data.
    fn eq(&self, other: &Self) -> bool {
        self.registries == other.registries && self.tags == other.tags
    }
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
            sync_tags: BTreeMap::new(),
            origins: BTreeMap::new(),
            warnings: Vec::new(),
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
                    let key = format!("{ns}:{id}");
                    if let Some(k) = source.known_pack(path) {
                        out.origins.insert((registry.to_string(), key.clone()), k);
                    }
                    entries.insert(key, value);
                }
            }
            out.registries.insert(registry.into(), entries);
        }
        out.load_tags(source, &paths)?;
        // vanilla: TagNetworkSerialization.serializeTagsToNetwork over networkSafeRegistries
        // (the synchronized world registries + all static registries), non-empty payloads only.
        out.sync_tags = out
            .tags
            .iter()
            .filter(|(r, t)| {
                !t.is_empty()
                    && (SYNCHRONIZED_REGISTRIES.contains(&r.as_str()) || mc_data::registry::by_name(r).is_some())
            })
            .map(|(r, t)| (r.clone(), t.clone()))
            .collect();
        Ok(out)
    }
    /// Tag files and tags that were skipped like vanilla `TagLoader` does (unreadable file,
    /// missing required references).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    /// Tags of all registries, including those vanilla never sends (worldgen/structure, ...).
    pub fn all_tags(&self) -> &TagPayload {
        &self.tags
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
    /// Every synchronized entry with its network NBT (a client that knows no packs).
    pub fn synced_with_data(&self) -> Result<Vec<SyncedRegistry>> {
        self.synced_for(&[])
    }

    /// `RegistrySynchronization.packRegistries`: entries provided by a known pack that the client
    /// also has are sent without data; all others carry their network-codec NBT. Entries whose
    /// data cannot be encoded fail the whole call with the registry and entry id.
    pub fn synced_for(&self, client_known: &[KnownPack]) -> Result<Vec<SyncedRegistry>> {
        let mut out = Vec::new();
        for &registry in SYNCHRONIZED_REGISTRIES {
            let mut entries = Vec::new();
            let codec = crate::netcodec::network_codec(registry);
            let Some(all) = self.registries.get(registry) else {
                out.push(SyncedRegistry { id: registry.into(), entries });
                continue;
            };
            for id in ordered(all) {
                let known = self.origins.get(&(registry.to_string(), id.clone()));
                let skip = known.is_some_and(|k| client_known.contains(k));
                let data = if skip {
                    None
                } else {
                    let codec = codec.as_ref().ok_or_else(|| Error(format!("unimplemented: network codec of {registry}")))?;
                    let json = &all[id];
                    Some(crate::netcodec::encode(codec, json).map_err(|e| Error(format!("{registry} {id}: {}", e.0)))?)
                };
                entries.push(RegistryEntry { id: id.clone(), data });
            }
            out.push(SyncedRegistry { id: registry.into(), entries });
        }
        Ok(out)
    }

    /// Known packs that provided entries of this data set (offer these in
    /// `clientbound select known packs`).
    pub fn known_packs_in_use(&self) -> Vec<KnownPack> {
        let mut out: Vec<KnownPack> = Vec::new();
        for k in self.origins.values() {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
        out
    }
    /// Tags sent in `update_tags`: only `RegistrySynchronization.networkSafeRegistries`.
    pub fn tags_for_sync(&self) -> &TagPayload {
        &self.sync_tags
    }
    /// vanilla: `TagLoader.load` + `TagLoader.build`. A tag file that cannot be parsed is logged
    /// and skipped; a tag with a missing required element or tag reference is logged and not
    /// created (tags that require it fail the same way); optional missing references are
    /// dropped. Tags are built in dependency order (`DependencySorter`).
    fn load_tags(&mut self, source: &dyn ResourceSource, paths: &[String]) -> Result<()> {
        type Key = (String, String);
        let mut defs: BTreeMap<Key, Vec<(String, bool)>> = BTreeMap::new();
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
            let key = (r, name);
            for bytes in source.read_stack(path) {
                let v: Value = match serde_json::from_slice(&bytes) {
                    Ok(v) => v,
                    Err(e) => {
                        self.warnings.push(format!("Couldn't read tag list {} from {path}: {e}", key.1));
                        continue;
                    }
                };
                // vanilla creates the builder before decoding the file with TagFile.CODEC
                let def = defs.entry(key.clone()).or_default();
                match parse_tag_file(&v) {
                    Ok((replace, entries)) => {
                        if replace {
                            def.clear();
                        }
                        def.extend(entries);
                    }
                    Err(e) => self.warnings.push(format!("Couldn't read tag list {} from {path}: {e}", key.1)),
                }
            }
        }
        // vanilla: DependencySorter.orderByDependencies (dependency edges that would close a
        // cycle are not added), then each tag is built from the tags built before it.
        let mut deps: BTreeMap<&Key, Vec<Key>> = BTreeMap::new();
        fn reaches(deps: &BTreeMap<&Key, Vec<Key>>, from: &Key, to: &Key, depth: usize) -> bool {
            if depth > 4096 {
                return true;
            }
            deps.get(to).is_some_and(|d| d.iter().any(|x| x == from || reaches(deps, from, x, depth + 1)))
        }
        for pass_required in [true, false] {
            for (key, entries) in &defs {
                for (id, required) in entries {
                    if *required != pass_required {
                        continue;
                    }
                    if let Some(tag) = id.strip_prefix('#') {
                        let to = (key.0.clone(), qualified(tag));
                        if !reaches(&deps, key, &to, 0) {
                            deps.entry(key).or_default().push(to);
                        }
                    }
                }
            }
        }
        let mut order: Vec<&Key> = Vec::new();
        let mut visited: BTreeSet<&Key> = BTreeSet::new();
        fn visit<'a>(
            k: &'a Key,
            defs: &'a BTreeMap<Key, Vec<(String, bool)>>,
            deps: &BTreeMap<&Key, Vec<Key>>,
            visited: &mut BTreeSet<&'a Key>,
            order: &mut Vec<&'a Key>,
            depth: usize,
        ) {
            if depth > 512 || !visited.insert(k) {
                return;
            }
            for d in deps.get(k).into_iter().flatten() {
                if let Some((dk, _)) = defs.get_key_value(d) {
                    visit(dk, defs, deps, visited, order, depth + 1);
                }
            }
            order.push(k);
        }
        for k in defs.keys() {
            visit(k, &defs, &deps, &mut visited, &mut order, 0);
        }
        let mut built: BTreeMap<Key, Vec<u32>> = BTreeMap::new();
        for key in order {
            let mut out = Vec::new();
            let mut missing = Vec::new();
            for (id, required) in &defs[key] {
                let values = match id.strip_prefix('#') {
                    Some(tag) => built.get(&(key.0.clone(), qualified(tag))).cloned(),
                    None => self.id_of(&key.0, id).map(|v| vec![v]),
                };
                match values {
                    Some(v) => {
                        for i in v {
                            if !out.contains(&i) {
                                out.push(i);
                            }
                        }
                    }
                    None if *required => missing.push(id.clone()),
                    None => {}
                }
            }
            if missing.is_empty() {
                built.insert(key.clone(), out);
            } else {
                self.warnings.push(format!(
                    "Couldn't load tag {} as it is missing following references: {}",
                    key.1,
                    missing.join(", ")
                ));
            }
        }
        for (key, ids) in built {
            self.tags.entry(key.0).or_default().insert(key.1, ids);
        }
        Ok(())
    }
}
/// vanilla: `TagFile.CODEC` (`replace` default false, `values`: `"id"`, `"#tag"` or
/// `{"id", "required"}`; ids default to the `minecraft` namespace).
fn parse_tag_file(v: &Value) -> std::result::Result<(bool, Vec<(String, bool)>), String> {
    let replace = match v.get("replace") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(other) => return Err(format!("replace: not a boolean: {other}")),
    };
    let values = v.get("values").and_then(Value::as_array).ok_or("No key values")?;
    let mut out = Vec::with_capacity(values.len());
    for e in values {
        let (id, required) = match e {
            Value::String(s) => (s.as_str(), true),
            Value::Object(o) => (
                o.get("id").and_then(Value::as_str).ok_or("tag entry without id")?,
                match o.get("required") {
                    None => true,
                    Some(Value::Bool(b)) => *b,
                    Some(other) => return Err(format!("required: not a boolean: {other}")),
                },
            ),
            other => return Err(format!("invalid tag entry {other}")),
        };
        let (tag, bare) = match id.strip_prefix('#') {
            Some(t) => (true, t),
            None => (false, id),
        };
        let q = qualified(bare);
        if !valid_identifier(&q) {
            return Err(format!("Not a valid resource location: {id}"));
        }
        out.push((if tag { format!("#{q}") } else { q }, required));
    }
    Ok((replace, out))
}
fn valid_identifier(s: &str) -> bool {
    let Some((ns, path)) = s.split_once(':') else { return false };
    !ns.is_empty()
        && !path.is_empty()
        && ns.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'))
        && path.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'))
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

// vanilla: ResourceManagerRegistryLoadTask sorts by the *file* identifier
// (`<registry>/<path>.json`, Identifier.compareTo: path first, namespace second), so the ".json"
// suffix takes part: `a-b` < `a.b` < `a` < `a/b` < `a0`.
fn ordered(entries: &BTreeMap<String, Value>) -> Vec<&String> {
    let mut keys: Vec<_> = entries.keys().collect();
    keys.sort_by(|a, b| {
        let (an, ap) = a.split_once(':').unwrap_or(("minecraft", a));
        let (bn, bp) = b.split_once(':').unwrap_or(("minecraft", b));
        let file = |p: &str| p.bytes().chain(*b".json").collect::<Vec<u8>>();
        file(ap).cmp(&file(bp)).then_with(|| an.cmp(bn))
    });
    keys
}
