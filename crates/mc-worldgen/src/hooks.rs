//! Integration hooks implemented by the structure module (see README "Structures ⇄ features
//! seam"). The generator only talks to `crate::structure` through these traits, so carvers and
//! features build and verify without it (no hooks installed = vanilla `generate-structures=false`).

use mc_world::ChunkPos;

use crate::bbox::BoundingBox;
use crate::proto::ProtoChunk;
use crate::random::WorldgenRandom;
use crate::region::WorldGenRegion;
use crate::volume::DensityVolume;

/// A density sampler bound into the noise sampling context (vanilla `ContextKey<Beardifier>`):
/// point and volume paths must reproduce vanilla's `Beardifier.sampleValue` / `sampleVolume`.
pub trait ContextSampler: Send + Sync {
    fn sample_value(&self, x: i32, y: i32, z: i32) -> f32;
    fn sample_volume(&self, out: &mut [f32], volume: &DensityVolume);
}

/// Structure generation entry points, called by the generator at the vanilla points of the
/// chunk pyramid. Every method must be deterministic and thread-safe.
pub trait StructureHooks: Send + Sync {
    /// `structure_starts` status (vanilla `ChunkGenerator.createStructures`).
    fn create_starts(&self, chunk: &mut ProtoChunk);
    /// `structure_references` status (vanilla `ChunkGenerator.createReferences`).
    fn create_references(&self, chunk: &mut ProtoChunk);
    /// `terrain` status: the beardifier of the structure pieces around `pos`
    /// (vanilla `Beardifier.forStructuresInChunk`); `None` = `Beardifier.EMPTY`.
    fn beardifier(&self, pos: ChunkPos) -> Option<std::sync::Arc<dyn ContextSampler>>;
    /// `features` status: number of structures registered for decoration step `step`
    /// (vanilla `structuresByStep`, structure registry order).
    fn step_structure_count(&self, step: usize) -> usize;
    /// `features` status: place every start of structure `index` of `step` referenced by the
    /// region's centre chunk (vanilla `startsForStructure(...).forEach(start.placeInChunk(...))`).
    /// The generator seeds `random` with `set_feature_seed(decoration_seed, index, step)` first.
    fn place_structure(&self, step: usize, index: usize, region: &mut WorldGenRegion, random: &mut WorldgenRandom, writable: BoundingBox);
    /// The structure pieces decorating `chunk` places (and may mutate: some pieces keep state
    /// such as an adjusted height), as `(structure, start chunk x, start chunk z, piece index or
    /// -1 for the whole start)`. Two chunks sharing a key must be decorated in a fixed order
    /// (`decorate_area` schedules them so).
    fn referenced_starts(&self, _chunk: ChunkPos) -> Vec<(usize, i32, i32, i32)> {
        Vec::new()
    }
}
