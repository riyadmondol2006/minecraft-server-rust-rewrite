//! vanilla `FlatLevelSource` terrain: layers from the bottom of the world up
//! (`FlatLevelGeneratorSettings.layers`), heightmaps with vanilla's `Heightmap.Types` predicates.
//!
//! Not implemented (reported by [`FlatSettings::unimplemented`]): flat-world decoration
//! (`features: true`, `lakes: true` — vanilla runs the biome's features on flat terrain) and
//! `structure_overrides` (structures in flat worlds).

use std::sync::OnceLock;

use mc_data::{Block, BlockState};
use mc_registry::ResourceSource;
use mc_world::{Chunk, ChunkPos, ChunkStatus, HeightmapType};
use serde_json::Value;

use crate::ChunkGenerator;
use crate::density::DfError;
use crate::density::parse::{Loader, PResult, normalize_id};
use crate::proto::{Hm, HmPreds};
use crate::tags::BlockSet;

/// Superflat generator: a list of (block, thickness) layers from the bottom up.
pub struct FlatGenerator {
    pub min_y: i32,
    pub height: u32,
    pub layers: Vec<(BlockState, u32)>,
    pub biome: u16,
}

static TAG_PREDS: OnceLock<HmPreds> = OnceLock::new();

/// Load the heightmap block tags (`blocks_motion_in_heightmap`, `..._no_leaves`) from the data
/// pack for every [`FlatGenerator`] of this process (first call wins). Without it the generator
/// uses [`property_heightmap_preds`].
pub fn install_heightmap_tags(source: &dyn ResourceSource) -> PResult<()> {
    let loader = Loader::new(source);
    let preds = HmPreds {
        motion: BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap")?,
        motion_no_leaves: BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap_no_leaves")?,
    };
    let _ = TAG_PREDS.set(preds);
    Ok(())
}

/// The vanilla 26.3 heightmap tags derived from mc-data block properties: `blocks_motion` =
/// legacy-solid blocks except cobwebs, bamboo saplings and standing/wall signs; `blocks_motion_no_leaves` = that
/// minus `LeavesBlock`s. Equal to the vanilla tags for every block state (`tests/flat.rs`); data
/// packs that change the tags need [`install_heightmap_tags`].
pub fn property_heightmap_preds() -> &'static HmPreds {
    static P: OnceLock<HmPreds> = OnceLock::new();
    P.get_or_init(|| {
        let classes = |b: Block| {
            crate::feature::block_classes::BLOCK_CLASSES
                .iter()
                .find(|(n, _)| b.name().strip_prefix("minecraft:") == Some(*n))
                .map_or("", |(_, c)| *c)
        };
        let motion = |b: Block| {
            let s = b.default_state();
            let chain = classes(b);
            s.physical().solid
                && b.name() != "minecraft:cobweb"
                && b.name() != "minecraft:bamboo_sapling"
                && !chain.split(' ').any(|w| w == "StandingSignBlock" || w == "WallSignBlock")
        };
        let leaves = |b: Block| classes(b).split(' ').any(|w| w == "LeavesBlock");
        HmPreds { motion: BlockSet::from_fn(motion), motion_no_leaves: BlockSet::from_fn(|b| motion(b) && !leaves(b)) }
    })
}

/// The predicates [`FlatGenerator::generate`] uses (installed data tags, else the property rule).
pub fn heightmap_preds() -> &'static HmPreds {
    TAG_PREDS.get().unwrap_or_else(|| property_heightmap_preds())
}

const FINAL: [(HeightmapType, Hm); 4] = [
    (HeightmapType::WorldSurface, Hm::WorldSurface),
    (HeightmapType::OceanFloor, Hm::OceanFloor),
    (HeightmapType::MotionBlocking, Hm::MotionBlocking),
    (HeightmapType::MotionBlockingNoLeaves, Hm::MotionBlockingNoLeaves),
];

impl FlatGenerator {
    /// Vanilla default superflat: bedrock, 2 dirt, grass_block at y=-64..-61, plains.
    pub fn classic(plains_biome_id: u16) -> Self {
        let b = |n| BlockState::parse(n).unwrap();
        FlatGenerator {
            min_y: -64,
            height: 384,
            layers: vec![(b("bedrock"), 1), (b("dirt"), 2), (b("grass_block"), 1)],
            biome: plains_biome_id,
        }
    }

    /// vanilla `FlatLevelGeneratorSettings.layers` (one state per y from the bottom).
    pub fn layer_states(&self) -> Vec<BlockState> {
        let mut v = Vec::new();
        for &(s, n) in &self.layers {
            for _ in 0..n {
                v.push(s);
            }
        }
        v
    }

    /// The chunk at `pos` with explicit heightmap predicates.
    pub fn generate_with(&self, pos: ChunkPos, preds: &HmPreds) -> Chunk {
        let mut c = Chunk::new(pos, self.min_y, self.height, self.biome);
        let layers = self.layer_states();
        for (i, &state) in layers.iter().enumerate().take(self.height as usize) {
            let y = self.min_y + i as i32;
            for z in 0..16 {
                for x in 0..16 {
                    c.set_block(x, y, z, state);
                }
            }
        }
        // A FULL chunk keeps the four final heightmaps (the *_WG ones are dropped after FEATURES),
        // primed from the blocks with vanilla's per-type predicates.
        for (t, hm) in FINAL {
            c.recompute_heightmap(t, |s| preds.opaque(hm, s));
        }
        c.status = ChunkStatus::Full;
        c
    }

    /// vanilla `FlatLevelSource.getBaseHeight` (first free y above the highest matching layer).
    pub fn base_height(&self, hm: Hm) -> i32 {
        let layers = self.layer_states();
        let top = (layers.len() as i32 - 1).min(self.min_y + self.height as i32 - 1);
        let preds = heightmap_preds();
        let mut i = top;
        while i >= 0 {
            if preds.opaque(hm, layers[i as usize]) {
                return self.min_y + i + 1;
            }
            i -= 1;
        }
        self.min_y
    }

    /// vanilla `FlatLevelSource.getSpawnHeight`.
    pub fn spawn_height(&self) -> i32 {
        self.min_y + (self.height as usize).min(self.layer_states().len()) as i32
    }
}

/// Parsed vanilla `FlatLevelGeneratorSettings` (`generator-settings`, flat world presets).
#[derive(Clone, Debug)]
pub struct FlatSettings {
    pub layers: Vec<(BlockState, u32)>,
    pub biome: String,
    pub features: bool,
    pub lakes: bool,
    pub structure_overrides: Vec<String>,
}

impl FlatSettings {
    /// vanilla `FlatLevelGeneratorSettings.CODEC` (`layers` of `{block, height}` with heights in
    /// `[0, 4064]` and a sum of at most 4064, optional `biome` (unknown = plains like vanilla),
    /// `features`, `lakes`, `structure_overrides`).
    pub fn parse(v: &Value) -> PResult<FlatSettings> {
        let layers_v = v.get("layers").and_then(|l| l.as_array()).ok_or_else(|| DfError("flat settings need layers".into()))?;
        let mut layers = Vec::with_capacity(layers_v.len());
        let mut total = 0u64;
        for l in layers_v {
            let block = l.get("block").and_then(|b| b.as_str()).ok_or_else(|| DfError("flat layer needs a block".into()))?;
            let b = Block::from_name(&normalize_id(block)).ok_or_else(|| DfError(format!("unknown block {block}")))?;
            let h = l.get("height").and_then(|h| h.as_i64()).ok_or_else(|| DfError("flat layer needs a height".into()))?;
            if !(0..=4064).contains(&h) {
                return Err(DfError(format!("flat layer height {h} outside [0, 4064]")));
            }
            total += h as u64;
            layers.push((b.default_state(), h as u32));
        }
        if total > 4064 {
            return Err(DfError("Sum of layer heights is > 4064".into()));
        }
        let biome = v.get("biome").and_then(|b| b.as_str()).map(normalize_id).unwrap_or_else(|| "minecraft:plains".into());
        let flag = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
        let structure_overrides = match v.get("structure_overrides") {
            Some(Value::Array(a)) => a.iter().filter_map(|s| s.as_str().map(normalize_id)).collect(),
            Some(Value::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        };
        Ok(FlatSettings { layers, biome, features: flag("features"), lakes: flag("lakes"), structure_overrides })
    }

    /// A vanilla flat preset (`worldgen/flat_level_generator_preset/<name>`).
    pub fn preset(source: &dyn ResourceSource, name: &str) -> PResult<FlatSettings> {
        let loader = Loader::new(source);
        let v = loader.read_json("worldgen/flat_level_generator_preset", name)?;
        Self::parse(v.get("settings").ok_or_else(|| DfError(format!("preset {name} has no settings")))?)
    }

    /// The generator for these settings in a dimension of `min_y`/`height`; `biome_id` maps the
    /// biome name to its registry id (an unknown biome falls back to plains like vanilla).
    pub fn generator(&self, min_y: i32, height: u32, biome_id: impl Fn(&str) -> Option<u16>) -> PResult<FlatGenerator> {
        let biome = biome_id(&self.biome).or_else(|| biome_id("minecraft:plains")).ok_or_else(|| DfError("no plains biome id".into()))?;
        Ok(FlatGenerator { min_y, height, layers: self.layers.clone(), biome })
    }

    /// Parts of these settings vanilla would act on that [`FlatGenerator`] does not implement.
    pub fn unimplemented(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.features {
            v.push("flat world features (biome decoration on flat terrain)".to_string());
        }
        if self.lakes {
            v.push("flat world lava lakes".to_string());
        }
        if !self.structure_overrides.is_empty() {
            v.push(format!("flat world structures ({} structure sets)", self.structure_overrides.len()));
        }
        v
    }
}

impl ChunkGenerator for FlatGenerator {
    fn min_y(&self) -> i32 {
        self.min_y
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn sea_level(&self) -> i32 {
        -63
    }
    fn generate(&self, pos: ChunkPos) -> Chunk {
        self.generate_with(pos, heightmap_preds())
    }
    fn implemented_stages(&self) -> &'static [ChunkStatus] {
        &ChunkStatus::ALL
    }
}
