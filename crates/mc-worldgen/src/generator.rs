//! vanilla: `NoiseBasedChunkGenerator` — the public generator for noise-based dimensions.

use std::sync::Arc;

use mc_registry::ResourceSource;
use mc_world::{Chunk, ChunkPos, ChunkStatus};

use crate::aquifer::{Blocks, FluidPicker};
use crate::biome::{BiomeRegistry, BiomeSource};
use crate::density::parse::Loader;
use crate::density::{DfError, NodeId, SamplerContext};
use crate::material::{MaterialRuleDef, MaterialSystem};
use crate::proto::ProtoChunk;
use crate::settings::{load_dimension, NoiseGeneratorSettings};
use crate::state::NoiseState;
use crate::tags::BlockSet;
use crate::terrain::{NoiseChunk, TerrainConfig};
use crate::ChunkGenerator;

/// Stages implemented completely. Vanilla 26.3's `terrain` step = noise + surface + carvers;
/// carvers are not implemented yet, so `terrain` is reported via `partial_stages`.
pub const IMPLEMENTED: &[ChunkStatus] = &[ChunkStatus::Empty, ChunkStatus::Biomes];
pub const PARTIAL: &[(ChunkStatus, &str)] =
    &[(ChunkStatus::Terrain, "noise + surface (material rules, ore veins) only; carvers and structures (beardifier) not implemented")];

/// Everything derived from data + seed; immutable and shareable across threads.
pub struct GeneratorCore {
    pub dimension: String,
    pub seed: i64,
    pub settings: NoiseGeneratorSettings,
    pub state: NoiseState,
    pub dim_min_y: i32,
    pub dim_height: i32,
    pub terrain: TerrainConfig,
    pub biomes: BiomeRegistry,
    pub biome_source: BiomeSource,
    pub material: MaterialSystem,
    /// Caller biome id for each internal biome index.
    pub biome_ids: Vec<u16>,
    /// Memoized chunk biomes (bounded FIFO).
    pub biome_cache: std::sync::Mutex<BiomeCache>,
}

/// Bounded FIFO cache of per-chunk biome arrays.
pub struct BiomeCache {
    map: std::collections::HashMap<(i32, i32), Arc<Vec<u16>>>,
    order: std::collections::VecDeque<(i32, i32)>,
    cap: usize,
}

impl BiomeCache {
    pub fn new(cap: usize) -> Self {
        BiomeCache { map: Default::default(), order: Default::default(), cap }
    }
    fn get(&self, k: (i32, i32)) -> Option<Arc<Vec<u16>>> {
        self.map.get(&k).cloned()
    }
    fn insert(&mut self, k: (i32, i32), v: Arc<Vec<u16>>) {
        if self.map.insert(k, v).is_none() {
            self.order.push_back(k);
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
}

/// Vanilla-exact noise generator (biomes, noise and surface stages).
#[derive(Clone)]
pub struct NoiseChunkGenerator {
    pub core: Arc<GeneratorCore>,
}

impl NoiseChunkGenerator {
    /// Build a generator for `dimension` (`minecraft:overworld`, `minecraft:the_nether`,
    /// `minecraft:the_end`) of the `minecraft:normal` world preset.
    pub fn new(
        source: &dyn ResourceSource,
        dimension: &str,
        seed: i64,
        biome_ids: impl Fn(&str) -> Option<u16>,
    ) -> Result<Self, DfError> {
        Self::with_preset(source, "minecraft:normal", dimension, seed, biome_ids)
    }

    pub fn with_preset(
        source: &dyn ResourceSource,
        preset: &str,
        dimension: &str,
        seed: i64,
        biome_ids: impl Fn(&str) -> Option<u16>,
    ) -> Result<Self, DfError> {
        let loader = Loader::new(source);
        let dim = load_dimension(&loader, preset, dimension)?;
        let settings = NoiseGeneratorSettings::load(&loader, &dim.settings_name)?;
        let mut biomes = BiomeRegistry::default();
        let biome_source = BiomeSource::parse(&loader, &dim.biome_source, &mut biomes)?;
        let rule = MaterialRuleDef::parse_root(&loader, &settings.material_rule, &mut biomes)?;
        let (state, material) = NoiseState::build(&settings, seed, |b| MaterialSystem::new(b, &loader, &settings, rule))?;
        biomes.load_climate(&loader)?;
        let mut ids = Vec::with_capacity(biomes.len());
        for name in biomes.names() {
            ids.push(biome_ids(name).ok_or_else(|| DfError(format!("no biome id for {name}")))?);
        }
        let blocks = Blocks::get();
        let terrain = TerrainConfig {
            noise: settings.noise.clamp_to(dim.min_y, dim.height),
            default_block: settings.default_block,
            picker: FluidPicker::new(settings.sea_level, settings.default_fluid, &blocks),
            blocks,
            motion: BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap")?,
            aquifer_random: state.random.from_hash_of("minecraft:aquifer").fork_positional(),
        };
        let core = GeneratorCore {
            dimension: dimension.to_string(),
            seed,
            settings,
            state,
            dim_min_y: dim.min_y,
            dim_height: dim.height,
            terrain,
            biomes,
            biome_source,
            material,
            biome_ids: ids,
            biome_cache: std::sync::Mutex::new(BiomeCache::new(2048)),
        };
        Ok(NoiseChunkGenerator { core: Arc::new(core) })
    }

    pub fn new_proto(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::new(pos, self.core.dim_min_y, self.core.dim_height)
    }

    /// vanilla: `ChunkGenerator.doCreateBiomes` (stored per quart from the biome source).
    pub fn fill_biomes(&self, chunk: &mut ProtoChunk) {
        let c = &*self.core;
        c.biome_source.fill_chunk(&c.state, chunk);
    }

    /// The noise half of vanilla `buildTerrain` (`doFill`). Returns the `NoiseChunk`, which the
    /// surface stage must reuse (vanilla shares one sampling context between them).
    pub fn fill_noise(&self, chunk: &mut ProtoChunk) -> Option<NoiseChunk> {
        let c = &*self.core;
        if c.terrain.noise.height <= 0 {
            return None;
        }
        let mut nc = NoiseChunk::new(&c.state, &c.terrain, chunk.pos);
        nc.fill(&c.state, &c.terrain, chunk);
        Some(nc)
    }

    /// vanilla: `MaterialSystem.buildSurface`. `region` must provide the biomes of the 3x3
    /// neighbourhood (vanilla reads neighbour chunks at status `biomes`).
    pub fn build_surface<'r>(&self, chunk: &mut ProtoChunk, nc: &mut NoiseChunk, region: &crate::proto::Region<'r>) {
        let c = &*self.core;
        c.material.build_surface(c, chunk, nc, region);
    }

    /// Biomes of a chunk (vanilla `biomes` status), memoized in a bounded cache: like vanilla,
    /// each chunk's biomes are computed once and reused when neighbours build their surface.
    pub fn chunk_biomes(&self, pos: ChunkPos) -> Arc<Vec<u16>> {
        let key = (pos.x, pos.z);
        if let Some(b) = self.core.biome_cache.lock().unwrap_or_else(|e| e.into_inner()).get(key) {
            return b;
        }
        let mut p = ProtoChunk::biome_only(pos, self.core.dim_min_y, self.core.dim_height, Vec::new());
        p.biomes = vec![0; (self.core.dim_height as usize / 4) * 16];
        self.fill_biomes(&mut p);
        let b = Arc::new(p.biomes);
        self.core.biome_cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, b.clone());
        b
    }

    /// Biomes for the 3x3 neighbourhood, then noise + surface for `pos`.
    pub fn generate_proto(&self, pos: ChunkPos) -> ProtoChunk {
        let mut views: Vec<ProtoChunk> = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let p = ChunkPos::new(pos.x + dx, pos.z + dz);
                let b = self.chunk_biomes(p);
                views.push(ProtoChunk::biome_only(p, self.core.dim_min_y, self.core.dim_height, (*b).clone()));
            }
        }
        let mut center = self.new_proto(pos);
        center.biomes = views[4].biomes.clone();
        if let Some(mut nc) = self.fill_noise(&mut center) {
            let region = |x: i32, z: i32| -> Option<&ProtoChunk> {
                let dx = x - pos.x;
                let dz = z - pos.z;
                if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
                    return None;
                }
                Some(&views[((dz + 1) * 3 + (dx + 1)) as usize])
            };
            self.build_surface(&mut center, &mut nc, &region);
        }
        center
    }

    /// Sample a named density function (registry id) at a block position, uncached.
    pub fn sample_density(&self, source: &dyn ResourceSource, name: &str, x: i32, y: i32, z: i32) -> Result<f32, DfError> {
        let loader = Loader::new(source);
        let df = loader.density_function(name)?;
        let mut b = crate::state::StateBuilder::new(self.core.seed, self.core.settings.legacy_random_source);
        let n = b.sampler(&df)?;
        let mut ctx = SamplerContext::new_uncached();
        Ok(b.compiler.program.sample_value(&mut ctx, n, x, y, z))
    }

    /// vanilla: `NoiseBasedChunkGenerator.getBaseHeight` for `WORLD_SURFACE_WG` / `OCEAN_FLOOR_WG`
    /// (first free y above the highest matching block of the noise column, or the minimum y).
    pub fn base_height(&self, x: i32, z: i32, heightmap: crate::proto::Hm) -> i32 {
        let c = &*self.core;
        let motion = &c.terrain.motion;
        let r = match heightmap {
            crate::proto::Hm::WorldSurfaceWg => crate::terrain::base_height(&c.state, &c.terrain, x, z, |s| !s.is_air()),
            crate::proto::Hm::OceanFloorWg => crate::terrain::base_height(&c.state, &c.terrain, x, z, |s| motion.contains(s.block())),
        };
        r.unwrap_or(c.dim_min_y)
    }

    /// Uncached router field value (`temperature`, `final_density`, ...).
    pub fn sample_router(&self, field: &str, x: i32, y: i32, z: i32) -> Option<f32> {
        let r = &self.core.state.router;
        let n: NodeId = match field {
            "temperature" => r.temperature,
            "vegetation" => r.vegetation,
            "continents" => r.continents,
            "erosion" => r.erosion,
            "depth" => r.depth,
            "ridges" => r.ridges,
            "chunk_surface_level" => r.chunk_surface_level,
            "final_density" => r.final_density,
            _ => return None,
        };
        Some(self.core.state.sample_uncached(n, x, y, z))
    }

    /// Biome name at quart coordinates via the uncached biome resolver.
    pub fn biome_at_quart(&self, qx: i32, qy: i32, qz: i32) -> &str {
        let i = self.core.biome_source.biome_at(&self.core.state, qx, qy, qz);
        self.core.biomes.name(i)
    }
}

impl ChunkGenerator for NoiseChunkGenerator {
    fn min_y(&self) -> i32 {
        self.core.dim_min_y
    }
    fn height(&self) -> u32 {
        self.core.dim_height as u32
    }
    fn sea_level(&self) -> i32 {
        self.core.settings.sea_level
    }
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let p = self.generate_proto(pos);
        p.to_chunk(&self.core.biome_ids, ChunkStatus::Terrain)
    }
    fn implemented_stages(&self) -> &'static [ChunkStatus] {
        IMPLEMENTED
    }
    fn partial_stages(&self) -> &'static [(ChunkStatus, &'static str)] {
        PARTIAL
    }
}
