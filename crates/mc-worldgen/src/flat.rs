use mc_data::BlockState;
use mc_world::{Chunk, ChunkPos, ChunkStatus, HeightmapType};

use crate::ChunkGenerator;

/// Superflat generator: a list of (block, thickness) layers from the bottom up.
pub struct FlatGenerator {
    pub min_y: i32,
    pub height: u32,
    pub layers: Vec<(BlockState, u32)>,
    pub biome: u16,
}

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
        let mut c = Chunk::new(pos, self.min_y, self.height, self.biome);
        let mut y = self.min_y;
        for &(state, n) in &self.layers {
            for _ in 0..n {
                for z in 0..16 {
                    for x in 0..16 {
                        c.set_block(x, y, z, state);
                    }
                }
                y += 1;
            }
        }
        // A FULL chunk keeps only the four final heightmaps (vanilla drops the *_WG ones after
        // FEATURES). Known approximation: every type uses "not air", exact for solid layers but
        // not for water/leaves layers (OCEAN_FLOOR / *_NO_LEAVES need the heightmap block tags).
        for t in [HeightmapType::WorldSurface, HeightmapType::OceanFloor, HeightmapType::MotionBlocking, HeightmapType::MotionBlockingNoLeaves] {
            c.recompute_heightmap(t, |s| !s.is_air());
        }
        c.status = ChunkStatus::Full;
        c
    }
    fn implemented_stages(&self) -> &'static [ChunkStatus] {
        &ChunkStatus::ALL
    }
}
