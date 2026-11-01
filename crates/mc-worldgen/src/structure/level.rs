//! The world access structure placement needs (vanilla `WorldGenLevel` as implemented by
//! `WorldGenRegion` during the `features` step), plus [`ChunkRegion`], a self-contained
//! implementation over generated chunks used by tests and the placement harness.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_world::ChunkPos;

use super::Heightmap;
use super::geom::BlockPos;
use super::rand::Rng;

/// `Block.UPDATE_KNOWN_SHAPE`: suppresses post-process marking in `WorldGenRegion.setBlock`.
pub const UPDATE_KNOWN_SHAPE: i32 = 16;

/// A scheduled tick requested during placement (vanilla `scheduleTick(pos, type, 0)`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScheduledTick {
    pub pos: BlockPos,
    /// Fluid or block id, e.g. `minecraft:water`.
    pub kind: String,
    pub delay: i32,
}

/// World access used by `StructurePiece.postProcess` and template placement.
///
/// Semantics follow `WorldGenRegion`: writes outside the chunk being decorated are refused
/// (`set_block` returns false), block entities are created on `set_block` for blocks that have
/// one, and heights are "first free y" (`getHeight`).
pub trait StructureLevel {
    fn min_y(&self) -> i32;
    fn height(&self) -> i32;
    fn max_y(&self) -> i32 {
        self.min_y() + self.height() - 1
    }
    fn seed(&self) -> i64;
    fn sea_level(&self) -> i32;
    fn block_state(&self, p: BlockPos) -> BlockState;
    /// vanilla: `WorldGenRegion.setBlock(pos, state, flags)`.
    fn set_block(&mut self, p: BlockPos, s: BlockState, flags: i32) -> bool;
    /// vanilla: `WorldGenRegion.getHeight(type, x, z)` (first free y).
    fn height_at(&mut self, hm: Heightmap, x: i32, z: i32) -> i32;
    /// vanilla: `WorldGenRegion.getBlockEntity` — the block entity NBT at `p`, if the block there
    /// has one (always contains `id`, `x`, `y`, `z`).
    fn block_entity(&mut self, p: BlockPos) -> Option<&mut Compound>;
    /// vanilla: `addFreshEntityWithPassengers` (entity NBT incl. `id` and `Pos`).
    fn add_entity(&mut self, nbt: Compound);
    /// vanilla: `scheduleTick` (fluid or block).
    fn schedule_tick(&mut self, tick: ScheduledTick);
    /// vanilla: `ChunkAccess.markPosForPostProcessing`.
    fn mark_pos_for_postprocessing(&mut self, p: BlockPos);
    /// vanilla: `PlacedFeature.place` for `minecraft:feature_pool_element` (implemented by the
    /// feature stage). Returns `Err` when features are not available.
    fn place_feature(&mut self, feature: &str, rng: &mut dyn Rng, origin: BlockPos) -> Result<bool, String>;
    /// vanilla: `LevelReader.getBiome(pos)` (fiddled zoom over chunk biomes) as a biome id.
    fn biome(&mut self, p: BlockPos) -> String;
    fn is_empty_block(&self, p: BlockPos) -> bool {
        self.block_state(p).is_air()
    }
    /// `level.getChunk(pos).markPosForPostProcessing` for blocks in `SHAPE_CHECK_BLOCKS`.
    fn mark_shape_check(&mut self, p: BlockPos) {
        self.mark_pos_for_postprocessing(p);
    }
    /// vanilla: `WorldGenRegion.getRandom()` (the region's own random, used by a few pieces).
    fn level_random(&mut self) -> &mut dyn Rng;
    /// vanilla: `BlockState.updateShape(level, level, pos, direction, neighborPos, neighborState,
    /// random)`, used by template placement without a known shape. Levels that cannot evaluate
    /// block shapes return the state unchanged.
    fn update_shape(
        &mut self,
        s: BlockState,
        _pos: BlockPos,
        _dir: super::geom::Direction,
        _npos: BlockPos,
        _ns: BlockState,
    ) -> BlockState {
        s
    }
}

/// Everything a chunk receives from structure placement besides block states.
#[derive(Default, Debug, Clone)]
pub struct ChunkExtras {
    pub block_entities: BTreeMap<BlockPos, Compound>,
    pub entities: Vec<Compound>,
    pub ticks: Vec<ScheduledTick>,
    pub post_processing: BTreeSet<BlockPos>,
    /// Feature placements requested by `FeaturePoolElement` (recorded when no feature stage).
    pub features: Vec<(String, BlockPos)>,
}

/// A chunk column of block states plus the six heightmaps (vanilla `ProtoChunk`).
#[derive(Clone)]
pub struct RegionChunk {
    pub pos: ChunkPos,
    pub min_y: i32,
    pub height: i32,
    /// `(y - min_y) * 256 + z * 16 + x` global state ids.
    pub blocks: Vec<u16>,
    /// Heightmaps as "first available" y; `None` = not yet primed.
    pub heightmaps: HashMap<Heightmap, [i32; 256]>,
    /// Internal biome indices, `((qy - min_qy) * 4 + qz) * 4 + qx` (as `ProtoChunk.biomes`).
    pub biomes: Vec<u16>,
    pub extras: ChunkExtras,
}

impl RegionChunk {
    pub fn from_proto(p: &crate::proto::ProtoChunk) -> Self {
        let mut heightmaps = HashMap::new();
        if let Some(v) = p.heightmap_values(crate::proto::Hm::WorldSurfaceWg) {
            heightmaps.insert(Heightmap::WorldSurfaceWg, v);
        }
        if let Some(v) = p.heightmap_values(crate::proto::Hm::OceanFloorWg) {
            heightmaps.insert(Heightmap::OceanFloorWg, v);
        }
        RegionChunk {
            pos: p.pos,
            min_y: p.min_y,
            height: p.height,
            blocks: p.blocks.clone(),
            heightmaps,
            biomes: p.biomes.clone(),
            extras: ChunkExtras::default(),
        }
    }
    #[inline]
    fn idx(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        if y < self.min_y || y >= self.min_y + self.height {
            return None;
        }
        Some(((y - self.min_y) * 256 + (z & 15) * 16 + (x & 15)) as usize)
    }
    pub fn get(&self, x: i32, y: i32, z: i32) -> BlockState {
        match self.idx(x, y, z) {
            Some(i) => BlockState(self.blocks[i]),
            None => BlockState::AIR,
        }
    }
    /// vanilla: `Heightmap.primeHeightmaps` for one type.
    pub fn prime(&mut self, hm: Heightmap, tags: &super::HeightmapTags) {
        let mut v = [self.min_y; 256];
        for z in 0..16 {
            for x in 0..16 {
                for y in (self.min_y..self.min_y + self.height).rev() {
                    if tags.is_opaque(hm, self.get(x, y, z)) {
                        v[(z * 16 + x) as usize] = y + 1;
                        break;
                    }
                }
            }
        }
        self.heightmaps.insert(hm, v);
    }
    /// vanilla: `ProtoChunk.getHeight` (primes missing heightmaps) as first available y.
    pub fn first_available(&mut self, hm: Heightmap, x: i32, z: i32, tags: &super::HeightmapTags) -> i32 {
        if !self.heightmaps.contains_key(&hm) {
            self.prime(hm, tags);
        }
        self.heightmaps[&hm][((z & 15) * 16 + (x & 15)) as usize]
    }
    /// vanilla: `ProtoChunk.setBlockState` for a chunk persisted at `terrain`: updates (or primes)
    /// the four final heightmaps; the `*_WG` heightmaps keep their terrain values.
    pub fn set(&mut self, x: i32, y: i32, z: i32, s: BlockState, tags: &super::HeightmapTags) -> Option<BlockState> {
        let i = self.idx(x, y, z)?;
        let old = BlockState(self.blocks[i]);
        self.blocks[i] = s.0;
        let mut to_prime = Vec::new();
        for hm in FINAL_HEIGHTMAPS {
            if self.heightmaps.contains_key(&hm) {
                self.update_heightmap(hm, x, y, z, s, tags);
            } else {
                to_prime.push(hm);
            }
        }
        for hm in to_prime {
            self.prime(hm, tags);
        }
        Some(old)
    }
    /// vanilla: `Heightmap.update`.
    fn update_heightmap(&mut self, hm: Heightmap, x: i32, y: i32, z: i32, s: BlockState, tags: &super::HeightmapTags) {
        let col = ((z & 15) * 16 + (x & 15)) as usize;
        let first = self.heightmaps[&hm][col];
        if y <= first - 2 {
            return;
        }
        if tags.is_opaque(hm, s) {
            if y >= first {
                self.heightmaps.get_mut(&hm).unwrap()[col] = y + 1;
            }
        } else if first - 1 == y {
            let mut ny = self.min_y;
            for yy in (self.min_y..y).rev() {
                if tags.is_opaque(hm, self.get(x, yy, z)) {
                    ny = yy + 1;
                    break;
                }
            }
            self.heightmaps.get_mut(&hm).unwrap()[col] = ny;
        }
    }
}

/// `ChunkStatus.FINAL_HEIGHTMAPS`.
pub const FINAL_HEIGHTMAPS: [Heightmap; 4] =
    [Heightmap::OceanFloor, Heightmap::WorldSurface, Heightmap::MotionBlocking, Heightmap::MotionBlockingNoLeaves];

/// A 3x3 neighbourhood of chunks around the chunk being decorated (vanilla `WorldGenRegion`
/// for the `features` step, write radius 0 for structures).
/// Places a `FeaturePoolElement`'s feature (`feature id, random, origin`).
pub type FeatureHook<'t> = Box<dyn FnMut(&str, &mut dyn Rng, BlockPos) -> Result<bool, String> + 't>;

pub struct ChunkRegion<'t> {
    pub center: ChunkPos,
    pub chunks: HashMap<(i32, i32), RegionChunk>,
    pub min_y: i32,
    pub height: i32,
    pub seed: i64,
    pub sea_level: i32,
    pub tags: &'t super::HeightmapTags,
    /// Biome zoom seed (`BiomeManager.obfuscateSeed(seed)`) and biome names by internal index.
    pub zoom_seed: i64,
    pub biome_names: &'t [String],
    /// Called for `FeaturePoolElement`s; `None` records the request in `extras.features`.
    pub feature_hook: Option<FeatureHook<'t>>,
    /// Stand-in for vanilla's region random (test level only; not vanilla's sequence).
    pub random: crate::random::WorldgenRandom,
}

impl<'t> ChunkRegion<'t> {
    fn chunk_of(&self, x: i32, z: i32) -> Option<&RegionChunk> {
        self.chunks.get(&(x >> 4, z >> 4))
    }
    fn chunk_of_mut(&mut self, x: i32, z: i32) -> Option<&mut RegionChunk> {
        self.chunks.get_mut(&(x >> 4, z >> 4))
    }
    fn in_write_zone(&self, p: BlockPos) -> bool {
        (p.x >> 4) == self.center.x && (p.z >> 4) == self.center.z
    }
}

/// Block entity type id for a state (vanilla `EntityBlock.newBlockEntity` type), if any.
pub fn block_entity_type(s: BlockState) -> Option<&'static str> {
    s.physical().block_entity_type
}

/// vanilla: `BlockState.getPostProcessPos` (mushrooms mark themselves, soul sand and magma blocks
/// mark the block above for bubble columns).
pub fn post_process_pos(s: BlockState, p: BlockPos) -> Option<BlockPos> {
    match s.block().name() {
        "minecraft:brown_mushroom" | "minecraft:red_mushroom" => Some(p),
        "minecraft:soul_sand" | "minecraft:magma_block" => Some(p.above()),
        _ => None,
    }
}

pub fn new_block_entity(id: &str, p: BlockPos) -> Compound {
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(id.to_string()));
    c.insert("x".into(), Tag::Int(p.x));
    c.insert("y".into(), Tag::Int(p.y));
    c.insert("z".into(), Tag::Int(p.z));
    c
}

impl StructureLevel for ChunkRegion<'_> {
    fn level_random(&mut self) -> &mut dyn Rng {
        &mut self.random
    }
    fn min_y(&self) -> i32 {
        self.min_y
    }
    fn height(&self) -> i32 {
        self.height
    }
    fn seed(&self) -> i64 {
        self.seed
    }
    fn sea_level(&self) -> i32 {
        self.sea_level
    }
    fn block_state(&self, p: BlockPos) -> BlockState {
        match self.chunk_of(p.x, p.z) {
            Some(c) => c.get(p.x, p.y, p.z),
            None => BlockState::AIR,
        }
    }
    fn set_block(&mut self, p: BlockPos, s: BlockState, flags: i32) -> bool {
        if !self.in_write_zone(p) {
            return false;
        }
        let tags = self.tags;
        let Some(c) = self.chunk_of_mut(p.x, p.z) else { return false };
        let Some(old) = c.set(p.x, p.y, p.z, s, tags) else { return true };
        if let Some(id) = block_entity_type(s) {
            c.extras.block_entities.insert(p, new_block_entity(id, p));
        } else if block_entity_type(old).is_some() {
            c.extras.block_entities.remove(&p);
        }
        if flags & UPDATE_KNOWN_SHAPE == 0
            && let Some(pp) = post_process_pos(s, p)
            && let Some(c) = self.chunk_of_mut(pp.x, pp.z)
        {
            c.extras.post_processing.insert(pp);
        }
        true
    }
    fn height_at(&mut self, hm: Heightmap, x: i32, z: i32) -> i32 {
        let tags = self.tags;
        match self.chunk_of_mut(x, z) {
            Some(c) => c.first_available(hm, x, z, tags),
            None => self.min_y,
        }
    }
    fn block_entity(&mut self, p: BlockPos) -> Option<&mut Compound> {
        let s = self.block_state(p);
        let c = self.chunk_of_mut(p.x, p.z)?;
        block_entity_type(s)?;
        c.extras.block_entities.get_mut(&p)
    }
    fn add_entity(&mut self, nbt: Compound) {
        let pos = nbt.get("Pos").and_then(|t| t.as_list()).map(|l| {
            let g = |i| l.get(i).and_then(|t| t.as_f64()).unwrap_or(0.0);
            (crate::mth::floor(g(0)), crate::mth::floor(g(2)))
        });
        let (x, z) = pos.unwrap_or((self.center.x * 16, self.center.z * 16));
        let center = self.center;
        let c = match self.chunks.contains_key(&(x >> 4, z >> 4)) {
            true => self.chunks.get_mut(&(x >> 4, z >> 4)),
            false => self.chunks.get_mut(&(center.x, center.z)),
        };
        if let Some(c) = c {
            c.extras.entities.push(nbt);
        }
    }
    fn schedule_tick(&mut self, tick: ScheduledTick) {
        if let Some(c) = self.chunk_of_mut(tick.pos.x, tick.pos.z) {
            c.extras.ticks.push(tick);
        }
    }
    fn mark_pos_for_postprocessing(&mut self, p: BlockPos) {
        if let Some(c) = self.chunk_of_mut(p.x, p.z) {
            c.extras.post_processing.insert(p);
        }
    }
    fn biome(&mut self, p: BlockPos) -> String {
        let min_qy = self.min_y >> 2;
        let quart = |qx: i32, qy: i32, qz: i32| -> u16 {
            match self.chunks.get(&(qx >> 2, qz >> 2)) {
                Some(c) if !c.biomes.is_empty() => {
                    let max_qy = (c.height >> 2) - 1;
                    let ly = (qy - min_qy).clamp(0, max_qy);
                    c.biomes[((ly * 4 + (qz & 3)) * 4 + (qx & 3)) as usize]
                }
                _ => 0,
            }
        };
        let b = crate::material::zoom_biome(self.zoom_seed, p.x, p.y, p.z, &quart);
        self.biome_names.get(b as usize).cloned().unwrap_or_default()
    }
    fn place_feature(&mut self, feature: &str, rng: &mut dyn Rng, origin: BlockPos) -> Result<bool, String> {
        if let Some(h) = self.feature_hook.as_mut() {
            return h(feature, rng, origin);
        }
        let center = self.center;
        if let Some(c) = self.chunks.get_mut(&(center.x, center.z)) {
            c.extras.features.push((feature.to_string(), origin));
        }
        Err(format!("unimplemented: feature placement ({feature}) needs the feature stage"))
    }
}
