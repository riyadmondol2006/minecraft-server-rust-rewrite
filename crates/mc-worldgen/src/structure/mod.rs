//! Structures (vanilla `net.minecraft.world.level.levelgen.structure` and the structure parts of
//! `ChunkGenerator` / `ChunkGeneratorStructureState` / `StructureManager`).
//!
//! * [`StructureRegistry`]: structures, structure sets, template pools, processor lists and NBT
//!   templates, read through `ResourceSource` (data packs override them like vanilla).
//! * [`StructureGenerator`]: one dimension + seed. [`StructureGenerator::create_starts`] is
//!   vanilla `ChunkGenerator.createStructures` (the `structure_starts` status),
//!   [`StructureGenerator::create_references`] is `createReferences`,
//!   [`StructureGenerator::place_in_chunk`] is the structure half of `applyBiomeDecoration`,
//!   [`StructureGenerator::beardifier`] is `Beardifier.forStructuresInChunk`, and
//!   [`locate`] is `findNearestMapStructure`.

pub mod beardifier;
pub mod block;
pub mod climate;
pub mod data;
pub mod geom;
pub mod integration;
pub mod jigsaw;
pub mod level;
pub mod locate;
pub mod nbt;
pub mod piece;
pub mod place;
pub mod placement;
pub mod processor;
pub mod rand;
pub mod shape;
pub mod start;
pub mod structures;
pub mod template;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use mc_data::BlockState;
use mc_registry::ResourceSource;
use mc_world::ChunkPos;
use serde_json::Value;

use crate::biome::BiomeSource;
use crate::density::DfError;
use crate::density::parse::{Loader, PResult, normalize_id};
use crate::generator::NoiseChunkGenerator;
use crate::tags::BlockSet;
use data::{BiomeNames, Decoration, GenContext, PlacementDef, StructureSetDef, TerrainAdjustment};
use geom::{BlockPos, Rotation};
use rand::WorldgenRandom;

pub use start::StructureStart;

/// vanilla: `Heightmap.Types`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Heightmap {
    WorldSurfaceWg,
    WorldSurface,
    OceanFloorWg,
    OceanFloor,
    MotionBlocking,
    MotionBlockingNoLeaves,
}

impl Heightmap {
    pub fn parse(s: &str) -> PResult<Heightmap> {
        Ok(match s {
            "WORLD_SURFACE_WG" => Heightmap::WorldSurfaceWg,
            "WORLD_SURFACE" => Heightmap::WorldSurface,
            "OCEAN_FLOOR_WG" => Heightmap::OceanFloorWg,
            "OCEAN_FLOOR" => Heightmap::OceanFloor,
            "MOTION_BLOCKING" => Heightmap::MotionBlocking,
            "MOTION_BLOCKING_NO_LEAVES" => Heightmap::MotionBlockingNoLeaves,
            o => return Err(DfError(format!("unknown heightmap type {o}"))),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Heightmap::WorldSurfaceWg => "WORLD_SURFACE_WG",
            Heightmap::WorldSurface => "WORLD_SURFACE",
            Heightmap::OceanFloorWg => "OCEAN_FLOOR_WG",
            Heightmap::OceanFloor => "OCEAN_FLOOR",
            Heightmap::MotionBlocking => "MOTION_BLOCKING",
            Heightmap::MotionBlockingNoLeaves => "MOTION_BLOCKING_NO_LEAVES",
        }
    }
}

/// The two 26.3 heightmap block tags (`#blocks_motion_in_heightmap[_no_leaves]`).
pub struct HeightmapTags {
    pub motion: BlockSet,
    pub motion_no_leaves: BlockSet,
}

impl HeightmapTags {
    /// vanilla: `Heightmap.Types.isOpaque()`.
    pub fn is_opaque(&self, hm: Heightmap, s: BlockState) -> bool {
        match hm {
            Heightmap::WorldSurfaceWg | Heightmap::WorldSurface => !s.is_air(),
            Heightmap::OceanFloorWg | Heightmap::OceanFloor => self.motion.contains(s.block()),
            Heightmap::MotionBlocking => self.motion.contains(s.block()) || s.has_fluid(),
            Heightmap::MotionBlockingNoLeaves => self.motion_no_leaves.contains(s.block()) || s.has_fluid(),
        }
    }
}

/// A structure type with its configuration (vanilla `StructureType` + codec fields).
#[derive(Clone, Debug)]
pub enum StructureKind {
    Jigsaw(Arc<jigsaw::JigsawConfig>),
    BuriedTreasure,
    DesertPyramid,
    EndCity,
    Fortress,
    Igloo,
    JungleTemple,
    Mansion,
    Mineshaft(structures::mineshaft::MineshaftType),
    Monument,
    NetherFossil(data::HeightProvider),
    OceanRuin(structures::ocean_ruin::OceanRuinConfig),
    RuinedPortal(Arc<Vec<structures::ruined_portal::Setup>>),
    Shipwreck { beached: bool },
    Stronghold,
    SwampHut,
}

/// vanilla: `Structure` (settings + type).
#[derive(Clone, Debug)]
pub struct StructureDef {
    pub name: String,
    pub biomes: BiomeNames,
    pub step: Decoration,
    pub terrain_adaptation: TerrainAdjustment,
    /// `spawn_overrides` as JSON (consumed by mob spawning, not by generation).
    pub spawn_overrides: Value,
    pub kind: StructureKind,
}

impl StructureDef {
    fn parse(loader: &Loader, name: &str, v: &Value) -> PResult<StructureDef> {
        let ty = normalize_id(data::get_str(v, "type")?);
        let biomes = BiomeNames::parse(loader, data::get(v, "biomes")?)?;
        let step = Decoration::parse(data::get_str(v, "step")?)?;
        let terrain_adaptation = match v.get("terrain_adaptation") {
            None => TerrainAdjustment::None,
            Some(t) => TerrainAdjustment::parse(t.as_str().ok_or_else(|| DfError("terrain_adaptation must be a string".into()))?)?,
        };
        let spawn_overrides = data::get(v, "spawn_overrides")?.clone();
        let kind = match ty.as_str() {
            "minecraft:jigsaw" => StructureKind::Jigsaw(Arc::new(jigsaw::JigsawConfig::parse(v, terrain_adaptation)?)),
            "minecraft:buried_treasure" => StructureKind::BuriedTreasure,
            "minecraft:desert_pyramid" => StructureKind::DesertPyramid,
            "minecraft:end_city" => StructureKind::EndCity,
            "minecraft:fortress" => StructureKind::Fortress,
            "minecraft:igloo" => StructureKind::Igloo,
            "minecraft:jungle_temple" => StructureKind::JungleTemple,
            "minecraft:woodland_mansion" => StructureKind::Mansion,
            "minecraft:mineshaft" => {
                StructureKind::Mineshaft(structures::mineshaft::MineshaftType::parse(data::get_str(v, "mineshaft_type")?)?)
            }
            "minecraft:ocean_monument" => StructureKind::Monument,
            "minecraft:nether_fossil" => StructureKind::NetherFossil(data::HeightProvider::parse(data::get(v, "height")?)?),
            "minecraft:ocean_ruin" => StructureKind::OceanRuin(structures::ocean_ruin::OceanRuinConfig::parse(v)?),
            "minecraft:ruined_portal" => StructureKind::RuinedPortal(Arc::new(structures::ruined_portal::Setup::parse_list(v)?)),
            "minecraft:shipwreck" => StructureKind::Shipwreck { beached: data::get_bool(v, "is_beached")? },
            "minecraft:stronghold" => StructureKind::Stronghold,
            "minecraft:swamp_hut" => StructureKind::SwampHut,
            o => return Err(DfError(format!("unimplemented: structure type {o}"))),
        };
        Ok(StructureDef { name: name.to_string(), biomes, step, terrain_adaptation, spawn_overrides, kind })
    }

    /// vanilla: `Structure.adjustBoundingBox`.
    pub fn adjust_bounding_box(&self, bb: geom::BoundingBox) -> geom::BoundingBox {
        if self.terrain_adaptation != TerrainAdjustment::None { bb.inflated_by(12) } else { bb }
    }
}

/// Dimension-independent structure data (vanilla registries `structure`, `structure_set`,
/// `template_pool`, `processor_list` plus the `StructureTemplateManager`).
pub struct StructureRegistry {
    pub source: Arc<dyn ResourceSource>,
    pub structures: Vec<StructureDef>,
    pub by_name: HashMap<String, usize>,
    pub sets: Vec<StructureSetDef>,
    pub set_by_name: HashMap<String, usize>,
    pub templates: template::TemplateManager,
    pub pools: jigsaw::PoolRegistry,
    pub processors: processor::ProcessorRegistry,
    pub heightmap_tags: HeightmapTags,
    block_tags: std::sync::Mutex<HashMap<String, Arc<BlockSet>>>,
    biome_tags: std::sync::Mutex<HashMap<String, Arc<std::collections::HashSet<String>>>>,
    /// Structure indices grouped by generation step, in registry order (`applyBiomeDecoration`).
    pub by_step: Vec<Vec<usize>>,
}

impl StructureRegistry {
    /// Load every structure and structure set (registry order = vanilla `TreeMap` order).
    pub fn load(source: Arc<dyn ResourceSource>) -> PResult<Arc<StructureRegistry>> {
        let loader = Loader::new(&*source);
        let mut structures = Vec::new();
        let mut by_name = HashMap::new();
        for name in data::list_registry(&loader, "worldgen/structure") {
            let v = loader.read_json("worldgen/structure", &name)?;
            let def = StructureDef::parse(&loader, &name, &v).map_err(|e| DfError(format!("structure {name}: {}", e.0)))?;
            by_name.insert(name.clone(), structures.len());
            structures.push(def);
        }
        let mut sets = Vec::new();
        let mut set_by_name = HashMap::new();
        for name in data::list_registry(&loader, "worldgen/structure_set") {
            let v = loader.read_json("worldgen/structure_set", &name)?;
            let placement =
                PlacementDef::parse(&loader, data::get(&v, "placement")?).map_err(|e| DfError(format!("structure set {name}: {}", e.0)))?;
            let list = data::get(&v, "structures")?
                .as_array()
                .ok_or_else(|| DfError(format!("structure set {name}: structures must be a list")))?;
            let mut entries = Vec::new();
            for e in list {
                let s = normalize_id(data::get_str(e, "structure")?);
                let idx = *by_name.get(&s).ok_or_else(|| DfError(format!("structure set {name}: unknown structure {s}")))?;
                let w = data::get_i32(e, "weight")?;
                if w <= 0 {
                    return Err(DfError(format!("structure set {name}: weight must be positive")));
                }
                entries.push((idx, w));
            }
            set_by_name.insert(name.clone(), sets.len());
            sets.push(StructureSetDef { name, structures: entries, placement });
        }
        for s in &sets {
            if let PlacementDef::Spreading(sp, _) = &s.placement
                && let Some((other, _)) = &sp.exclusion_zone
                && !set_by_name.contains_key(other)
            {
                return Err(DfError(format!("structure set {}: unknown exclusion set {other}", s.name)));
            }
        }
        let heightmap_tags = HeightmapTags {
            motion: BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap")?,
            motion_no_leaves: BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap_no_leaves")?,
        };
        processor::register_builtin_tags(&loader)?;
        let mut by_step = vec![Vec::new(); Decoration::COUNT];
        for (i, s) in structures.iter().enumerate() {
            by_step[s.step.ordinal()].push(i);
        }
        Ok(Arc::new(StructureRegistry {
            templates: template::TemplateManager::new(source.clone()),
            pools: jigsaw::PoolRegistry::new(),
            processors: processor::ProcessorRegistry::new(),
            source,
            structures,
            by_name,
            sets,
            set_by_name,
            heightmap_tags,
            block_tags: std::sync::Mutex::new(HashMap::new()),
            biome_tags: std::sync::Mutex::new(HashMap::new()),
            by_step,
        }))
    }

    /// A block tag (cached), e.g. `minecraft:features_cannot_replace`.
    pub fn block_tag(&self, tag: &str) -> PResult<Arc<BlockSet>> {
        let id = normalize_id(tag.trim_start_matches('#'));
        if let Some(t) = self.block_tags.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            return Ok(t.clone());
        }
        let loader = Loader::new(&*self.source);
        let set = Arc::new(BlockSet::load(&loader, &id)?);
        self.block_tags.lock().unwrap_or_else(|e| e.into_inner()).insert(id, set.clone());
        Ok(set)
    }

    /// Whether biome `name` is in biome tag `tag` (cached; a missing tag is empty).
    pub fn biome_tag_contains(&self, tag: &str, name: &str) -> bool {
        let id = normalize_id(tag.trim_start_matches('#'));
        let set = {
            let cached = self.biome_tags.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned();
            match cached {
                Some(s) => s,
                None => {
                    let loader = Loader::new(&*self.source);
                    let names = crate::tags::resolve_tag(&loader, "worldgen/biome", &id).unwrap_or_default();
                    let s = Arc::new(names.into_iter().collect::<std::collections::HashSet<String>>());
                    self.biome_tags.lock().unwrap_or_else(|e| e.into_inner()).insert(id, s.clone());
                    s
                }
            }
        };
        set.contains(name)
    }

    pub fn loader(&self) -> Loader<'_> {
        Loader::new(&*self.source)
    }
}

/// vanilla: `ChunkGeneratorStructureState` + the structure parts of `ChunkGenerator` for one
/// noise dimension and seed.
pub struct StructureGenerator {
    pub reg: Arc<StructureRegistry>,
    pub noise: NoiseChunkGenerator,
    pub seed: i64,
    /// Allowed internal biome indices per structure (`structure.biomes()` ∩ known biomes).
    pub structure_biomes: Vec<Vec<bool>>,
    /// Structure sets with a structure that can spawn in this dimension, in registry order.
    pub possible_sets: Vec<usize>,
    /// Structure set indices per structure (`getPlacementsForStructure`).
    pub placements_for_structure: Vec<Vec<usize>>,
    rings: OnceLock<HashMap<usize, Vec<ChunkPos>>>,
    temperature: OnceLock<crate::biome::TemperatureNoises>,
    /// `WorldOptions.generateStructures`.
    pub generate_structures: bool,
}

impl StructureGenerator {
    pub fn new(reg: Arc<StructureRegistry>, noise: NoiseChunkGenerator) -> PResult<StructureGenerator> {
        let core = &*noise.core;
        let nb = core.biomes.len();
        let possible = possible_biomes(&core.biome_source, nb);
        let loader = reg.loader();
        let mut structure_biomes = Vec::with_capacity(reg.structures.len());
        for s in &reg.structures {
            let mut v = vec![false; nb];
            for b in &s.biomes.0 {
                if let Some(i) = core.biomes.get(b) {
                    v[i as usize] = true;
                }
            }
            structure_biomes.push(v);
        }
        let _ = &loader;
        let any_possible = |si: usize| structure_biomes[si].iter().enumerate().any(|(i, &b)| b && possible[i]);
        let mut possible_sets = Vec::new();
        let mut placements_for_structure = vec![Vec::new(); reg.structures.len()];
        for (i, set) in reg.sets.iter().enumerate() {
            if set.structures.iter().any(|&(s, _)| any_possible(s)) {
                possible_sets.push(i);
                for &(s, _) in &set.structures {
                    if any_possible(s) {
                        placements_for_structure[s].push(i);
                    }
                }
            }
        }
        let seed = core.seed;
        Ok(StructureGenerator {
            reg,
            noise,
            seed,
            structure_biomes,
            possible_sets,
            placements_for_structure,
            rings: OnceLock::new(),
            temperature: OnceLock::new(),
            generate_structures: true,
        })
    }

    pub fn core(&self) -> &crate::generator::GeneratorCore {
        &self.noise.core
    }
    pub fn min_y(&self) -> i32 {
        self.core().dim_min_y
    }
    pub fn height(&self) -> i32 {
        self.core().dim_height
    }
    /// `LevelHeightAccessor.getMaxY` (inclusive).
    pub fn max_y(&self) -> i32 {
        self.min_y() + self.height() - 1
    }
    pub fn sea_level(&self) -> i32 {
        self.core().settings.sea_level
    }
    /// `ChunkGenerator.getMinY` (noise settings min y).
    pub fn gen_min_y(&self) -> i32 {
        self.core().settings.noise.min_y
    }
    /// vanilla: `new WorldGenerationContext(generator, heightAccessor)`.
    pub fn gen_context(&self) -> GenContext {
        let n = self.core().settings.noise;
        GenContext { min_y: self.min_y().max(n.min_y), height: self.height().min(n.height), sea_level: self.sea_level() }
    }
    /// vanilla `HolderSet<Structure>` from a string: `#tag` (entries in tag order, nested tags
    /// expanded in place) or a single structure id; unknown entries are skipped.
    pub fn structure_set(&self, v: &str) -> PResult<Vec<usize>> {
        let names = match v.strip_prefix('#') {
            Some(tag) => crate::tags::resolve_tag(&self.reg.loader(), "worldgen/structure", tag)?,
            None => vec![normalize_id(v)],
        };
        Ok(names.iter().filter_map(|n| self.reg.by_name.get(n).copied()).collect())
    }

    pub fn structure_index(&self, name: &str) -> Option<usize> {
        self.reg.by_name.get(&normalize_id(name)).copied()
    }

    /// vanilla: `ChunkGenerator.getBaseHeight` for any heightmap type (noise only, no structures).
    pub fn base_height(&self, x: i32, z: i32, hm: Heightmap) -> i32 {
        let c = self.core();
        let tags = &self.reg.heightmap_tags;
        crate::terrain::base_height(&c.state, &c.terrain, x, z, |s| tags.is_opaque(hm, s)).unwrap_or(c.dim_min_y)
    }
    /// vanilla: `getFirstFreeHeight`.
    pub fn first_free_height(&self, x: i32, z: i32, hm: Heightmap) -> i32 {
        self.base_height(x, z, hm)
    }
    /// vanilla: `getFirstOccupiedHeight`.
    pub fn first_occupied_height(&self, x: i32, z: i32, hm: Heightmap) -> i32 {
        self.base_height(x, z, hm) - 1
    }
    /// vanilla: `NoiseBasedChunkGenerator.getBaseColumn` -> (min y, states bottom-up).
    pub fn base_column(&self, x: i32, z: i32) -> (i32, Vec<BlockState>) {
        let c = self.core();
        let cfg = &c.terrain;
        if cfg.noise.height <= 0 {
            return (c.dim_min_y, Vec::new());
        }
        let vol = crate::volume::DensityVolume::unit(1, cfg.noise.height, 1, x, cfg.noise.min_y, z);
        let mut nc = crate::terrain::NoiseChunk::with_volume(&c.state, cfg, vol);
        let prog = &*c.state.program;
        let mut density = nc.ctx.acquire(vol.size());
        prog.sample_volume(&mut nc.ctx, c.state.router.final_density, &mut density, &vol);
        let mut out = vec![BlockState::AIR; vol.size_y as usize];
        for y in (0..vol.size_y).rev() {
            let d = density[vol.index_unchecked(0, y, 0)];
            let by = vol.block_y(y);
            out[y as usize] = nc.aquifer.compute_substance(prog, &mut nc.ctx, x, by, z, d as f64).unwrap_or(cfg.default_block);
        }
        nc.ctx.release(density);
        (cfg.noise.min_y, out)
    }

    /// vanilla: `Biome.coldEnoughToSnow(pos, seaLevel)` for an internal biome index.
    pub fn cold_enough_to_snow(&self, biome: u16, p: BlockPos) -> bool {
        let t = self.temperature.get_or_init(crate::biome::TemperatureNoises::new);
        t.cold_enough_to_snow(self.core().biomes.climate(biome), p.x, p.y, p.z, self.sea_level())
    }

    /// Stronghold-style ring positions per structure set (vanilla `generatePositions`).
    pub fn ring_positions(&self, set: usize) -> Option<&[ChunkPos]> {
        // vanilla computes the rings on the background executor, so the R-tree tie-break state
        // (per-thread last result) of the calling worldgen thread is not touched.
        self.rings
            .get_or_init(|| std::thread::scope(|s| s.spawn(|| placement::generate_all_ring_positions(self)).join().unwrap_or_default()))
            .get(&set)
            .map(|v| v.as_slice())
    }

    /// vanilla: `StructurePlacement.isStructureChunk`.
    pub fn is_structure_chunk(&self, set: usize, x: i32, z: i32) -> bool {
        placement::is_structure_chunk(self, set, x, z)
    }

    /// vanilla: `ChunkGenerator.createStructures` for a chunk without existing starts.
    /// Returns the valid starts, keyed by structure index, in creation order.
    pub fn create_starts(&self, pos: ChunkPos) -> Vec<StructureStart> {
        start::create_structures(self, pos)
    }
}

/// vanilla: `BiomeSource.possibleBiomes()` as a mask over internal biome indices.
pub fn possible_biomes(src: &BiomeSource, n: usize) -> Vec<bool> {
    let mut v = vec![false; n];
    match src {
        BiomeSource::MultiNoise(list) => {
            for (_, b) in &list.entries {
                v[*b as usize] = true;
            }
        }
        BiomeSource::TheEnd { end, highlands, midlands, islands, barrens } => {
            for b in [end, highlands, midlands, islands, barrens] {
                v[*b as usize] = true;
            }
        }
        BiomeSource::Fixed(b) => v[*b as usize] = true,
    }
    v
}

/// vanilla: `Structure.GenerationContext`.
pub struct GenCtx<'a> {
    pub g: &'a StructureGenerator,
    pub climate: &'a mut climate::ClimateCtx,
    pub random: WorldgenRandom,
    pub chunk: ChunkPos,
    pub structure: usize,
}

impl<'a> GenCtx<'a> {
    pub fn new(g: &'a StructureGenerator, climate: &'a mut climate::ClimateCtx, chunk: ChunkPos, structure: usize) -> Self {
        let mut random = WorldgenRandom::legacy(0);
        random.set_large_feature_seed(g.seed, chunk.x, chunk.z);
        GenCtx { g, climate, random, chunk, structure }
    }
    pub fn seed(&self) -> i64 {
        self.g.seed
    }
    pub fn min_block_x(&self) -> i32 {
        self.chunk.x << 4
    }
    pub fn min_block_z(&self) -> i32 {
        self.chunk.z << 4
    }
    /// `ChunkPos.getMiddleBlockX` (`getBlockX(8)`).
    pub fn middle_block_x(&self) -> i32 {
        (self.chunk.x << 4) + 8
    }
    pub fn middle_block_z(&self) -> i32 {
        (self.chunk.z << 4) + 8
    }
    pub fn block_x(&self, off: i32) -> i32 {
        (self.chunk.x << 4) + off
    }
    pub fn block_z(&self, off: i32) -> i32 {
        (self.chunk.z << 4) + off
    }
    fn valid(&self, biome: u16) -> bool {
        self.g.structure_biomes[self.structure].get(biome as usize).copied().unwrap_or(false)
    }
    /// vanilla: `GenerationContext.isValidBiome(stub)`.
    pub fn is_valid_biome(&mut self, p: BlockPos) -> bool {
        let b = self.climate.point(self.g.core(), p.x >> 2, p.y >> 2, p.z >> 2);
        self.valid(b)
    }
    /// vanilla: `couldStructureExistInColumn`.
    pub fn could_structure_exist_in_column(&mut self, bx: i32, bz: i32, min_y: i32, max_y: i32) -> bool {
        let structure = self.structure;
        let g = self.g;
        self.climate.column_any(g.core(), bx >> 2, min_y >> 2, max_y >> 2, bz >> 2, |b| {
            g.structure_biomes[structure].get(b as usize).copied().unwrap_or(false)
        })
    }
    /// vanilla: `couldValidBiomeExistInTerrainColumn`.
    pub fn could_valid_biome_exist_in_terrain_column(&mut self, bx: i32, bz: i32) -> bool {
        let (lo, hi) = (self.g.min_y() - 1, self.g.max_y());
        self.could_structure_exist_in_column(bx, bz, lo, hi)
    }
    /// vanilla: `couldValidBiomeExistOnTopOfChunkCenter`.
    pub fn could_valid_biome_exist_on_top_of_chunk_center(&mut self) -> bool {
        let (x, z) = (self.middle_block_x(), self.middle_block_z());
        self.could_valid_biome_exist_in_terrain_column(x, z)
    }
    /// vanilla: `BiomeResolver.getBiomesWithin` through the point resolver.
    pub fn biomes_within(&mut self, x: i32, y: i32, z: i32, r: i32) -> Vec<u16> {
        let (x0, y0, z0) = ((x - r) >> 2, (y - r) >> 2, (z - r) >> 2);
        let (x1, y1, z1) = ((x + r) >> 2, (y + r) >> 2, (z + r) >> 2);
        let mut out: Vec<u16> = Vec::new();
        for qz in z0..=z1 {
            for qx in x0..=x1 {
                for qy in y0..=y1 {
                    let b = self.climate.point(self.g.core(), qx, qy, qz);
                    if !out.contains(&b) {
                        out.push(b);
                    }
                }
            }
        }
        out
    }
    pub fn biome_name(&self, b: u16) -> &str {
        self.g.core().biomes.name(b)
    }
    pub fn first_occupied_height(&self, x: i32, z: i32, hm: Heightmap) -> i32 {
        self.g.first_occupied_height(x, z, hm)
    }
    pub fn first_free_height(&self, x: i32, z: i32, hm: Heightmap) -> i32 {
        self.g.first_free_height(x, z, hm)
    }
    /// vanilla: `Structure.getCornerHeights` (WORLD_SURFACE_WG first occupied heights).
    fn corner_heights(&self, min_x: i32, size_x: i32, min_z: i32, size_z: i32) -> [i32; 4] {
        let hm = Heightmap::WorldSurfaceWg;
        [
            self.first_occupied_height(min_x, min_z, hm),
            self.first_occupied_height(min_x, min_z + size_z, hm),
            self.first_occupied_height(min_x + size_x, min_z, hm),
            self.first_occupied_height(min_x + size_x, min_z + size_z, hm),
        ]
    }
    /// vanilla: `Structure.getMeanFirstOccupiedHeight`.
    pub fn mean_first_occupied_height(&self, min_x: i32, size_x: i32, min_z: i32, size_z: i32) -> i32 {
        let c = self.corner_heights(min_x, size_x, min_z, size_z);
        (c[0] + c[1] + c[2] + c[3]) / 4
    }
    /// vanilla: `Structure.getLowestY(context, minX, minZ, sizeX, sizeZ)`.
    pub fn lowest_y_at(&self, min_x: i32, min_z: i32, size_x: i32, size_z: i32) -> i32 {
        let c = self.corner_heights(min_x, size_x, min_z, size_z);
        c[0].min(c[1]).min(c[2].min(c[3]))
    }
    /// vanilla: `Structure.getLowestY(context, sizeX, sizeZ)` (from the chunk's min corner).
    pub fn lowest_y(&self, size_x: i32, size_z: i32) -> i32 {
        self.lowest_y_at(self.min_block_x(), self.min_block_z(), size_x, size_z)
    }
    /// vanilla: `Structure.getLowestYIn5by5Box`.
    pub fn lowest_y_in_5by5(&self, bx: i32, bz: i32, rot: Rotation) -> BlockPos {
        let (ox, oz) = match rot {
            Rotation::Clockwise90 => (-5, 5),
            Rotation::Clockwise180 => (-5, -5),
            Rotation::CounterClockwise90 => (5, -5),
            Rotation::None => (5, 5),
        };
        BlockPos::new(bx, self.lowest_y_at(bx, bz, ox, oz), bz)
    }
    /// vanilla: `Structure.onTopOfChunkCenterWithoutBiomeCheck` position.
    pub fn top_of_chunk_center(&self, hm: Heightmap) -> BlockPos {
        let (x, z) = (self.middle_block_x(), self.middle_block_z());
        BlockPos::new(x, self.first_occupied_height(x, z, hm), z)
    }
}

/// Result of `findGenerationPoint`: start position plus a deferred piece generator
/// (vanilla `GenerationStub`).
pub struct GenerationStub<'s> {
    pub position: BlockPos,
    pub pieces: StubPieces<'s>,
}

/// A lazily built piece list (vanilla `Consumer<StructurePiecesBuilder>`).
pub type PieceBuilder<'s> = Box<dyn FnOnce(&mut GenCtx<'_>) -> Vec<piece::StructurePiece> + 's>;

pub enum StubPieces<'s> {
    Built(Vec<piece::StructurePiece>),
    Deferred(PieceBuilder<'s>),
}
