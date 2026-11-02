//! Vanilla-exact world generation (Minecraft Java Edition 26.3).
//!
//! OWNER: worldgen agent. [`ChunkGenerator`] is the stable interface used by `mc-server`.
//! See `README.md` in this crate for the architecture and the differential tests.

pub mod aquifer;
pub mod bbox;
pub mod biome;
pub mod carver;
pub mod climate;
pub mod density;
pub mod feature;
pub mod flat;
pub mod generator;
pub mod hash;
pub mod holder;
pub mod hooks;
pub mod interval;
pub mod material;
pub mod mth;
pub mod noise;
pub mod proto;
pub mod random;
pub mod region;
pub mod settings;
pub mod spawn;
pub mod state;
pub mod structure;
pub mod tags;
pub mod terrain;
pub mod valueprov;
pub mod volume;

pub use generator::NoiseChunkGenerator;

use mc_world::{Chunk, ChunkPos, ChunkStatus};

/// A world generator for one dimension.
///
/// Biome values written into chunks are ids in the synchronized `minecraft:worldgen/biome`
/// registry as ordered by `mc-registry` (the server passes that mapping in at construction).
pub trait ChunkGenerator: Send + Sync {
    fn min_y(&self) -> i32;
    fn height(&self) -> u32;
    fn sea_level(&self) -> i32;
    /// Generate one chunk as far as this generator supports, ending at [`ChunkStatus::Full`]
    /// semantics for the stages it implements. Must be deterministic for a given seed and position
    /// and safe to call from many threads concurrently.
    fn generate(&self, pos: ChunkPos) -> Chunk;
    /// Generation stages actually implemented (used for honest status reporting).
    fn implemented_stages(&self) -> &'static [ChunkStatus];
    /// Stages implemented only partially, with a description of what is missing.
    fn partial_stages(&self) -> &'static [(ChunkStatus, &'static str)] {
        &[]
    }
}
