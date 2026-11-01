//! Data-pack discovery and selection (`PackRepository`, `ServerPacksSource`,
//! `FolderRepositorySource`, `MinecraftServer.configurePackRepository`).
use crate::pack::parse_meta;
use crate::{DirSource, Error, FeatureSet, JarSource, KnownPack, PackStack, ResourceSource, Result};
use std::{collections::BTreeMap, path::Path, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackKind {
    /// The `vanilla` pack (required, always the lowest layer).
    Vanilla,
    /// Built-in feature pack inside the server jar (`PackSource.FEATURE`): never added automatically.
    Feature,
    /// Pack from `world/datapacks` (`PackSource.WORLD`): new packs are added automatically.
    World,
}

#[derive(Clone)]
pub struct AvailablePack {
    pub id: String,
    pub kind: PackKind,
    /// `pack.mcmeta` `features.enabled`
    pub requested_features: FeatureSet,
    /// Data format 121.0 supported (informational: incompatible packs still load, like vanilla)
    pub compatible: bool,
    pub compatibility: crate::PackCompatibility,
    pub known: Option<KnownPack>,
    source: Arc<dyn ResourceSource>,
}

/// `WorldDataConfiguration`: `DataPacks.Enabled/Disabled` plus the enabled feature flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldDataConfig {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
    pub features: FeatureSet,
}
impl Default for WorldDataConfig {
    /// `WorldDataConfiguration.DEFAULT`
    fn default() -> Self {
        Self { enabled: vec!["vanilla".into()], disabled: vec![], features: FeatureSet::VANILLA }
    }
}

/// A sub-directory of another source acting as a pack root.
struct SubSource {
    inner: Arc<dyn ResourceSource>,
    prefix: String,
}
impl ResourceSource for SubSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.inner.read(&format!("{}{path}", self.prefix))
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        self.inner
            .list(&format!("{}{prefix}", self.prefix))
            .into_iter()
            .filter_map(|p| p.strip_prefix(&self.prefix).map(str::to_owned))
            .collect()
    }
}

const BUILTIN_PACKS: [&str; 3] = ["minecart_improvements", "redstone_experiments", "trade_rebalance"];

fn builtin_known(name: &str) -> Option<KnownPack> {
    BUILTIN_PACKS.iter().find(|n| **n == name).map(|n| KnownPack {
        namespace: "minecraft",
        id: n,
        version: crate::CORE_PACK.version,
    })
}

pub struct PackRepository {
    vanilla: Arc<dyn ResourceSource>,
    world_dir: Option<std::path::PathBuf>,
    available: BTreeMap<String, AvailablePack>,
    selected: Vec<String>,
    /// Packs that were found but skipped (invalid metadata), for logging.
    pub skipped: Vec<(String, String)>,
}

impl PackRepository {
    /// `world_datapacks` is the `world/datapacks` folder (may not exist).
    pub fn new(vanilla: Arc<dyn ResourceSource>, world_datapacks: Option<&Path>) -> Result<Self> {
        let mut r = Self {
            vanilla,
            world_dir: world_datapacks.map(Path::to_path_buf),
            available: BTreeMap::new(),
            selected: vec![],
            skipped: vec![],
        };
        r.reload();
        Ok(r)
    }

    /// `PackRepository.reload`: rediscover packs; selection is kept for packs that still exist.
    pub fn reload(&mut self) {
        let mut found = BTreeMap::new();
        self.skipped.clear();
        found.insert(
            "vanilla".to_string(),
            AvailablePack {
                id: "vanilla".into(),
                kind: PackKind::Vanilla,
                // ServerPacksSource: the vanilla pack's metadata declares FeatureFlags.DEFAULT_FLAGS
                requested_features: FeatureSet::VANILLA,
                compatible: true,
                compatibility: crate::PackCompatibility::Compatible,
                known: Some(crate::CORE_PACK),
                source: self.vanilla.clone(),
            },
        );
        // built-in feature packs: data/minecraft/datapacks/<name>/pack.mcmeta in the vanilla jar
        let mut names = std::collections::BTreeSet::new();
        for p in self.vanilla.list("data/minecraft/datapacks/") {
            if let Some(rest) = p.strip_prefix("data/minecraft/datapacks/")
                && let Some((name, tail)) = rest.split_once('/')
                    && tail == "pack.mcmeta" {
                        names.insert(name.to_string());
                    }
        }
        for name in names {
            let src: Arc<dyn ResourceSource> =
                Arc::new(SubSource { inner: self.vanilla.clone(), prefix: format!("data/minecraft/datapacks/{name}/") });
            match parse_meta(src.as_ref()) {
                Ok(meta) => {
                    found.insert(
                        name.clone(),
                        AvailablePack {
                            id: name.clone(),
                            kind: PackKind::Feature,
                            requested_features: meta.features,
                            compatible: meta.compatible,
                            compatibility: meta.compatibility,
                            known: builtin_known(&name),
                            source: src,
                        },
                    );
                }
                Err(e) => self.skipped.push((name, e.0)),
            }
        }
        // world packs (FolderRepositorySource): directories and .zip files with a pack.mcmeta
        if let Some(dir) = &self.world_dir
            && let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name.contains('/') || name.contains('\\') {
                        continue;
                    }
                    let path = e.path();
                    let Ok(ft) = e.file_type() else { continue };
                    let src: Arc<dyn ResourceSource> = if ft.is_dir() && !ft.is_symlink() {
                        Arc::new(DirSource::new(&path))
                    } else if ft.is_file() && name.ends_with(".zip") {
                        match JarSource::new(&path) {
                            Ok(j) => Arc::new(j),
                            Err(err) => {
                                self.skipped.push((format!("file/{name}"), err.to_string()));
                                continue;
                            }
                        }
                    } else {
                        continue;
                    };
                    let id = format!("file/{name}");
                    match parse_meta(src.as_ref()) {
                        Ok(meta) => {
                            found.insert(
                                id.clone(),
                                AvailablePack {
                                    id,
                                    kind: PackKind::World,
                                    requested_features: meta.features,
                                    compatible: meta.compatible,
                                    compatibility: meta.compatibility,
                                    known: None,
                                    source: src,
                                },
                            );
                        }
                        Err(err) => self.skipped.push((id, err.0)),
                    }
                }
            }
        self.available = found;
        let sel = std::mem::take(&mut self.selected);
        self.set_selected(&sel);
    }

    pub fn is_available(&self, id: &str) -> bool {
        self.available.contains_key(id)
    }
    /// Available pack ids, sorted like vanilla's `TreeMap`.
    pub fn available_ids(&self) -> Vec<&str> {
        self.available.keys().map(String::as_str).collect()
    }
    pub fn available(&self, id: &str) -> Option<&AvailablePack> {
        self.available.get(id)
    }
    pub fn selected_ids(&self) -> &[String] {
        &self.selected
    }

    /// `PackRepository.setSelected` (`rebuildSelected`): unknown ids are dropped, required packs
    /// (`vanilla`) are inserted at the bottom when missing.
    pub fn set_selected(&mut self, ids: &[String]) {
        let mut out: Vec<String> = Vec::new();
        for id in ids {
            if self.available.contains_key(id) && !out.contains(id) {
                out.push(id.clone());
            }
        }
        if !out.iter().any(|i| i == "vanilla") && self.available.contains_key("vanilla") {
            out.insert(0, "vanilla".into());
        }
        self.selected = out;
    }

    /// `PackRepository.getRequestedFeatureFlags`
    pub fn requested_features(&self) -> FeatureSet {
        self.selected
            .iter()
            .filter_map(|id| self.available.get(id))
            .fold(FeatureSet::EMPTY, |acc, p| acc.join(p.requested_features))
    }

    /// `MinecraftServer.configurePackRepository`: apply the stored world data configuration to
    /// the available packs and return the effective one (what the server writes to level.dat).
    /// `init_mode` is true for a world that is being created.
    pub fn configure(&mut self, initial: &WorldDataConfig, init_mode: bool, safe_mode: bool) -> WorldDataConfig {
        let forced = if init_mode { FeatureSet::EMPTY } else { initial.features };
        let allowed = if init_mode { FeatureSet::ALL } else { initial.features };
        self.reload();
        if safe_mode {
            return self.configure_with_selection(&["vanilla".to_string()], forced, false);
        }
        let mut selected: Vec<String> = Vec::new();
        for id in &initial.enabled {
            if self.is_available(id)
                && !selected.contains(id) {
                    selected.push(id.clone());
                } // else: "Missing data pack"
        }
        let ids: Vec<String> = self.available.keys().cloned().collect();
        for id in ids {
            if initial.disabled.contains(&id) {
                continue;
            }
            let pack = &self.available[&id];
            let is_selected = selected.contains(&id);
            if !is_selected && pack.kind == PackKind::World && pack.requested_features.is_subset_of(allowed) {
                selected.push(id.clone()); // "Found new data pack, loading it automatically"
            }
            if is_selected && !pack.requested_features.is_subset_of(allowed) {
                selected.retain(|s| s != &id); // "requires features ... disabling pack"
            }
        }
        if selected.is_empty() {
            selected.push("vanilla".into());
        }
        self.configure_with_selection(&selected, forced, true)
    }

    fn configure_with_selection(&mut self, selected: &[String], forced: FeatureSet, disable_inactive: bool) -> WorldDataConfig {
        self.set_selected(selected);
        self.enable_forced_feature_packs(forced);
        let enabled = self.selected.clone();
        let disabled = if disable_inactive {
            self.available.keys().filter(|id| !enabled.contains(id)).cloned().collect()
        } else {
            vec![]
        };
        WorldDataConfig { enabled, disabled, features: self.requested_features().join(forced) }
    }

    /// `enableForcedFeaturePacks`: enable built-in feature packs that provide forced features.
    fn enable_forced_feature_packs(&mut self, forced: FeatureSet) {
        let mut missing = forced.subtract(self.requested_features());
        if missing.is_empty() {
            return;
        }
        let mut ids = self.selected.clone();
        let candidates: Vec<(String, FeatureSet)> = self
            .available
            .values()
            .filter(|p| p.kind == PackKind::Feature)
            .map(|p| (p.id.clone(), p.requested_features))
            .collect();
        for (id, feats) in candidates {
            if missing.is_empty() {
                break;
            }
            if !feats.is_empty() && feats.intersects(missing) && feats.is_subset_of(forced) && !ids.contains(&id) {
                ids.push(id);
                missing = missing.subtract(feats);
            }
        }
        self.set_selected(&ids);
    }

    /// Layer the selected packs (selection order = priority, later overrides earlier).
    pub fn build_stack(&self) -> Result<PackStack> {
        let mut stack = PackStack::default();
        for (id, why) in &self.skipped {
            stack.warn(format!("pack {id} skipped: {why}"));
        }
        for id in &self.selected {
            let p = &self.available[id];
            match p.kind {
                PackKind::Vanilla => stack.push_vanilla(p.source.clone()),
                // vanilla loads packs of other formats (compatibility is only shown in the UI)
                _ => stack.push_known(p.source.clone(), p.known.clone()).map_err(|e| Error(format!("pack {id}: {}", e.0)))?,
            }
        }
        Ok(stack)
    }
}
