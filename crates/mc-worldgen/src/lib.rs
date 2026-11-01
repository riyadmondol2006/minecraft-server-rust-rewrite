//! Vanilla-exact world generation.
//!
//! OWNER: worldgen agent. [`ChunkGenerator`] is the stable interface used by `mc-server`.

pub mod flat;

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
}
