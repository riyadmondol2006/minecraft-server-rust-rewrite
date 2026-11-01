//! A minimal vanilla `ProtoChunk` for the generation stages: flat block storage, per-section
//! non-air counts, quart biomes and the worldgen heightmaps (`WORLD_SURFACE_WG`, `OCEAN_FLOOR_WG`).

use mc_data::{Block, BlockState};
use mc_world::{BiomeContainer, BlockContainer, Chunk, ChunkPos, ChunkSection, ChunkStatus, Heightmap, HeightmapType};

use crate::tags::BlockSet;

/// Which heightmap (vanilla `Heightmap.Types`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hm {
    WorldSurfaceWg,
    OceanFloorWg,
}

/// Read-only access to the biome-stage chunks around a chunk being generated (vanilla `WorldGenRegion`).
pub type Region<'r> = dyn Fn(i32, i32) -> Option<&'r ProtoChunk> + 'r;

pub struct ProtoChunk {
    pub pos: ChunkPos,
    pub min_y: i32,
    pub height: i32,
    /// Index: `(y - min_y) * 256 + z * 16 + x`.
    pub blocks: Vec<u16>,
    section_non_air: Vec<u16>,
    /// Internal biome indices, index `((qy - min_qy) * 4 + qz) * 4 + qx`.
    pub biomes: Vec<u16>,
    /// Heightmaps as absolute "first available" y (vanilla `getFirstAvailable`), `None` = unprimed.
    world_surface: Option<[i32; 256]>,
    ocean_floor: Option<[i32; 256]>,
    void_air: BlockState,
}

#[inline(always)]
fn is_air(s: BlockState) -> bool {
    s.is_air()
}

impl ProtoChunk {
    pub fn new(pos: ChunkPos, min_y: i32, height: i32) -> Self {
        let n = (height as usize) * 256;
        ProtoChunk {
            pos,
            min_y,
            height,
            blocks: vec![0; n],
            section_non_air: vec![0; (height / 16) as usize],
            biomes: vec![0; (height as usize / 4) * 16],
            world_surface: None,
            ocean_floor: None,
            void_air: Block::from_name("minecraft:void_air").map(|b| b.default_state()).unwrap_or(BlockState::AIR),
        }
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
            world_surface: None,
            ocean_floor: None,
            void_air: BlockState::AIR,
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
        BlockState(self.blocks[((y - self.min_y) as usize) * 256 + (z as usize) * 16 + x as usize])
    }

    /// vanilla: `LevelChunkSection.setBlockState` (no heightmap update).
    #[inline(always)]
    pub fn set_raw(&mut self, x: i32, y: i32, z: i32, s: BlockState) -> BlockState {
        let i = ((y - self.min_y) as usize) * 256 + (z as usize) * 16 + x as usize;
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

    fn hm(&self, t: Hm) -> &Option<[i32; 256]> {
        match t {
            Hm::WorldSurfaceWg => &self.world_surface,
            Hm::OceanFloorWg => &self.ocean_floor,
        }
    }

    fn hm_mut(&mut self, t: Hm) -> &mut Option<[i32; 256]> {
        match t {
            Hm::WorldSurfaceWg => &mut self.world_surface,
            Hm::OceanFloorWg => &mut self.ocean_floor,
        }
    }

    /// vanilla: `getOrCreateHeightmapUnprimed`.
    pub fn create_heightmap_unprimed(&mut self, t: Hm) {
        let min = self.min_y;
        let h = self.hm_mut(t);
        if h.is_none() {
            *h = Some([min; 256]);
        }
    }

    fn opaque(t: Hm, s: BlockState, motion: &BlockSet) -> bool {
        match t {
            Hm::WorldSurfaceWg => !s.is_air(),
            Hm::OceanFloorWg => motion.contains(s.block()),
        }
    }

    /// vanilla: `Heightmap.update`.
    pub fn heightmap_update(&mut self, t: Hm, x: i32, y: i32, z: i32, s: BlockState, motion: &BlockSet) -> bool {
        let idx = (x + z * 16) as usize;
        let first = match self.hm(t) {
            Some(h) => h[idx],
            None => return false,
        };
        if y <= first - 2 {
            return false;
        }
        if Self::opaque(t, s, motion) {
            if y >= first {
                self.hm_mut(t).as_mut().unwrap()[idx] = y + 1;
                return true;
            }
        } else if first - 1 == y {
            let mut yy = y - 1;
            while yy >= self.min_y {
                if Self::opaque(t, self.get(x, yy, z), motion) {
                    self.hm_mut(t).as_mut().unwrap()[idx] = yy + 1;
                    return true;
                }
                yy -= 1;
            }
            let min = self.min_y;
            self.hm_mut(t).as_mut().unwrap()[idx] = min;
            return true;
        }
        false
    }

    /// vanilla: `Heightmap.primeHeightmaps` for one type.
    pub fn prime_heightmap(&mut self, t: Hm, motion: &BlockSet) {
        let mut h = [self.min_y; 256];
        let top = match self.highest_filled_section_index() {
            -1 => self.min_y,
            i => self.min_y + i * 16,
        } + 16;
        for x in 0..16 {
            for z in 0..16 {
                let mut y = top - 1;
                while y >= self.min_y {
                    let s = self.get(x, y, z);
                    if s.block() != Block(0) && Self::opaque(t, s, motion) {
                        h[(x + z * 16) as usize] = y + 1;
                        break;
                    }
                    y -= 1;
                }
            }
        }
        *self.hm_mut(t) = Some(h);
    }

    /// vanilla: `ChunkAccess.getHeight(type, x, z)` (= first available - 1), priming if needed.
    pub fn get_height(&mut self, t: Hm, x: i32, z: i32, motion: &BlockSet) -> i32 {
        if self.hm(t).is_none() {
            self.prime_heightmap(t, motion);
        }
        self.hm(t).as_ref().unwrap()[((x & 15) + (z & 15) * 16) as usize] - 1
    }

    /// vanilla: `ProtoChunk.setBlockState` during generation (status before `terrain` completes:
    /// worldgen heightmaps are updated).
    pub fn set_block_state(&mut self, x: i32, y: i32, z: i32, s: BlockState, motion: &BlockSet) -> BlockState {
        if self.is_outside(y) {
            return self.void_air;
        }
        let sec = ((y - self.min_y) >> 4) as usize;
        if self.section_non_air[sec] == 0 && s.block() == Block(0) {
            return s;
        }
        let old = self.set_raw(x & 15, y, z & 15, s);
        for t in [Hm::OceanFloorWg, Hm::WorldSurfaceWg] {
            if self.hm(t).is_some() {
                self.heightmap_update(t, x & 15, y, z & 15, s, motion);
            } else {
                self.prime_heightmap(t, motion);
            }
        }
        old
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
        for (t, h) in [(HeightmapType::WorldSurfaceWg, &self.world_surface), (HeightmapType::OceanFloorWg, &self.ocean_floor)] {
            if let Some(h) = h {
                let mut hm = Heightmap::new(t);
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
        *self.hm(t)
    }
}
