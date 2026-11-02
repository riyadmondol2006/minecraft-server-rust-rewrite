//! Reloadable server resources (vanilla `ReloadableServerResources` + the reloadable registries:
//! loot tables, predicates, item modifiers, number providers; recipes; advancements; functions)
//! plus the enchantment registry and item tags they are resolved against.
//!
//! Loaded once in `Game::new` from the data-pack stack ([`load`] + [`install`]) and replaced as a
//! whole by `/reload`. Gameplay code takes a snapshot with [`get`] (an `Arc`, cheap to clone) and
//! never holds it across ticks.
//!
//! OWNERSHIP: agent C.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::enchant::Enchantments;
use crate::loot::LootData;
use crate::predicate::Tags;

#[derive(Default)]
pub struct Resources {
    /// `minecraft:item` tags: qualified tag name → item ids (sorted)
    pub item_tags: HashMap<String, Vec<u32>>,
    pub enchantments: Enchantments,
    /// `minecraft:enchantment` tags: qualified tag name → enchantment ids (tag order)
    pub enchantment_tags: HashMap<String, Vec<String>>,
    pub loot: LootData,
    pub recipes: crate::recipe::RecipeManager,
    /// advancements (`data/*/advancement/**.json`)
    pub advancements: crate::advancement::tree::Manager,
    /// data-pack functions and function tags
    pub functions: crate::command::functions::Functions,
    /// all tags of all registries (registry → qualified tag name → ids), for command arguments
    pub tags: mc_registry::TagPayload,
    /// entry names of the dynamic registries (registry order)
    pub registry_names: std::collections::BTreeMap<String, Vec<String>>,
    /// Problems found while loading (vanilla logs them and skips the element).
    pub errors: Vec<String>,
}

impl Resources {
    /// Whether tag `tag` (qualified, no `#`) exists in `registry` (e.g. `minecraft:block`).
    pub fn tag_exists(&self, registry: &str, tag: &str) -> bool {
        self.tags.get(registry).is_some_and(|m| m.contains_key(tag) || m.contains_key(&format!("#{tag}")))
    }
    /// Ids of tag `tag` in `registry`.
    pub fn tag_ids(&self, registry: &str, tag: &str) -> Option<&Vec<u32>> {
        let m = self.tags.get(registry)?;
        m.get(tag).or_else(|| m.get(&format!("#{tag}")))
    }
    pub fn item_in_tag(&self, tag: &str, item: i32) -> bool {
        let t = mc_registry::qualified(tag.trim_start_matches('#'));
        self.item_tags.get(&t).is_some_and(|v| v.binary_search(&(item as u32)).is_ok())
    }
}

/// Load everything from the data-pack stack (`source`) and the already-loaded dynamic registries.
pub fn load(source: &dyn mc_registry::ResourceSource, regs: &mc_registry::DataRegistries) -> Resources {
    let tags = Tags::new(regs);
    let registry_names = regs.registries.keys().map(|k| (k.clone(), tags.names(k))).collect();
    let mut r = Resources { tags: regs.all_tags().clone(), registry_names, ..Default::default() };
    if let Some(items) = regs.all_tags().get("minecraft:item") {
        for (k, v) in items {
            let mut v = v.clone();
            v.sort_unstable();
            r.item_tags.insert(k.clone(), v);
        }
    }
    if let Some(et) = regs.all_tags().get("minecraft:enchantment") {
        let names = tags.names("minecraft:enchantment");
        for (k, v) in et {
            r.enchantment_tags.insert(k.clone(), v.iter().filter_map(|i| names.get(*i as usize).cloned()).collect());
        }
    }
    let (ench, errs) = Enchantments::load(&tags);
    r.enchantments = ench;
    r.errors.extend(errs);
    let paths = source.list("data/");
    let (loot, errs) = LootData::load(source, &paths, &tags);
    r.loot = loot;
    r.errors.extend(errs);
    let (recipes, errs) = crate::recipe::RecipeManager::load(source, &paths, &tags);
    r.recipes = recipes;
    r.errors.extend(errs);
    let (adv, errs) = crate::advancement::tree::Manager::load(source, &paths, &tags);
    r.advancements = adv;
    r.errors.extend(errs);
    let (functions, errs) = crate::command::functions::Functions::load(source, &paths);
    r.functions = functions;
    r.errors.extend(errs);
    for e in &r.errors {
        tracing::error!("data pack: {e}");
    }
    tracing::info!(
        "Loaded {} loot tables, {} predicates, {} item modifiers, {} recipes, {} enchantments",
        r.loot.tables.len(),
        r.loot.predicates.len(),
        r.loot.modifiers.len(),
        r.recipes.len(),
        r.enchantments.list.len()
    );
    r
}

static CURRENT: RwLock<Option<Arc<Resources>>> = RwLock::new(None);

/// Make `r` the active resources (startup and `/reload`).
pub fn install(r: Resources) {
    *CURRENT.write() = Some(Arc::new(r));
}

/// The active resources (empty before [`install`], e.g. in unit tests that never load data).
pub fn get() -> Arc<Resources> {
    if let Some(r) = CURRENT.read().as_ref() {
        return r.clone();
    }
    static EMPTY: std::sync::OnceLock<Arc<Resources>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(|| Arc::new(Resources::default())).clone()
}

/// Test support: load the vanilla data pack from `reference/generated` (or `$MCRS_VANILLA`) once
/// and install it. Returns `None` when no vanilla data is available.
pub fn install_vanilla_for_tests() -> Option<Arc<Resources>> {
    use std::sync::OnceLock;
    static DONE: OnceLock<Option<()>> = OnceLock::new();
    DONE.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
        let source: Box<dyn mc_registry::ResourceSource> = if root.join("data").is_dir() {
            Box::new(mc_registry::DirSource::new(root))
        } else {
            let p = std::env::var("MCRS_VANILLA").ok()?;
            let p = std::path::PathBuf::from(p);
            if p.is_dir() { Box::new(mc_registry::DirSource::new(p)) } else { Box::new(mc_registry::JarSource::new(p).ok()?) }
        };
        let regs = mc_registry::DataRegistries::load(source.as_ref()).ok()?;
        crate::block::tags::install(&block_tags(&regs));
        install(load(source.as_ref(), &regs));
        Some(())
    })
    .as_ref()?;
    Some(get())
}

/// Block tags of `regs` keyed like `GameData::block_tags` (for tests).
pub fn block_tags(regs: &mc_registry::DataRegistries) -> HashMap<String, Vec<u32>> {
    regs.all_tags().get("minecraft:block").map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
}

/// Startup (from `Game::new`): load and install the resources from the data-pack stack, then
/// the world's saved data owned by agent C (random sequences, scoreboard, command storage) and
/// the player-progress directory.
/// A source with nothing in it (the bottom layer of the world-pack stack; vanilla data comes
/// from the base source).
struct EmptySource;
impl mc_registry::ResourceSource for EmptySource {
    fn read(&self, _path: &str) -> Option<Vec<u8>> {
        None
    }
    fn list(&self, _prefix: &str) -> Vec<String> {
        Vec::new()
    }
}

/// The vanilla source with the world's data packs (`world/datapacks`) on top.
struct WithWorldPacks {
    base: Arc<dyn mc_registry::ResourceSource>,
    packs: mc_registry::PackStack,
}
impl mc_registry::ResourceSource for WithWorldPacks {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.packs.read(path).or_else(|| self.base.read(path))
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut v = self.base.list(prefix);
        v.extend(self.packs.list(prefix));
        v.sort();
        v.dedup();
        v
    }
}

static SOURCE: parking_lot::Mutex<Option<(Arc<dyn mc_registry::ResourceSource>, std::path::PathBuf)>> = parking_lot::Mutex::new(None);

/// level.dat `Data.DataPacks` `{Enabled, Disabled}` (vanilla `DataPackConfig`); absent or
/// unreadable = the default `[vanilla]` / `[]` of a new world.
fn level_pack_lists(world_dir: &std::path::Path) -> (Vec<String>, Vec<String>) {
    let list = |c: &mc_nbt::Compound, k: &str| -> Vec<String> {
        match c.get(k) {
            Some(mc_nbt::Tag::List(l)) => l.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        }
    };
    let root = mc_anvil::read_gzip_nbt(world_dir.join("level.dat")).ok();
    let dp = root
        .as_ref()
        .and_then(|r| r.get("Data"))
        .and_then(|d| d.as_compound())
        .and_then(|d| d.get("DataPacks"))
        .and_then(|d| d.as_compound());
    match dp {
        Some(dp) => (list(dp, "Enabled"), list(dp, "Disabled")),
        None => (vec!["vanilla".to_owned()], Vec::new()),
    }
}

/// vanilla `MinecraftServer.configurePackRepository` for agent C's resources: the world's data
/// packs in `world/datapacks` are selected from level.dat's enabled/disabled lists (packs in
/// neither list are new and enabled automatically, packs listed as disabled stay off), like
/// vanilla. Registries and tags still come from the vanilla pack only.
fn with_world_packs(base: Arc<dyn mc_registry::ResourceSource>, world_dir: &std::path::Path) -> Arc<dyn mc_registry::ResourceSource> {
    if !world_dir.join("datapacks").is_dir() {
        return base;
    }
    let (enabled, disabled) = level_pack_lists(world_dir);
    match mc_registry::PackStack::from_world(Arc::new(EmptySource), world_dir, &enabled, &disabled) {
        Ok(packs) => {
            for w in packs.warnings() {
                tracing::info!("{w}");
            }
            Arc::new(WithWorldPacks { base, packs })
        }
        Err(e) => {
            tracing::error!("world data packs not loaded: {}", e.0);
            base
        }
    }
}

/// vanilla `/reload` for agent C's resources (loot, recipes, advancements, functions); returns
/// the number of load problems.
pub fn reload() -> usize {
    let Some((base, world)) = SOURCE.lock().clone() else { return 0 };
    let Some(data) = crate::data::installed() else { return 0 };
    let source = with_world_packs(base, &world);
    let r = load(source.as_ref(), &data.registries);
    let n = r.errors.len();
    install(r);
    n
}

/// The vanilla resource source given at startup (configured features, structures, …).
pub fn source() -> Option<Arc<dyn mc_registry::ResourceSource>> {
    SOURCE.lock().as_ref().map(|(s, _)| s.clone())
}

pub fn startup(source: Arc<dyn mc_registry::ResourceSource>, regs: &mc_registry::DataRegistries, world_dir: &std::path::Path, seed: i64) {
    *SOURCE.lock() = Some((source.clone(), world_dir.to_path_buf()));
    let source = with_world_packs(source, world_dir);
    install(load(source.as_ref(), regs));
    crate::loot::sequences::load(world_dir, seed);
    crate::command::scoreboard::load(world_dir);
    crate::command::storage::load(world_dir);
    crate::advancement::install(world_dir.to_path_buf());
}

/// `save-all` / autosave / stop (from `Game::save_all`): saved data and online players' stats.
pub fn save_all(sync: bool, online: &[uuid::Uuid]) {
    crate::loot::sequences::save(sync);
    crate::command::scoreboard::save(sync);
    crate::command::storage::save(sync);
    for id in online {
        crate::advancement::stats::save(id);
        crate::advancement::progress::save(id);
    }
}

/// A player left (from `Game::remove_player`, after the player data was saved).
pub fn player_left(id: &uuid::Uuid) {
    crate::advancement::stats::unload(id);
    crate::advancement::recipe_book::unload(id);
    crate::item::use_item::player_left(id);
    crate::advancement::progress::unload(id);
}
