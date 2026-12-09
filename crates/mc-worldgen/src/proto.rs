//! A vanilla `ProtoChunk` for the generation stages: flat block storage, per-section non-air
//! counts, quart biomes, the six heightmaps, post-processing marks and the generation side data
//! (block entities, scheduled ticks, entities) written by features.

use mc_data::{Block, BlockState};
use mc_world::{BiomeContainer, BlockContainer, Chunk, ChunkPos, ChunkSection, ChunkStatus, Heightmap, HeightmapType};

use crate::tags::BlockSet;

/// vanilla `Heightmap.Types` (ordinal order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hm {
    WorldSurfaceWg = 0,
    WorldSurface = 1,
    OceanFloorWg = 2,
    OceanFloor = 3,
    MotionBlocking = 4,
    MotionBlockingNoLeaves = 5,
}

impl Hm {
    pub const ALL: [Hm; 6] =
        [Hm::WorldSurfaceWg, Hm::WorldSurface, Hm::OceanFloorWg, Hm::OceanFloor, Hm::MotionBlocking, Hm::MotionBlockingNoLeaves];
    /// vanilla `ChunkStatus.WORLDGEN_HEIGHTMAPS` (statuses before `terrain` completes).
    pub const WORLDGEN: [Hm; 2] = [Hm::WorldSurfaceWg, Hm::OceanFloorWg];
    /// vanilla `ChunkStatus.FINAL_HEIGHTMAPS` (EnumSet order).
    pub const FINAL: [Hm; 4] = [Hm::WorldSurface, Hm::OceanFloor, Hm::MotionBlocking, Hm::MotionBlockingNoLeaves];

    pub fn serialization_key(self) -> &'static str {
        match self {
            Hm::WorldSurfaceWg => "WORLD_SURFACE_WG",
            Hm::WorldSurface => "WORLD_SURFACE",
            Hm::OceanFloorWg => "OCEAN_FLOOR_WG",
            Hm::OceanFloor => "OCEAN_FLOOR",
            Hm::MotionBlocking => "MOTION_BLOCKING",
            Hm::MotionBlockingNoLeaves => "MOTION_BLOCKING_NO_LEAVES",
        }
    }

    pub fn world_type(self) -> HeightmapType {
        match self {
            Hm::WorldSurfaceWg => HeightmapType::WorldSurfaceWg,
            Hm::WorldSurface => HeightmapType::WorldSurface,
            Hm::OceanFloorWg => HeightmapType::OceanFloorWg,
            Hm::OceanFloor => HeightmapType::OceanFloor,
            Hm::MotionBlocking => HeightmapType::MotionBlocking,
            Hm::MotionBlockingNoLeaves => HeightmapType::MotionBlockingNoLeaves,
        }
    }
}

/// The data-driven heightmap predicates (`blocks_motion_in_heightmap[_no_leaves]` block tags).
#[derive(Clone, Debug)]
pub struct HmPreds {
    pub motion: BlockSet,
    pub motion_no_leaves: BlockSet,
}

impl HmPreds {
    /// vanilla: `Heightmap.Types.isOpaque`.
    #[inline]
    pub fn opaque(&self, t: Hm, s: BlockState) -> bool {
        match t {
            Hm::WorldSurfaceWg | Hm::WorldSurface => !s.is_air(),
            Hm::OceanFloorWg | Hm::OceanFloor => self.motion.contains(s.block()),
            Hm::MotionBlocking => self.motion.contains(s.block()) || crate::state::has_fluid(s),
            Hm::MotionBlockingNoLeaves => self.motion_no_leaves.contains(s.block()) || crate::state::has_fluid(s),
        }
    }
}

/// Read-only access to the biome-stage chunks around a chunk being generated (vanilla `WorldGenRegion`).
pub type Region<'r> = dyn Fn(i32, i32) -> Option<&'r ProtoChunk> + 'r;

/// A block entity created during generation (vanilla keeps the NBT of proto chunks; mcrs keeps
/// the fields worldgen sets).
#[derive(Clone, Debug, PartialEq)]
pub struct BlockEntity {
    /// Block entity type id; `None` = vanilla's `DUMMY` placeholder (created from the block state
    /// when the chunk is promoted).
    pub id: Option<&'static str>,
    pub loot_table: Option<String>,
    pub loot_table_seed: i64,
    /// Spawner entity id (`SpawnData.entity.id`).
    pub spawner_entity: Option<String>,
    /// Extra structured data set by features (e.g. beehive occupants count, brushable item seeds).
    pub extra: Vec<(String, String)>,
}

impl BlockEntity {
    pub fn dummy() -> Self {
        BlockEntity { id: None, loot_table: None, loot_table_seed: 0, spawner_entity: None, extra: Vec::new() }
    }
}

/// A scheduled tick as stored by vanilla `ProtoChunkTicks` (delay saved as 0; unique per
/// position + type, first insertion kept), position absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledTick {
    pub pos: (i32, i32, i32),
    /// Block or fluid registry name.
    pub kind: &'static str,
    /// vanilla `TickPriority` value (`NORMAL` = 0).
    pub priority: i32,
}

/// An entity added during generation (end crystals).
#[derive(Clone, Debug, PartialEq)]
pub struct GenEntity {
    pub id: &'static str,
    pub pos: (f64, f64, f64),
    pub extra: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct ProtoChunk {
    pub pos: ChunkPos,
    pub min_y: i32,
    pub height: i32,
    /// Index: `(y - min_y) * 256 + z * 16 + x`.
    pub blocks: Vec<u16>,
    section_non_air: Vec<u16>,
    /// Internal biome indices, index `((qy - min_qy) * 4 + qz) * 4 + qx`.
    pub biomes: Vec<u16>,
    /// Heightmaps as absolute "first available" y (vanilla `getFirstAvailable`), `None` = absent.
    heightmaps: [Option<Box<[i32; 256]>>; 6],
    /// Persisted status is at least `terrain` (heightmapsAfter = FINAL instead of WORLDGEN).
    final_heightmaps: bool,
    void_air: BlockState,
    /// vanilla `ChunkAccess.postProcessing` (packed `x | y << 4 | z << 8` per section, duplicates kept).
    pub post_processing: Vec<Vec<u16>>,
    /// Block entities by absolute position, insertion-ordered.
    pub block_entities: Vec<((i32, i32, i32), BlockEntity)>,
    pub block_ticks: Vec<ScheduledTick>,
    pub fluid_ticks: Vec<ScheduledTick>,
    pub entities: Vec<GenEntity>,
    /// `blocks` packed per section while the chunk waits at the edge of the loaded area
    /// ([`Self::compact`]); `blocks` is empty meanwhile.
    packed: Option<Box<[BlockContainer]>>,
}

#[inline(always)]
fn is_air(s: BlockState) -> bool {
    s.is_air()
}

impl ProtoChunk {
    /// Pack the block array into paletted sections (≈ 196 KB → ≈ 20 KB in the overworld) while
    /// the chunk waits; [`Self::expand`] restores it exactly. Not a vanilla operation.
    pub fn compact(&mut self) {
        if self.packed.is_some() || self.blocks.is_empty() {
            return;
        }
        let secs: Box<[BlockContainer]> = self.blocks.chunks(4096).map(|v| BlockContainer::from_values(v, BlockState::COUNT)).collect();
        self.packed = Some(secs);
        self.blocks = Vec::new();
    }

    /// Undo [`Self::compact`] (no-op if not packed).
    pub fn expand(&mut self) {
        if let Some(secs) = self.packed.take() {
            let mut v = Vec::with_capacity(secs.len() * 4096);
            for s in secs.iter() {
                v.extend(s.to_values());
            }
            self.blocks = v;
        }
    }

    pub fn is_compact(&self) -> bool {
        self.packed.is_some()
    }

    pub fn new(pos: ChunkPos, min_y: i32, height: i32) -> Self {
        let n = (height as usize) * 256;
        let sections = (height / 16) as usize;
        ProtoChunk {
            pos,
            min_y,
            height,
            blocks: vec![0; n],
            section_non_air: vec![0; sections],
            biomes: vec![0; (height as usize / 4) * 16],
            heightmaps: Default::default(),
            final_heightmaps: false,
            void_air: Block::from_name("minecraft:void_air").map(|b| b.default_state()).unwrap_or(BlockState::AIR),
            post_processing: vec![Vec::new(); sections],
            block_entities: Vec::new(),
            block_ticks: Vec::new(),
            fluid_ticks: Vec::new(),
            entities: Vec::new(),
            packed: None,
        }
    }

    /// A chunk rebuilt from another server's state (the `mcrs-accel` mod's decoration input):
    /// blocks (`(y - min_y) * 256 + z * 16 + x`), biomes, the heightmaps that exist (absolute first
    /// available y) and whether the persisted status is `terrain` or later (final heightmaps live).
    pub fn from_snapshot(
        pos: ChunkPos,
        min_y: i32,
        height: i32,
        blocks: Vec<u16>,
        biomes: Vec<u16>,
        heightmaps: [Option<Box<[i32; 256]>>; 6],
        final_heightmaps: bool,
    ) -> Self {
        let mut c = ProtoChunk::new(pos, min_y, height);
        debug_assert_eq!(blocks.len(), c.blocks.len());
        for (sec, chunk) in blocks.chunks(4096).enumerate() {
            c.section_non_air[sec] = chunk.iter().filter(|&&b| !is_air(BlockState(b))).count() as u16;
        }
        c.blocks = blocks;
        c.biomes = biomes;
        c.heightmaps = heightmaps;
        c.final_heightmaps = final_heightmaps;
        c
    }

    /// A biome-only view (no block storage), used as a read-only neighbour for biome lookups.
    pub fn biome_only(pos: ChunkPos, min_y: i32, height: i32, biomes: Vec<u16>) -> Self {
        ProtoChunk {
            pos,
            min_y,
            height,
            blocks: Vec::new(),
            section_non_air: Vec::new(),
            biomes,
            heightmaps: Default::default(),
            final_heightmaps: false,
            void_air: BlockState::AIR,
            post_processing: Vec::new(),
            block_entities: Vec::new(),
            block_ticks: Vec::new(),
            fluid_ticks: Vec::new(),
            entities: Vec::new(),
            packed: None,
        }
    }

    #[inline(always)]
    pub fn max_y(&self) -> i32 {
        self.min_y + self.height - 1
    }

    #[inline(always)]
    pub fn is_outside(&self, y: i32) -> bool {
        y < self.min_y || y > self.max_y()
    }

    /// vanilla: `ProtoChunk.getBlockState` (`VOID_AIR` outside the build height).
    #[inline(always)]
    pub fn get(&self, x: i32, y: i32, z: i32) -> BlockState {
        if self.is_outside(y) {
            return self.void_air;
        }
        BlockState(self.blocks[((y - self.min_y) as usize) * 256 + ((z & 15) as usize) * 16 + (x & 15) as usize])
    }

    /// vanilla: `LevelChunkSection.setBlockState` (no heightmap update).
    #[inline(always)]
    pub fn set_raw(&mut self, x: i32, y: i32, z: i32, s: BlockState) -> BlockState {
        let i = ((y - self.min_y) as usize) * 256 + ((z & 15) as usize) * 16 + (x & 15) as usize;
        let old = BlockState(self.blocks[i]);
        self.blocks[i] = s.0;
        let sec = ((y - self.min_y) >> 4) as usize;
        if !is_air(old) {
            self.section_non_air[sec] -= 1;
        }
        if !is_air(s) {
            self.section_non_air[sec] += 1;
        }
        old
    }

    pub fn section_has_only_air(&self, section_index: usize) -> bool {
        self.section_non_air[section_index] == 0
    }

    /// vanilla: `ChunkAccess.getHighestFilledSectionIndex` (-1 if all empty).
    pub fn highest_filled_section_index(&self) -> i32 {
        for i in (0..self.section_non_air.len()).rev() {
            if self.section_non_air[i] != 0 {
                return i as i32;
            }
        }
        -1
    }

    /// Whether the persisted status is at least `terrain` (final heightmaps are live).
    pub fn has_final_heightmaps(&self) -> bool {
        self.final_heightmaps
    }

    /// vanilla: `getOrCreateHeightmapUnprimed`.
    pub fn create_heightmap_unprimed(&mut self, t: Hm) {
        let min = self.min_y;
        let h = &mut self.heightmaps[t as usize];
        if h.is_none() {
            *h = Some(Box::new([min; 256]));
        }
    }

    /// vanilla: `Heightmap.update`.
    pub fn heightmap_update(&mut self, t: Hm, x: i32, y: i32, z: i32, s: BlockState, preds: &HmPreds) -> bool {
        let idx = ((x & 15) + (z & 15) * 16) as usize;
        let first = match &self.heightmaps[t as usize] {
            Some(h) => h[idx],
            None => return false,
        };
        if y <= first - 2 {
            return false;
        }
        if preds.opaque(t, s) {
            if y >= first {
                self.heightmaps[t as usize].as_mut().unwrap()[idx] = y + 1;
                return true;
            }
        } else if first - 1 == y {
            let mut yy = y - 1;
            while yy >= self.min_y {
                if preds.opaque(t, self.get(x, yy, z)) {
                    self.heightmaps[t as usize].as_mut().unwrap()[idx] = yy + 1;
                    return true;
                }
                yy -= 1;
            }
            let min = self.min_y;
            self.heightmaps[t as usize].as_mut().unwrap()[idx] = min;
            return true;
        }
        false
    }

    /// vanilla: `Heightmap.primeHeightmaps` (an existing heightmap keeps its value in columns
    /// without a matching block, a new one starts at the minimum y).
    pub fn prime_heightmaps(&mut self, types: &[Hm], preds: &HmPreds) {
        if types.is_empty() {
            return;
        }
        for &t in types {
            self.create_heightmap_unprimed(t);
        }
        let top = match self.highest_filled_section_index() {
            -1 => self.min_y,
            i => self.min_y + i * 16,
        } + 16;
        let mut pending: Vec<Hm> = Vec::with_capacity(types.len());
        for x in 0..16 {
            for z in 0..16 {
                pending.clear();
                pending.extend_from_slice(types);
                let mut y = top - 1;
                while y >= self.min_y {
                    let s = self.get(x, y, z);
                    if s.block() != Block(0) {
                        let mut i = 0;
                        while i < pending.len() {
                            let t = pending[i];
                            if preds.opaque(t, s) {
                                self.heightmaps[t as usize].as_mut().unwrap()[(x + z * 16) as usize] = y + 1;
                                pending.remove(i);
                            } else {
                                i += 1;
                            }
                        }
                        if pending.is_empty() {
                            break;
                        }
                    }
                    y -= 1;
                }
            }
        }
    }

    /// vanilla: `ChunkAccess.getHeight(type, x, z)` (= first available - 1), priming if needed.
    pub fn get_height(&mut self, t: Hm, x: i32, z: i32, preds: &HmPreds) -> i32 {
        if self.heightmaps[t as usize].is_none() {
            self.prime_heightmaps(&[t], preds);
        }
        self.heightmaps[t as usize].as_ref().unwrap()[((x & 15) + (z & 15) * 16) as usize] - 1
    }

    /// vanilla: `ProtoChunk.setBlockState` during generation: heightmaps of the persisted status
    /// (`heightmapsAfter`) are updated, missing ones primed.
    pub fn set_block_state(&mut self, x: i32, y: i32, z: i32, s: BlockState, preds: &HmPreds) -> BlockState {
        if self.is_outside(y) {
            return self.void_air;
        }
        let sec = ((y - self.min_y) >> 4) as usize;
        if self.section_non_air[sec] == 0 && s.block() == Block(0) {
            return s;
        }
        let old = self.set_raw(x & 15, y, z & 15, s);
        let types: &[Hm] = if self.final_heightmaps { &Hm::FINAL } else { &Hm::WORLDGEN };
        let mut to_prime: [Option<Hm>; 4] = [None; 4];
        let mut n = 0;
        for &t in types {
            if self.heightmaps[t as usize].is_some() {
                self.heightmap_update(t, x & 15, y, z & 15, s, preds);
            } else {
                to_prime[n] = Some(t);
                n += 1;
            }
        }
        if n > 0 {
            let list: Vec<Hm> = to_prime[..n].iter().flatten().copied().collect();
            self.prime_heightmaps(&list, preds);
        }
        old
    }

    /// End of vanilla `ChunkStatusTasks.buildTerrain`: prime the final heightmaps; the chunk's
    /// persisted status becomes `terrain` (later writes update the final heightmaps).
    pub fn finish_terrain(&mut self, preds: &HmPreds) {
        self.prime_heightmaps(&[Hm::MotionBlocking, Hm::MotionBlockingNoLeaves, Hm::OceanFloor, Hm::WorldSurface], preds);
        self.final_heightmaps = true;
    }

    /// vanilla: `ProtoChunk.markPosForPostProcessing` (ignored outside the build height).
    pub fn mark_post_processing(&mut self, x: i32, y: i32, z: i32) {
        if self.is_outside(y) {
            return;
        }
        let sec = ((y - self.min_y) >> 4) as usize;
        self.post_processing[sec].push(((x & 15) | ((y & 15) << 4) | ((z & 15) << 8)) as u16);
    }

    /// Absolute positions of the post-processing marks (multiset, section order).
    pub fn post_processing_positions(&self) -> Vec<(i32, i32, i32)> {
        let (bx, bz) = (self.pos.x * 16, self.pos.z * 16);
        let mut out = Vec::new();
        for (sec, list) in self.post_processing.iter().enumerate() {
            let by = self.min_y + sec as i32 * 16;
            for &p in list {
                out.push((bx + (p & 15) as i32, by + ((p >> 4) & 15) as i32, bz + ((p >> 8) & 15) as i32));
            }
        }
        out
    }

    /// Block entity at an absolute position.
    pub fn block_entity(&self, pos: (i32, i32, i32)) -> Option<&BlockEntity> {
        self.block_entities.iter().find(|(p, _)| *p == pos).map(|(_, b)| b)
    }

    pub fn block_entity_mut(&mut self, pos: (i32, i32, i32)) -> Option<&mut BlockEntity> {
        self.block_entities.iter_mut().find(|(p, _)| *p == pos).map(|(_, b)| b)
    }

    pub fn set_block_entity(&mut self, pos: (i32, i32, i32), be: BlockEntity) {
        match self.block_entities.iter_mut().find(|(p, _)| *p == pos) {
            Some(e) => e.1 = be,
            None => self.block_entities.push((pos, be)),
        }
    }

    /// vanilla `ProtoChunkTicks.schedule` (deduplicated by position + type).
    pub fn schedule_tick(&mut self, fluid: bool, t: ScheduledTick) {
        let list = if fluid { &mut self.fluid_ticks } else { &mut self.block_ticks };
        if !list.iter().any(|e| e.pos == t.pos && e.kind == t.kind) {
            list.push(t);
        }
    }

    pub fn remove_block_entity(&mut self, pos: (i32, i32, i32)) {
        self.block_entities.retain(|(p, _)| *p != pos);
    }

    /// Biome index at quart coords (chunk-local x/z 0..4, absolute y clamped like vanilla).
    pub fn noise_biome(&self, qx: i32, qy: i32, qz: i32) -> u16 {
        let min_q = self.min_y >> 2;
        let max_q = min_q + (self.height >> 2) - 1;
        let qy = qy.clamp(min_q, max_q);
        self.biomes[(((qy - min_q) * 4 + (qz & 3)) * 4 + (qx & 3)) as usize]
    }

    /// Convert to an `mc_world::Chunk`, mapping internal biome indices through `biome_ids`.
    pub fn to_chunk(&self, biome_ids: &[u16], status: ChunkStatus) -> Chunk {
        let mut c = Chunk::new(self.pos, self.min_y, self.height as u32, biome_ids.first().copied().unwrap_or(0));
        for (si, sec) in c.sections.iter_mut().enumerate() {
            let base = si * 4096;
            let blocks: Vec<u16> = (0..4096)
                .map(|i| {
                    let (y, z, x) = (i >> 8, (i >> 4) & 15, i & 15);
                    self.blocks[base + y * 256 + z * 16 + x]
                })
                .collect();
            let biomes: Vec<u16> = (0..64)
                .map(|i| {
                    let (y, z, x) = (i >> 4, (i >> 2) & 3, i & 3);
                    biome_ids[self.biomes[((si * 4 + y) * 4 + z) * 4 + x] as usize]
                })
                .collect();
            *sec = ChunkSection::empty(0);
            sec.blocks = BlockContainer::from_values(&blocks, BlockState::COUNT);
            sec.biomes = BiomeContainer::from_values(&biomes, biome_ids.len().max(1));
            sec.recount();
        }
        for t in Hm::ALL {
            if let Some(h) = &self.heightmaps[t as usize] {
                let mut hm = Heightmap::new(t.world_type());
                for (dst, src) in hm.heights.iter_mut().zip(h.iter()) {
                    *dst = (src - self.min_y) as u16;
                }
                c.heightmaps.push(hm);
            }
        }
        c.status = status;
        c
    }

    /// Heightmap values as absolute first-available y (for differential tests).
    pub fn heightmap_values(&self, t: Hm) -> Option<[i32; 256]> {
        self.heightmaps[t as usize].as_deref().copied()
    }
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    #[test]
    fn compact_expand_round_trip_is_exact() {
        let mut p = ProtoChunk::new(ChunkPos::new(3, -7), -64, 384);
        let states = [BlockState::AIR, BlockState(1), BlockState(9), BlockState(BlockState::COUNT as u16 - 1)];
        for i in 0..p.blocks.len() {
            // mixed sections: uniform, few-valued and noisy ones
            let v = if i < 4096 {
                1
            } else if i < 3 * 4096 {
                (i % 3) as u16
            } else {
                ((i * 2_654_435_761usize) >> 7) as u16 % 4
            };
            p.blocks[i] = states[v as usize].0;
        }
        let before = p.blocks.clone();
        p.compact();
        assert!(p.is_compact() && p.blocks.is_empty());
        p.compact(); // idempotent
        p.expand();
        assert!(!p.is_compact());
        assert_eq!(p.blocks, before);
        p.expand(); // no-op
        assert_eq!(p.blocks, before);
    }
}
