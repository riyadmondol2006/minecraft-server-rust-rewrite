//! vanilla 26.3 features: data loading (`worldgen/placed_feature`, `worldgen/feature`,
//! `worldgen/block_state_provider`), `FeatureSorter`, and `ChunkGenerator.applyBiomeDecoration`.

pub mod block_classes;
pub mod blocks;
pub mod f_bonus;
pub mod f_misc;
pub mod f_more;
pub mod f_nether_end;
pub mod f_patch;
pub mod f_sculk;
pub mod f_simple;
pub mod f_template;
pub mod fire;
pub mod jcoll;
pub mod kinds;
pub mod other_kinds;
pub mod placement;
pub mod predicate;
pub mod provider;
pub mod rule_test;
pub mod shape;
pub mod sorter;
pub mod survive;
pub mod tree;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use mc_data::{Block, BlockState};
use serde_json::Value;

use crate::bbox::BoundingBox;
use crate::biome::BiomeRegistry;
use crate::density::DfError;
use crate::density::parse::{Loader, PResult, normalize_id};
use crate::hooks::StructureHooks;
use crate::noise::SimplexNoise;
use crate::random::{Rng, WorldgenRandom};
use crate::region::WorldGenRegion;

use blocks::Tags;
use kinds::FeatureKind;
pub use other_kinds::FeatureImpl;
use placement::Placement;
use predicate::{BlockList, FluidMatch};
use provider::Provider;

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

/// Log a missing piece of behaviour once per process (no fake behaviour is substituted).
pub fn unimplemented_once(what: &'static str) {
    UNIMPLEMENTED_EVENTS.with(|c| c.set(c.get() + 1));
    static SEEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&what) {
        s.push(what);
        eprintln!("mc-worldgen: unimplemented: {what}");
    }
}

/// [`unimplemented_once`] for a dynamic subject (`what: detail`), logged once per pair.
pub fn unimplemented_dyn(what: &'static str, detail: &'static str) {
    UNIMPLEMENTED_EVENTS.with(|c| c.set(c.get() + 1));
    static SEEN: std::sync::Mutex<Vec<(&'static str, &'static str)>> = std::sync::Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&(what, detail)) {
        s.push((what, detail));
        eprintln!("mc-worldgen: unimplemented: {what} {detail}");
    }
}

thread_local! {
    static UNIMPLEMENTED_EVENTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Number of unimplemented behaviours (`unimplemented_dyn`) hit on this thread so far; callers
/// that must not accept a possibly divergent result compare it before and after a run.
pub fn unimplemented_events() -> u64 {
    UNIMPLEMENTED_EVENTS.with(|c| c.get())
}

/// A configured feature (vanilla `Feature`, 26.3 merges type + configuration).
pub struct Feature {
    pub id: Option<String>,
    pub kind: FeatureKind,
}

impl std::fmt::Debug for Feature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Feature({})", self.id.as_deref().unwrap_or("<inline>"))
    }
}

impl Feature {
    /// vanilla `Feature.place(level, generator, random, origin)`.
    pub fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, origin: (i32, i32, i32)) -> bool {
        self.kind.place(r, rnd, origin)
    }
}

/// vanilla `PlacedFeature` (`uid` = object identity, `eq_key` = record equality).
#[derive(Debug)]
pub struct PlacedFeature {
    pub uid: u32,
    pub eq_key: u64,
    pub id: Option<String>,
    pub feature: Arc<Feature>,
    pub placement: Vec<Placement>,
}

impl PlacedFeature {
    /// vanilla `PlacedFeature.place` (no biome check).
    pub fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, origin: (i32, i32, i32)) -> bool {
        placement::place(r, self, rnd, origin, false)
    }
}

/// Loads and caches worldgen registry entries used by features.
pub struct FeatureLoader<'a> {
    pub loader: &'a Loader<'a>,
    pub biomes: &'a BiomeRegistry,
    features: RefCell<HashMap<String, Arc<Feature>>>,
    placed: RefCell<HashMap<String, Arc<PlacedFeature>>>,
    providers: RefCell<HashMap<String, Arc<Provider>>>,
    tags: RefCell<HashMap<String, BlockList>>,
    next_uid: Cell<u32>,
    eq_keys: RefCell<HashMap<String, u64>>,
    loading: RefCell<Vec<String>>,
    pub unimplemented: RefCell<BTreeSet<String>>,
}

impl<'a> FeatureLoader<'a> {
    pub fn new(loader: &'a Loader<'a>, biomes: &'a BiomeRegistry) -> Self {
        FeatureLoader {
            loader,
            biomes,
            features: RefCell::default(),
            placed: RefCell::default(),
            providers: RefCell::default(),
            tags: RefCell::default(),
            next_uid: Cell::new(0),
            eq_keys: RefCell::default(),
            loading: RefCell::default(),
            unimplemented: RefCell::default(),
        }
    }

    fn uid(&self) -> u32 {
        let u = self.next_uid.get();
        self.next_uid.set(u + 1);
        u
    }

    fn enter(&self, id: &str) -> PResult<()> {
        let mut l = self.loading.borrow_mut();
        if l.iter().any(|x| x == id) {
            return err(format!("reference cycle through {id}"));
        }
        if l.len() > 64 {
            return err("feature references nested too deeply");
        }
        l.push(id.to_string());
        Ok(())
    }

    fn leave(&self) {
        self.loading.borrow_mut().pop();
    }

    /// `BuiltInRegistries.BLOCK.byNameCodec()`.
    pub fn block(&self, v: &Value) -> PResult<Block> {
        let s = v.as_str().ok_or_else(|| DfError("block id must be a string".into()))?;
        Block::from_name(&normalize_id(s)).ok_or_else(|| DfError(format!("unknown block {s}")))
    }

    /// `BlockState.CODEC` (a block id, or `{id, properties}`; invalid properties are ignored
    /// like vanilla's lenient property codec).
    pub fn block_state(&self, v: &Value) -> PResult<BlockState> {
        match v {
            Value::String(_) => Ok(self.block(v)?.default_state()),
            Value::Object(o) => {
                let id = o.get("id").or_else(|| o.get("Name")).ok_or_else(|| DfError("block state needs an id".into()))?;
                let mut s = self.block(id)?.default_state();
                if let Some(Value::Object(props)) = o.get("properties").or_else(|| o.get("Properties")) {
                    for (k, val) in props {
                        if let Some(vs) = val.as_str()
                            && let Some(n) = s.with(k, vs)
                        {
                            s = n;
                        }
                    }
                }
                Ok(s)
            }
            _ => err("expected block state"),
        }
    }

    /// A block tag (`#name` or `name`) resolved through the data pack.
    pub fn block_tag(&self, name: &str) -> PResult<BlockList> {
        let key = normalize_id(name.trim_start_matches('#'));
        if let Some(t) = self.tags.borrow().get(&key) {
            return Ok(t.clone());
        }
        let names = crate::tags::resolve_tag(self.loader, "block", &key).unwrap_or_default();
        let list = BlockList::from_list(names.iter().filter_map(|n| Block::from_name(n)).collect());
        self.tags.borrow_mut().insert(key, list.clone());
        Ok(list)
    }

    /// `HolderSet<Block>` (id, `#tag` or list of ids), element order preserved.
    pub fn block_list(&self, v: &Value) -> PResult<BlockList> {
        match v {
            Value::String(s) if s.starts_with('#') => self.block_tag(s),
            Value::String(_) => Ok(BlockList::from_list(vec![self.block(v)?])),
            Value::Array(a) => Ok(BlockList::from_list(a.iter().map(|x| self.block(x)).collect::<PResult<Vec<_>>>()?)),
            _ => err("invalid block holder set"),
        }
    }

    /// `HolderSet<Fluid>`.
    pub fn fluid_list(&self, v: &Value) -> PResult<Vec<FluidMatch>> {
        let one = |s: &str| -> PResult<Vec<FluidMatch>> {
            Ok(match normalize_id(s).as_str() {
                "minecraft:empty" => vec![FluidMatch::Empty],
                "minecraft:water" => vec![FluidMatch::Water],
                "minecraft:flowing_water" => vec![FluidMatch::FlowingWater],
                "minecraft:lava" => vec![FluidMatch::Lava],
                "minecraft:flowing_lava" => vec![FluidMatch::FlowingLava],
                "#minecraft:water" => vec![FluidMatch::Water, FluidMatch::FlowingWater],
                "#minecraft:lava" => vec![FluidMatch::Lava, FluidMatch::FlowingLava],
                o => return err(format!("unknown fluid {o}")),
            })
        };
        match v {
            Value::String(s) => one(s),
            Value::Array(a) => {
                let mut out = Vec::new();
                for x in a {
                    out.extend(one(x.as_str().ok_or_else(|| DfError("fluid must be a string".into()))?)?);
                }
                Ok(out)
            }
            _ => err("invalid fluid holder set"),
        }
    }

    /// `HolderSet<Biome>` as internal biome indices (biomes the generator never produces are dropped).
    pub fn biome_list(&self, v: &Value) -> PResult<Vec<u16>> {
        let items = crate::holder::holder_set(self.loader, "worldgen/biome", v)?;
        Ok(items.iter().filter_map(|i| i.as_str().and_then(|n| self.biomes.get(n))).collect())
    }

    /// `Holder<BlockStateProvider>` (registry reference or inline).
    pub fn provider(&self, v: &Value) -> PResult<Arc<Provider>> {
        if let Value::String(s) = v {
            let id = normalize_id(s);
            if let Some(p) = self.providers.borrow().get(&id) {
                return Ok(p.clone());
            }
            self.enter(&format!("provider {id}"))?;
            let r = self.loader.read_json("worldgen/block_state_provider", &id).and_then(|j| Provider::parse(self, &j));
            self.leave();
            let p = Arc::new(r.map_err(|e| DfError(format!("block state provider {id}: {}", e.0)))?);
            self.providers.borrow_mut().insert(id, p.clone());
            return Ok(p);
        }
        Ok(Arc::new(Provider::parse(self, v)?))
    }

    /// `Holder<Feature>`.
    pub fn feature(&self, v: &Value) -> PResult<Arc<Feature>> {
        if let Value::String(s) = v {
            let id = normalize_id(s);
            if let Some(f) = self.features.borrow().get(&id) {
                return Ok(f.clone());
            }
            self.enter(&format!("feature {id}"))?;
            let r = self.loader.read_json("worldgen/feature", &id).and_then(|j| FeatureKind::parse(self, &j));
            self.leave();
            let kind = r.map_err(|e| DfError(format!("feature {id}: {}", e.0)))?;
            let f = Arc::new(Feature { id: Some(id.clone()), kind });
            self.features.borrow_mut().insert(id, f.clone());
            return Ok(f);
        }
        Ok(Arc::new(Feature { id: None, kind: FeatureKind::parse(self, v)? }))
    }

    /// `Holder<PlacedFeature>`.
    pub fn placed_feature(&self, v: &Value) -> PResult<Arc<PlacedFeature>> {
        if let Value::String(s) = v {
            let id = normalize_id(s);
            if let Some(p) = self.placed.borrow().get(&id) {
                return Ok(p.clone());
            }
            self.enter(&format!("placed {id}"))?;
            let r = self.loader.read_json("worldgen/placed_feature", &id).and_then(|j| self.parse_placed(&j, Some(id.clone())));
            self.leave();
            let p = r.map_err(|e| DfError(format!("placed feature {id}: {}", e.0)))?;
            self.placed.borrow_mut().insert(id, p.clone());
            return Ok(p);
        }
        self.parse_placed(v, None)
    }

    fn parse_placed(&self, v: &Value, id: Option<String>) -> PResult<Arc<PlacedFeature>> {
        let fv = v.get("feature").ok_or_else(|| DfError("placed feature needs 'feature'".into()))?;
        let feature = self.feature(fv)?;
        let pl = v.get("placement").and_then(|p| p.as_array()).ok_or_else(|| DfError("placed feature needs 'placement'".into()))?;
        let placement = pl.iter().map(|p| Placement::parse(self, p)).collect::<PResult<Vec<_>>>()?;
        let uid = self.uid();
        // Record equality: same feature holder (registry id = reference identity) and equal
        // modifier records; modifiers holding non-record objects compare by identity.
        let record_safe = pl.iter().all(|p| {
            let t = p.get("type").and_then(|t| t.as_str()).map(normalize_id).unwrap_or_default();
            !matches!(
                t.as_str(),
                "minecraft:height_range"
                    | "minecraft:block_predicate_filter"
                    | "minecraft:environment_scan"
                    | "minecraft:randomly_selected"
            )
        });
        let key = match (&feature.id, record_safe) {
            (Some(fid), true) => format!("{fid}|{}", serde_json::to_string(pl).unwrap_or_default()),
            _ => format!("#uid{uid}"),
        };
        let eq_key = {
            let mut m = self.eq_keys.borrow_mut();
            let n = m.len() as u64;
            *m.entry(key).or_insert(n)
        };
        Ok(Arc::new(PlacedFeature { uid, eq_key, id, feature, placement }))
    }

    pub fn note_unimplemented(&self, what: &str) {
        self.unimplemented.borrow_mut().insert(what.to_string());
    }
}

/// Per-step data of `FeatureSorter.buildFeaturesPerStep`.
pub struct StepData {
    pub features: Vec<Arc<PlacedFeature>>,
    pub index: HashMap<u32, usize>,
}

/// Everything the features step needs (seed independent).
pub struct FeatureData {
    pub tags: Tags,
    /// `[biome][step]` placed features (vanilla `BiomeGenerationSettings.features()`).
    pub biome_steps: Vec<Vec<Vec<Arc<PlacedFeature>>>>,
    biome_keys: Vec<HashSet<u64>>,
    pub steps: Vec<StepData>,
    /// Membership in `biomeSource.possibleBiomes()`.
    pub possible: Vec<bool>,
    /// vanilla `Biome.BIOME_INFO_NOISE`.
    pub biome_info_noise: SimplexNoise,
    /// vanilla `Biome` temperature noises (freezing / snow).
    pub temperature: crate::biome::TemperatureNoises,
    /// Feature types present in the data but not implemented (placed as no-ops).
    pub unimplemented: Vec<String>,
}

impl FeatureData {
    pub fn load(loader: &Loader, biomes: &BiomeRegistry, possible_biomes: &[u16]) -> PResult<FeatureData> {
        // block tags used by template placement's shape updates (stairs, walls, fences, ...)
        crate::structure::processor::register_builtin_tags(loader)?;
        let fl = FeatureLoader::new(loader, biomes);
        let mut biome_steps = Vec::with_capacity(biomes.len());
        let mut biome_keys = Vec::with_capacity(biomes.len());
        for name in biomes.names() {
            let j = loader.read_json("worldgen/biome", name)?;
            let mut steps = Vec::new();
            let mut keys = HashSet::new();
            if let Some(Value::Array(list)) = j.get("features") {
                for step in list {
                    let mut v = Vec::new();
                    for item in crate::holder::holder_set(loader, "worldgen/placed_feature", step)? {
                        let pf = fl.placed_feature(&item).map_err(|e| DfError(format!("biome {name}: {}", e.0)))?;
                        keys.insert(pf.eq_key);
                        v.push(pf);
                    }
                    steps.push(v);
                }
            }
            biome_steps.push(steps);
            biome_keys.push(keys);
        }
        let steps = sorter::build_features_per_step(possible_biomes, |b| &biome_steps[b as usize]).map_err(DfError)?;
        let mut possible = vec![false; biomes.len()];
        for &b in possible_biomes {
            possible[b as usize] = true;
        }
        let unimplemented = fl.unimplemented.borrow().iter().cloned().collect();
        Ok(FeatureData {
            tags: Tags::load(loader)?,
            biome_steps,
            biome_keys,
            steps,
            possible,
            biome_info_noise: crate::noise::legacy_simplex(2345),
            temperature: crate::biome::TemperatureNoises::new(),
            unimplemented,
        })
    }

    /// No placed features, no feature tags (generators built for the terrain stages only).
    pub fn empty(biomes: &BiomeRegistry) -> FeatureData {
        FeatureData {
            tags: Tags::empty(),
            biome_steps: vec![Vec::new(); biomes.len()],
            biome_keys: vec![HashSet::new(); biomes.len()],
            steps: Vec::new(),
            possible: vec![false; biomes.len()],
            biome_info_noise: crate::noise::legacy_simplex(2345),
            temperature: crate::biome::TemperatureNoises::new(),
            unimplemented: Vec::new(),
        }
    }

    /// vanilla `BiomeGenerationSettings.hasFeature(feature)` (record equality).
    pub fn biome_has_feature(&self, biome: u16, pf: &PlacedFeature) -> bool {
        self.biome_keys.get(biome as usize).is_some_and(|k| k.contains(&pf.eq_key))
    }
}

/// vanilla `ChunkGenerator.applyBiomeDecoration` for the region's centre chunk. `hooks` = the
/// structure module (`None` = `generate-structures=false`).
pub fn apply_biome_decoration(r: &mut WorldGenRegion, hooks: Option<&dyn StructureHooks>) {
    let core = r.core;
    let fd = &core.features;
    let center = r.center();
    let origin = (center.x * 16, (core.dim_min_y >> 4) * 16, center.z * 16);
    let mut random = WorldgenRandom::xoroshiro(0);
    let decoration_seed = random.set_decoration_seed(core.seed, origin.0, origin.2);
    // Biomes stored in the 3x3 chunks, restricted to the source's possible biomes.
    let mut present = vec![false; fd.possible.len()];
    for dz in -1..=1 {
        for dx in -1..=1 {
            if let Some(c) = r.chunk((center.x + dx) * 16, (center.z + dz) * 16) {
                for &b in &c.biomes {
                    if let Some(p) = present.get_mut(b as usize) {
                        *p = true;
                    }
                }
            }
        }
    }
    for (b, p) in present.iter_mut().enumerate() {
        *p &= fd.possible[b];
    }
    let feature_steps = fd.steps.len();
    let steps = feature_steps.max(11);
    let writable = BoundingBox::new(
        center.x * 16,
        core.dim_min_y + 1,
        center.z * 16,
        center.x * 16 + 15,
        core.dim_min_y + core.dim_height - 1,
        center.z * 16 + 15,
    );
    for step in 0..steps {
        if let Some(h) = hooks {
            for index in 0..h.step_structure_count(step) {
                random.set_feature_seed(decoration_seed, index as i32, step as i32);
                h.place_structure(step, index, r, &mut random, writable);
            }
        }
        if step < feature_steps {
            let sd = &fd.steps[step];
            let mut idx: Vec<usize> = Vec::new();
            for (b, &p) in present.iter().enumerate() {
                if !p {
                    continue;
                }
                if let Some(list) = fd.biome_steps[b].get(step) {
                    for pf in list {
                        if let Some(&i) = sd.index.get(&pf.uid) {
                            idx.push(i);
                        }
                    }
                }
            }
            idx.sort_unstable();
            idx.dedup();
            for gi in idx {
                random.set_feature_seed(decoration_seed, gi as i32, step as i32);
                if r.current_feature.is_some() || std::env::var_os("MCRS_WG_TRACE").is_some() {
                    r.current_feature = Some(format!("step {step} #{gi} {:?}", sd.features[gi].id));
                }
                placement::place(r, &sd.features[gi], &mut random, origin, true);
            }
        }
    }
}
