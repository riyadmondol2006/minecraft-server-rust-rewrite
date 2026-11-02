//! Vanilla data needed at runtime: synchronized registries (in vanilla order), network tags,
//! dimension types, and a few registry ids the server uses directly. Loaded from the user's own
//! `server.jar` (or an extracted data directory) through mc-registry.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, anyhow};
use mc_protocol::packets::config::{KnownPack, RegistryData, RegistryEntry, RegistryTags, TagEntry, UpdateTags};
use mc_registry::{DataRegistries, ResourceSource};

/// Geometry and properties of one dimension type (vanilla `DimensionType`).
#[derive(Clone, Debug)]
pub struct DimensionType {
    pub name: String,
    pub id: i32,
    pub min_y: i32,
    pub height: u32,
    pub has_skylight: bool,
    pub has_ceiling: bool,
}

pub struct GameData {
    pub registries: DataRegistries,
    /// Packs offered in `select_known_packs` (vanilla: the known-pack info of the server's packs;
    /// mcrs loads synchronized registries from the vanilla pack only, so `minecraft:core`).
    pub known_packs: Vec<KnownPack>,
    /// `registry_data` for clients that accept `known_packs`: entries provided by those packs carry
    /// no data, all others their network NBT (vanilla `RegistrySynchronization.packRegistries`).
    pub registry_packets: Vec<RegistryData>,
    /// `registry_data` with every entry's network NBT, for clients that do not accept the known
    /// packs (vanilla `SynchronizeRegistriesTask.handleResponse` → `Set.of()`); built on first use.
    full_registry_packets: std::sync::OnceLock<Result<Vec<RegistryData>, String>>,
    pub tags_packet: UpdateTags,
    pub dimension_types: HashMap<String, DimensionType>,
    pub biome_names: Vec<String>,
    ids: HashMap<String, HashMap<String, i32>>,
    /// Block tags resolved to block-registry ids (for tool rules).
    pub block_tags: HashMap<String, Vec<u32>>,
    pub source_desc: String,
}

impl GameData {
    /// Locate vanilla data: explicit path (jar or directory), else `server.jar` next to the
    /// server, else `$MCRS_VANILLA`.
    pub fn locate(server_dir: &Path, explicit: Option<&Path>) -> anyhow::Result<PathBuf> {
        if let Some(p) = explicit {
            return Ok(p.to_owned());
        }
        for c in [server_dir.join("server.jar"), server_dir.join("vanilla.jar")] {
            if c.is_file() {
                return Ok(c);
            }
        }
        if let Ok(v) = std::env::var("MCRS_VANILLA") {
            return Ok(PathBuf::from(v));
        }
        Err(anyhow!(
            "vanilla data not found: put your official 26.3 server.jar next to mcrs, or pass --vanilla <server.jar|dir>"
        ))
    }

    /// Load data and return the resource source too (world generators read worldgen JSON from it
    /// at construction; drop it afterwards to free memory).
    pub fn load(path: &Path) -> anyhow::Result<(Arc<GameData>, Box<dyn ResourceSource>)> {
        let source: Box<dyn ResourceSource> = if path.is_dir() {
            Box::new(mc_registry::DirSource::new(path))
        } else {
            Box::new(mc_registry::JarSource::new(path).with_context(|| format!("reading {}", path.display()))?)
        };
        let data = Self::from_source(source.as_ref(), path.display().to_string())?;
        Ok((data, source))
    }

    pub fn from_source(source: &dyn ResourceSource, desc: String) -> anyhow::Result<Arc<GameData>> {
        let registries = DataRegistries::load(source).map_err(|e| anyhow!("{e}"))?;
        let mut ids: HashMap<String, HashMap<String, i32>> = HashMap::new();
        for synced in registries.synced() {
            let mut m = HashMap::new();
            for (i, e) in synced.entries.iter().enumerate() {
                m.insert(e.id.clone(), i as i32);
            }
            ids.insert(synced.id.clone(), m);
        }
        let in_use = registries.known_packs_in_use();
        let known_packs = in_use.iter().map(protocol_pack).collect();
        let registry_packets = registries
            .synced_for(&in_use)
            .map(registry_data)
            .map_err(|e| anyhow!("encoding synchronized registries: {}", e.0))?;
        for (reg, entries) in &registries.registries {
            if ids.contains_key(reg) {
                continue;
            }
            if let Some(names) = registries.entry_names(reg) {
                ids.insert(reg.clone(), names.iter().enumerate().map(|(i, n)| (n.to_string(), i as i32)).collect());
            }
            let _ = entries;
        }

        // vanilla: TagNetworkSerialization.serializeTagsToNetwork over networkSafeRegistries
        // (synchronized registries + static registries).
        let synced: std::collections::HashSet<&str> = mc_registry::SYNCHRONIZED_REGISTRIES.iter().copied().collect();
        let mut tag_regs = Vec::new();
        let mut block_tags = HashMap::new();
        for (reg, tags) in registries.tags_for_sync() {
            let networkable = synced.contains(reg.as_str()) || mc_data::registry::by_name(reg).is_some();
            if reg == "minecraft:block" {
                for (t, v) in tags {
                    block_tags.insert(t.clone(), v.clone());
                }
            }
            if !networkable || tags.is_empty() {
                continue;
            }
            tag_regs.push(RegistryTags {
                registry: reg.clone(),
                tags: tags
                    .iter()
                    .map(|(name, v)| TagEntry { name: name.clone(), entries: v.iter().map(|x| *x as i32).collect() })
                    .collect(),
            });
        }

        let mut dimension_types = HashMap::new();
        for (name, &id) in ids.get("minecraft:dimension_type").ok_or_else(|| anyhow!("no dimension types"))? {
            let j = registries
                .get_json("minecraft:dimension_type", name)
                .ok_or_else(|| anyhow!("dimension type {name} missing"))?;
            let min_y = j.get("min_y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let height = j.get("height").and_then(|v| v.as_u64()).unwrap_or(256) as u32;
            dimension_types.insert(
                name.clone(),
                DimensionType {
                    name: name.clone(),
                    id,
                    min_y,
                    height,
                    has_skylight: j.get("has_skylight").and_then(|v| v.as_bool()).unwrap_or(true),
                    has_ceiling: j.get("has_ceiling").and_then(|v| v.as_bool()).unwrap_or(false),
                },
            );
        }
        let biome_names = registries
            .entry_names("minecraft:worldgen/biome")
            .ok_or_else(|| anyhow!("no biome registry"))?
            .into_iter()
            .map(str::to_owned)
            .collect();
        Ok(Arc::new(GameData {
            known_packs,
            registry_packets,
            full_registry_packets: std::sync::OnceLock::new(),
            tags_packet: UpdateTags { registries: tag_regs },
            dimension_types,
            biome_names,
            ids,
            block_tags,
            registries,
            source_desc: desc,
        }))
    }

    /// `registry_data` packets with the network NBT of every entry (clients without the offered
    /// known packs). An entry the network codecs cannot encode fails the whole set, with its id.
    pub fn full_registry_packets(&self) -> Result<&[RegistryData], &str> {
        self.full_registry_packets
            .get_or_init(|| self.registries.synced_for(&[]).map(registry_data).map_err(|e| e.0))
            .as_ref()
            .map(Vec::as_slice)
            .map_err(String::as_str)
    }

    /// Read `assets/minecraft/lang/en_us.json` from the vanilla jar (or its nested
    /// `META-INF/versions/*/server-*.jar` inside the bundler) or an extracted directory.
    pub fn load_language(path: &Path) -> anyhow::Result<HashMap<String, String>> {
        const LANG: &str = "assets/minecraft/lang/en_us.json";
        const MAX: u64 = 64 * 1024 * 1024;
        let bytes = if path.is_dir() {
            std::fs::read(path.join(LANG))?
        } else {
            use std::io::Read;
            let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)?;
            let direct = zip.by_name(LANG).ok().map(|f| {
                let mut v = Vec::new();
                f.take(MAX).read_to_end(&mut v).map(|_| v)
            });
            match direct {
                Some(r) => r?,
                None => {
                    let inner = zip
                        .file_names()
                        .find(|n| n.starts_with("META-INF/versions/") && n.ends_with(".jar"))
                        .map(str::to_owned)
                        .ok_or_else(|| anyhow!("no en_us.json in {}", path.display()))?;
                    let mut jar = Vec::new();
                    zip.by_name(&inner)?.take(512 * 1024 * 1024).read_to_end(&mut jar)?;
                    let mut z2 = zip::ZipArchive::new(std::io::Cursor::new(jar))?;
                    let mut v = Vec::new();
                    z2.by_name(LANG)?.take(MAX).read_to_end(&mut v)?;
                    v
                }
            }
        };
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Protocol id of `entry` in a synchronized/dynamic registry.
    pub fn id(&self, registry: &str, entry: &str) -> Option<i32> {
        self.ids.get(registry)?.get(entry).copied()
    }

    /// Entry name of a protocol id in a synchronized/dynamic registry.
    pub fn name_of(&self, registry: &str, id: i32) -> Option<&str> {
        self.ids.get(registry)?.iter().find(|(_, v)| **v == id).map(|(k, _)| k.as_str())
    }

    pub fn registry_len(&self, registry: &str) -> usize {
        self.ids.get(registry).map(|m| m.len()).unwrap_or(0)
    }

    pub fn world_clocks(&self) -> Vec<(String, i32)> {
        let mut v: Vec<_> = self
            .ids
            .get("minecraft:world_clock")
            .map(|m| m.iter().map(|(k, v)| (k.clone(), *v)).collect())
            .unwrap_or_default();
        v.sort_by_key(|(_, id)| *id);
        v
    }

    pub fn block_in_tag(&self, tag: &str, block: u16) -> bool {
        let t = tag.strip_prefix('#').unwrap_or(tag);
        let t = mc_registry::qualified(t);
        self.block_tags.get(&t).is_some_and(|v| v.contains(&(block as u32)))
    }
}

static INSTALLED: std::sync::OnceLock<Arc<GameData>> = std::sync::OnceLock::new();

/// Make the running server's data reachable from code that has no `Ctx` (inventory sync
/// helpers called by commands/RPC). First call wins.
pub fn install(d: Arc<GameData>) {
    let _ = INSTALLED.set(d);
}

/// The data installed by [`install`] (`None` in unit tests that never start a server).
pub fn installed() -> Option<&'static GameData> {
    INSTALLED.get().map(|a| &**a)
}

fn protocol_pack(k: &mc_registry::KnownPack) -> KnownPack {
    KnownPack { namespace: k.namespace.into(), id: k.id.into(), version: k.version.into() }
}

fn registry_data(synced: Vec<mc_registry::SyncedRegistry>) -> Vec<RegistryData> {
    synced
        .into_iter()
        .map(|r| RegistryData {
            registry: r.id,
            entries: r.entries.into_iter().map(|e| RegistryEntry { id: e.id, data: e.data }).collect(),
        })
        .collect()
}
