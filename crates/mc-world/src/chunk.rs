use mc_data::BlockState;

use crate::heightmap::{Heightmap, HeightmapType};
use crate::light::LightNibbles;
use crate::palette::{BiomeContainer, BlockContainer};
use crate::pos::ChunkPos;

/// Vanilla chunk generation statuses, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChunkStatus {
    Empty,
    StructureStarts,
    StructureReferences,
    Biomes,
    Noise,
    Surface,
    Carvers,
    Features,
    InitializeLight,
    Light,
    Spawn,
    Full,
}

impl ChunkStatus {
    pub const ALL: [ChunkStatus; 12] = [
        ChunkStatus::Empty,
        ChunkStatus::StructureStarts,
        ChunkStatus::StructureReferences,
        ChunkStatus::Biomes,
        ChunkStatus::Noise,
        ChunkStatus::Surface,
        ChunkStatus::Carvers,
        ChunkStatus::Features,
        ChunkStatus::InitializeLight,
        ChunkStatus::Light,
        ChunkStatus::Spawn,
        ChunkStatus::Full,
    ];
    pub fn name(self) -> &'static str {
        match self {
            ChunkStatus::Empty => "minecraft:empty",
            ChunkStatus::StructureStarts => "minecraft:structure_starts",
            ChunkStatus::StructureReferences => "minecraft:structure_references",
            ChunkStatus::Biomes => "minecraft:biomes",
            ChunkStatus::Noise => "minecraft:noise",
            ChunkStatus::Surface => "minecraft:surface",
            ChunkStatus::Carvers => "minecraft:carvers",
            ChunkStatus::Features => "minecraft:features",
            ChunkStatus::InitializeLight => "minecraft:initialize_light",
            ChunkStatus::Light => "minecraft:light",
            ChunkStatus::Spawn => "minecraft:spawn",
            ChunkStatus::Full => "minecraft:full",
        }
    }
    pub fn from_name(n: &str) -> Option<Self> {
        let n = if n.contains(':') {
            n.to_owned()
        } else {
            format!("minecraft:{n}")
        };
        Self::ALL.into_iter().find(|s| s.name() == n)
    }
}

#[derive(Clone, Debug)]
pub struct ChunkSection {
    pub blocks: BlockContainer,
    pub biomes: BiomeContainer,
    pub non_empty_count: u16,
    pub fluid_count: u16,
    pub sky_light: Option<LightNibbles>,
    pub block_light: Option<LightNibbles>,
}

impl ChunkSection {
    pub fn empty(default_biome: u16) -> Self {
        ChunkSection {
            blocks: BlockContainer::new(BlockState::AIR.0),
            biomes: BiomeContainer::new(default_biome),
            non_empty_count: 0,
            fluid_count: 0,
            sky_light: None,
            block_light: None,
        }
    }
    #[inline]
    pub fn get_block(&self, x: u32, y: u32, z: u32) -> BlockState {
        BlockState(self.blocks.get(x, y, z))
    }
    /// Set a block (local coords 0..16). Keeps counters in sync. Returns the previous state.
    pub fn set_block(&mut self, x: u32, y: u32, z: u32, s: BlockState) -> BlockState {
        let old = BlockState(self.blocks.set(x, y, z, s.0, BlockState::COUNT));
        if old != s {
            if !old.is_air() {
                self.non_empty_count -= 1;
            }
            if !s.is_air() {
                self.non_empty_count += 1;
            }
            if old.has_fluid() {
                self.fluid_count -= 1;
            }
            if s.has_fluid() {
                self.fluid_count += 1;
            }
        }
        old
    }
    pub fn recount(&mut self) {
        self.non_empty_count = self.blocks.count(|v| !BlockState(v).is_air()) as u16;
        self.fluid_count = self.blocks.count(|v| BlockState(v).has_fluid()) as u16;
    }
    pub fn has_only_air(&self) -> bool {
        self.non_empty_count == 0
    }
    /// Vanilla `LevelChunkSection.write` network encoding.
    pub fn write_network(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.non_empty_count as i16).to_be_bytes());
        out.extend_from_slice(&(self.fluid_count as i16).to_be_bytes());
        self.blocks.write_network(out);
        self.biomes.write_network(out);
    }
}

/// A chunk column at any generation status. Generic enough for worldgen proto-chunks and
/// live level chunks; block entities and entities are owned by higher layers.
#[derive(Clone, Debug)]
pub struct Chunk {
    pub pos: ChunkPos,
    pub min_y: i32,
    pub status: ChunkStatus,
    pub sections: Vec<ChunkSection>,
    pub heightmaps: Vec<Heightmap>,
    /// Cumulative inhabited time (ticks).
    pub inhabited_time: i64,
    pub last_update: i64,
    pub is_light_on: bool,
}

impl Chunk {
    pub fn new(pos: ChunkPos, min_y: i32, height: u32, default_biome: u16) -> Self {
        let n = (height / 16) as usize;
        Chunk {
            pos,
            min_y,
            status: ChunkStatus::Empty,
            sections: (0..n).map(|_| ChunkSection::empty(default_biome)).collect(),
            heightmaps: Vec::new(),
            inhabited_time: 0,
            last_update: 0,
            is_light_on: false,
        }
    }
    #[inline]
    pub fn height(&self) -> u32 {
        self.sections.len() as u32 * 16
    }
    #[inline]
    pub fn max_y(&self) -> i32 {
        self.min_y + self.height() as i32 - 1
    }
    #[inline]
    pub fn min_section_y(&self) -> i32 {
        self.min_y >> 4
    }
    #[inline]
    fn section_index(&self, y: i32) -> Option<usize> {
        let i = (y - self.min_y) >> 4;
        (i >= 0 && (i as usize) < self.sections.len()).then_some(i as usize)
    }
    /// Block at local x/z (0..16) and absolute y. Out-of-range y returns air.
    #[inline]
    pub fn get_block(&self, x: u32, y: i32, z: u32) -> BlockState {
        match self.section_index(y) {
            Some(i) => self.sections[i].get_block(x & 15, (y & 15) as u32, z & 15),
            None => BlockState::AIR,
        }
    }
    pub fn set_block(&mut self, x: u32, y: i32, z: u32, s: BlockState) -> BlockState {
        match self.section_index(y) {
            Some(i) => self.sections[i].set_block(x & 15, (y & 15) as u32, z & 15, s),
            None => BlockState::AIR,
        }
    }
    /// Biome id at quart coords (x/z 0..4 within chunk, absolute quart y).
    pub fn get_biome(&self, qx: u32, qy: i32, qz: u32) -> u16 {
        let min_q = self.min_y >> 2;
        let max_q = min_q + (self.height() as i32 >> 2) - 1;
        let qy = qy.clamp(min_q, max_q);
        let i = ((qy - min_q) >> 2) as usize;
        self.sections[i].biomes.get(qx & 3, (qy & 3) as u32, qz & 3)
    }
    pub fn heightmap(&self, t: HeightmapType) -> Option<&Heightmap> {
        self.heightmaps.iter().find(|h| h.kind == t)
    }
    pub fn heightmap_mut(&mut self, t: HeightmapType) -> &mut Heightmap {
        if let Some(i) = self.heightmaps.iter().position(|h| h.kind == t) {
            &mut self.heightmaps[i]
        } else {
            self.heightmaps.push(Heightmap::new(t));
            self.heightmaps.last_mut().unwrap()
        }
    }
    /// Recompute a heightmap from blocks with `opaque(state)` deciding whether a block counts.
    pub fn recompute_heightmap(&mut self, t: HeightmapType, opaque: impl Fn(BlockState) -> bool) {
        let mut hm = Heightmap::new(t);
        for z in 0..16u32 {
            for x in 0..16u32 {
                let mut h = 0u16;
                for y in (self.min_y..=self.max_y()).rev() {
                    if opaque(self.get_block(x, y, z)) {
                        h = (y - self.min_y + 1) as u16;
                        break;
                    }
                }
                hm.set_relative(x as usize, z as usize, h);
            }
        }
        if let Some(i) = self.heightmaps.iter().position(|h| h.kind == t) {
            self.heightmaps[i] = hm;
        } else {
            self.heightmaps.push(hm);
        }
    }
}
