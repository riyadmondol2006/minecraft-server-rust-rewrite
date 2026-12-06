//! vanilla: `NoiseBasedChunkGenerator` — the public generator for noise-based dimensions.

use std::sync::Arc;

use mc_registry::ResourceSource;
use mc_world::{Chunk, ChunkPos, ChunkStatus};

use crate::ChunkGenerator;
use crate::aquifer::{Blocks, FluidPicker};
use crate::biome::{BiomeRegistry, BiomeSource};
use crate::density::parse::Loader;
use crate::density::{DfError, NodeId, SamplerContext};
use crate::material::{MaterialRuleDef, MaterialSystem};
use crate::proto::ProtoChunk;
use crate::settings::{NoiseGeneratorSettings, load_dimension};
use crate::state::NoiseState;
use crate::tags::BlockSet;
use crate::terrain::{NoiseChunk, TerrainConfig};

/// Stages implemented completely by `generate` (vanilla 26.3 `terrain` = noise + surface + carvers,
/// incl. the Beardifier when structure hooks are installed).
pub const IMPLEMENTED: &[ChunkStatus] = &[ChunkStatus::Empty, ChunkStatus::Biomes, ChunkStatus::Terrain];
pub const PARTIAL: &[(ChunkStatus, &str)] = &[
    (
        ChunkStatus::StructureStarts,
        "structure starts/references come from StructureHooks (install structure::integration::StructureManager)",
    ),
    (ChunkStatus::Features, "vanilla-exact through decorate/decorate_area (needs the 3x3 neighbourhood); generate() stops at terrain"),
];

/// Everything derived from data + seed; immutable and shareable across threads.
/// A decoration centre and its 3x3 neighbourhood (z-major), taken out of the chunk map.
type DecorationTask = ((i32, i32), Vec<ProtoChunk>);
/// Generated chunks by chunk coordinates.
pub type ChunkMap = std::collections::HashMap<(i32, i32), ProtoChunk>;

pub struct GeneratorCore {
    pub dimension: String,
    pub seed: i64,
    pub settings: NoiseGeneratorSettings,
    pub state: NoiseState,
    pub dim_min_y: i32,
    pub dim_height: i32,
    /// `dimension_type.has_skylight` (decoration-time brightness, see `WorldGenRegion::raw_brightness`).
    pub has_skylight: bool,
    /// `dimension_type.has_ceiling` (spawn search).
    pub has_ceiling: bool,
    pub terrain: TerrainConfig,
    pub biomes: BiomeRegistry,
    pub biome_source: BiomeSource,
    pub material: MaterialSystem,
    /// Caller biome id for each internal biome index.
    pub biome_ids: Vec<u16>,
    /// Memoized chunk biomes (bounded FIFO).
    pub biome_cache: std::sync::Mutex<BiomeCache>,
    /// Carvers per biome + carving blocks.
    pub carvers: crate::carver::CarverData,
    /// Memoized carver source-chunk biomes (vanilla `ChunkAccess.carverBiome`), bounded FIFO.
    pub carver_biome_cache: std::sync::Mutex<FifoCache<(i32, i32), u16>>,
    /// Placed features per biome, the global step order and block tags (features step).
    pub features: crate::feature::FeatureData,
    /// Structure module hooks (`None` = vanilla `generate-structures=false`).
    pub structure_hooks: Option<Arc<dyn crate::hooks::StructureHooks>>,
    /// Compiled `spawn_target` of the noise settings and the memoized `getOrigin`.
    pub spawn_target: crate::spawn::SpawnTarget,
    pub spawn_origin: std::sync::OnceLock<ChunkPos>,
}

impl GeneratorCore {
    /// vanilla: `new WorldGenerationContext(generator, chunk.getHeightAccessorForGeneration())`.
    /// vanilla `ChunkGenerator.getGenDepth()` (noise settings height).
    pub fn gen_depth(&self) -> i32 {
        self.settings.noise.height
    }

    pub fn gen_context(&self) -> crate::valueprov::GenContext {
        crate::valueprov::GenContext {
            min_y: self.dim_min_y.max(self.settings.noise.min_y),
            height: self.dim_height.min(self.settings.noise.height),
            sea_level: self.settings.sea_level,
        }
    }

    /// Biome used to pick the carvers of a source chunk: uncached resolver at quart
    /// `(minBlockX >> 2, 0, minBlockZ >> 2)` (vanilla `getBiomeGenerationSettingsForCarver`).
    pub fn carver_biome(&self, pos: ChunkPos) -> u16 {
        let key = (pos.x, pos.z);
        if let Some(b) = self.carver_biome_cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return b;
        }
        let b = self.biome_source.biome_at(&self.state, (pos.x * 16) >> 2, 0, (pos.z * 16) >> 2);
        self.carver_biome_cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, b);
        b
    }
}

/// Bounded FIFO cache.
pub struct FifoCache<K, V> {
    map: std::collections::HashMap<K, V>,
    order: std::collections::VecDeque<K>,
    cap: usize,
}

impl<K: std::hash::Hash + Eq + Copy, V: Clone> FifoCache<K, V> {
    pub fn new(cap: usize) -> Self {
        FifoCache { map: Default::default(), order: Default::default(), cap }
    }
    pub fn get(&self, k: &K) -> Option<V> {
        self.map.get(k).cloned()
    }
    pub fn insert(&mut self, k: K, v: V) {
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
    pub fn new(source: &dyn ResourceSource, dimension: &str, seed: i64, biome_ids: impl Fn(&str) -> Option<u16>) -> Result<Self, DfError> {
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
        Self::build(&loader, dimension, &dim, seed, &biome_ids, true)
    }

    /// Build a generator for an already resolved level stem (`dim`: dimension type heights +
    /// noise settings id + biome source JSON) instead of a world preset entry. With
    /// `load_features = false` the placed features are not parsed (the generator then supports
    /// the `biomes` and `terrain` stages only; `decorate` places nothing).
    pub fn from_dimension(
        source: &dyn ResourceSource,
        dimension: &str,
        dim: &crate::settings::DimensionDef,
        seed: i64,
        biome_ids: impl Fn(&str) -> Option<u16>,
        load_features: bool,
    ) -> Result<Self, DfError> {
        let loader = Loader::new(source);
        Self::build(&loader, dimension, dim, seed, &biome_ids, load_features)
    }

    fn build(
        loader: &Loader,
        dimension: &str,
        dim: &crate::settings::DimensionDef,
        seed: i64,
        biome_ids: &dyn Fn(&str) -> Option<u16>,
        load_features: bool,
    ) -> Result<Self, DfError> {
        let settings = NoiseGeneratorSettings::load(loader, &dim.settings_name)?;
        let mut biomes = BiomeRegistry::default();
        let biome_source = BiomeSource::parse(loader, &dim.biome_source, &mut biomes)?;
        let rule = MaterialRuleDef::parse_root(loader, &settings.material_rule, &mut biomes)?;
        let (state, (material, spawn_target)) = NoiseState::build(&settings, seed, |b| {
            let m = MaterialSystem::new(b, loader, &settings, rule)?;
            let mut points = Vec::with_capacity(settings.spawn_target.len());
            for p in &settings.spawn_target {
                let mut v = Vec::with_capacity(p.len());
                for (df, param) in p {
                    v.push((b.sampler(df)?, *param));
                }
                points.push(v);
            }
            Ok((m, crate::spawn::SpawnTarget { points }))
        })?;
        biomes.load_climate(loader)?;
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
            motion: crate::proto::HmPreds {
                motion: BlockSet::load(loader, "minecraft:blocks_motion_in_heightmap")?,
                motion_no_leaves: BlockSet::load(loader, "minecraft:blocks_motion_in_heightmap_no_leaves")?,
            },
            aquifer_random: state.random.from_hash_of("minecraft:aquifer").fork_positional(),
        };
        let carvers = crate::carver::CarverData::load(loader, &biomes)?;
        let features = if load_features {
            crate::feature::FeatureData::load(loader, &biomes, &biome_source.possible_biomes())?
        } else {
            crate::feature::FeatureData::empty(&biomes)
        };
        let core = GeneratorCore {
            dimension: dimension.to_string(),
            seed,
            settings,
            state,
            dim_min_y: dim.min_y,
            dim_height: dim.height,
            has_skylight: dim.has_skylight,
            has_ceiling: dim.has_ceiling,
            terrain,
            biomes,
            biome_source,
            material,
            biome_ids: ids,
            biome_cache: std::sync::Mutex::new(BiomeCache::new(2048)),
            carvers,
            carver_biome_cache: std::sync::Mutex::new(FifoCache::new(1 << 16)),
            features,
            structure_hooks: None,
            spawn_origin: std::sync::OnceLock::new(),
            spawn_target,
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
        // vanilla createNoiseChunk: Beardifier.forStructuresInChunk (EMPTY without structures).
        nc.ctx.beardifier = c.structure_hooks.as_ref().and_then(|h| h.beardifier(chunk.pos));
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
        if let Some(h) = &self.core.structure_hooks {
            // structure_starts / structure_references statuses (memoized by the structure module)
            h.create_starts(&mut center);
            h.create_references(&mut center);
        }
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
            self.generate_carvers(&mut center, &mut nc);
        }
        center.finish_terrain(&self.core.terrain.motion);
        center
    }

    /// vanilla: `NoiseBasedChunkGenerator.generateCarvers` (last part of the `terrain` step; must
    /// reuse the noise chunk of `fill_noise`/`build_surface`).
    pub fn generate_carvers(&self, chunk: &mut ProtoChunk, nc: &mut NoiseChunk) {
        let core = &*self.core;
        crate::carver::generate_carvers(core, chunk, nc, &|p| core.carver_biome(p));
    }

    /// Install the structure module (see README "Structures ⇄ features seam"). Must be called
    /// before generation starts; returns a generator sharing nothing mutable with `self`.
    pub fn with_structure_hooks(self, hooks: Arc<dyn crate::hooks::StructureHooks>) -> Result<Self, Self> {
        match Arc::try_unwrap(self.core) {
            Ok(mut core) => {
                core.structure_hooks = Some(hooks);
                Ok(NoiseChunkGenerator { core: Arc::new(core) })
            }
            Err(core) => Err(NoiseChunkGenerator { core }),
        }
    }

    /// vanilla `features` status for `chunks[4]`: `applyBiomeDecoration` over the 3x3
    /// neighbourhood `chunks` (z-major: index `(dz + 1) * 3 + (dx + 1)`), all at `terrain` or
    /// later. Writes land in all nine chunks; see README "Scheduling" for the ordering rule.
    pub fn decorate(&self, chunks: [&mut ProtoChunk; 9]) -> crate::region::RegionStats {
        let core = &*self.core;
        let mut region = crate::region::WorldGenRegion::new(core, chunks);
        crate::feature::apply_biome_decoration(&mut region, core.structure_hooks.as_deref());
        region.stats()
    }

    /// Decorate (vanilla `features` status) every chunk of the box `[x0, x1] x [z0, z1]` in mcrs's
    /// deterministic order, using up to `threads` worker threads. `chunks` must contain the box
    /// grown by one chunk at `terrain` status or later.
    ///
    /// The result equals decorating one chunk at a time in z-then-x order (the order the
    /// differential oracle uses). Parallel waves: a chunk's wave is one more than the largest wave
    /// of the chunks before it in z-then-x order that it depends on — those sharing a
    /// neighbourhood chunk (Chebyshev distance <= 2) and, with structures, those placing a common
    /// structure piece (pieces keep state across chunks, e.g. an adjusted height; see
    /// `StructureHooks::referenced_starts`). Chunks
    /// of one wave are independent, and every dependent predecessor ran in an earlier wave.
    /// Without structures the waves are `3z + x`.
    pub fn decorate_area(
        &self,
        chunks: &mut std::collections::HashMap<(i32, i32), ProtoChunk>,
        (x0, z0, x1, z1): (i32, i32, i32, i32),
        threads: usize,
    ) -> Result<crate::region::RegionStats, String> {
        let mut total = crate::region::RegionStats::default();
        if x1 < x0 || z1 < z0 {
            return Ok(total);
        }
        let waves = self.decoration_waves((x0, z0, x1, z1));
        let threads = threads.max(1);
        for centers in waves {
            let mut tasks: Vec<DecorationTask> = Vec::with_capacity(centers.len());
            for &(cx, cz) in &centers {
                let mut nine = Vec::with_capacity(9);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        match chunks.remove(&(cx + dx, cz + dz)) {
                            Some(c) => nine.push(c),
                            None => {
                                // put back what was taken before failing
                                for (i, c) in nine.into_iter().enumerate() {
                                    chunks.insert((cx + i as i32 % 3 - 1, cz + i as i32 / 3 - 1), c);
                                }
                                for ((tx, tz), t) in tasks {
                                    for (i, c) in t.into_iter().enumerate() {
                                        chunks.insert((tx + i as i32 % 3 - 1, tz + i as i32 / 3 - 1), c);
                                    }
                                }
                                return Err(format!("chunk {},{} missing for decoration of {cx},{cz}", cx + dx, cz + dz));
                            }
                        }
                    }
                }
                tasks.push(((cx, cz), nine));
            }
            let next = std::sync::atomic::AtomicUsize::new(0);
            let work: Vec<std::sync::Mutex<&mut DecorationTask>> = tasks.iter_mut().map(std::sync::Mutex::new).collect();
            let stats: Vec<crate::region::RegionStats> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..threads.min(work.len()).max(1))
                    .map(|_| {
                        let (work, next) = (&work, &next);
                        s.spawn(move || {
                            let mut out = Vec::new();
                            loop {
                                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                let Some(slot) = work.get(i) else { break };
                                let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                                let mut it = guard.1.iter_mut();
                                let refs: [&mut ProtoChunk; 9] = std::array::from_fn(|_| it.next().expect("nine chunks"));
                                out.push(self.decorate(refs));
                            }
                            out
                        })
                    })
                    .collect();
                handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
            });
            drop(work);
            for st in stats {
                total.far_reads += st.far_reads;
                total.far_writes += st.far_writes;
                total.unimplemented_attempts += st.unimplemented_attempts;
                total.template_features += st.template_features;
            }
            for ((cx, cz), nine) in tasks {
                for (i, c) in nine.into_iter().enumerate() {
                    chunks.insert((cx + i as i32 % 3 - 1, cz + i as i32 / 3 - 1), c);
                }
            }
        }
        Ok(total)
    }

    /// vanilla `NoiseBasedChunkGenerator.getOrigin` (the `NoiseSpawnFinder` climate search over
    /// `spawn_target`, `ChunkPos.ZERO` without targets), memoized.
    /// Place the configured feature `id` (`minecraft:oak`, `minecraft:huge_red_mushroom`, …) at
    /// `origin` on a snapshot of a live level — `chunks` are the 3x3 chunks around the origin's
    /// chunk, copied from the level by the caller — drawing from `rnd` (vanilla
    /// `ConfiguredFeature.place` on a `ServerLevel`: saplings, mushrooms, fungi, bone meal).
    /// Returns whether the feature placed, every write in order (the caller replays them on the
    /// live level with their flags) and the block entities of the written positions afterwards.
    #[allow(clippy::type_complexity)]
    pub fn place_feature_live(
        &self,
        source: &dyn ResourceSource,
        id: &str,
        chunks: [&mut ProtoChunk; 9],
        rnd: &mut dyn crate::random::Rng,
        origin: (i32, i32, i32),
    ) -> Result<(bool, Vec<crate::region::RegionWrite>, Vec<((i32, i32, i32), crate::proto::BlockEntity)>), DfError> {
        let loader = Loader::new(source);
        let fl = crate::feature::FeatureLoader::new(&loader, &self.core.biomes);
        let feature = fl.feature(&serde_json::Value::String(id.to_owned()))?;
        let mut region = crate::region::WorldGenRegion::new(&self.core, chunks);
        region.write_log = Some(Vec::new());
        region.live = true;
        let placed = feature.place(&mut region, rnd, origin);
        let writes = region.write_log.take().unwrap_or_default();
        let mut bes = Vec::new();
        for w in &writes {
            if let crate::region::RegionWrite::Block { pos, .. } = w
                && let Some(be) = region.block_entity_mut(pos.0, pos.1, pos.2)
                && !bes.iter().any(|(p, _)| p == pos)
            {
                bes.push((*pos, be.clone()));
            }
        }
        Ok((placed, writes, bes))
    }

    pub fn spawn_origin(&self) -> ChunkPos {
        let c = &*self.core;
        *c.spawn_origin.get_or_init(|| crate::spawn::find_origin(&c.state.program, Some(&c.spawn_target)))
    }

    /// vanilla `ChunkGenerator.getSpawnHeight` (not overridden by the noise generator).
    pub fn spawn_height(&self) -> i32 {
        64
    }

    /// vanilla `MinecraftServer.setInitialSpawn` for this generator's dimension, generating the
    /// FULL chunks it inspects itself (terrain + structures (if hooks are installed) + features,
    /// decorated in z-then-x order, `threads` workers for terrain). Returns the spawn block and
    /// the generated chunks (reusable by the caller).
    pub fn initial_spawn(&self, threads: usize) -> ((i32, i32, i32), ChunkMap) {
        let mut level = GeneratedSpawnLevel { g: self, chunks: Default::default(), decorated: Default::default(), threads };
        let spawn = crate::spawn::initial_spawn(self.spawn_origin(), &mut level);
        (spawn, level.chunks)
    }

    /// The parallel schedule of [`Self::decorate_area`]: chunk centres grouped by wave (see there).
    pub fn decoration_waves(&self, (x0, z0, x1, z1): (i32, i32, i32, i32)) -> Vec<Vec<(i32, i32)>> {
        let w = (x1 - x0 + 1) as usize;
        let mut wave = vec![0usize; w * (z1 - z0 + 1) as usize];
        let idx = |x: i32, z: i32| (z - z0) as usize * w + (x - x0) as usize;
        let mut start_wave: std::collections::HashMap<(usize, i32, i32, i32), usize> = std::collections::HashMap::new();
        let hooks = self.core.structure_hooks.as_deref();
        for z in z0..=z1 {
            for x in x0..=x1 {
                let mut v = 0usize;
                // predecessors in z-then-x order within Chebyshev distance 2
                for dz in -2..=0 {
                    for dx in -2..=2 {
                        let (px, pz) = (x + dx, z + dz);
                        if (dz == 0 && dx >= 0) || px < x0 || px > x1 || pz < z0 {
                            continue;
                        }
                        v = v.max(wave[idx(px, pz)] + 1);
                    }
                }
                let starts = hooks.map(|h| h.referenced_starts(ChunkPos::new(x, z))).unwrap_or_default();
                for s in &starts {
                    if let Some(&sw) = start_wave.get(s) {
                        v = v.max(sw + 1);
                    }
                }
                wave[idx(x, z)] = v;
                for s in starts {
                    let e = start_wave.entry(s).or_insert(v);
                    *e = (*e).max(v);
                }
            }
        }
        let n = wave.iter().copied().max().map_or(0, |m| m + 1);
        let mut out = vec![Vec::new(); n];
        for z in z0..=z1 {
            for x in x0..=x1 {
                out[wave[idx(x, z)]].push((x, z));
            }
        }
        out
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

    /// vanilla: `NoiseBasedChunkGenerator.getBaseHeight` (any heightmap type's predicate)
    /// (first free y above the highest matching block of the noise column, or the minimum y).
    pub fn base_height(&self, x: i32, z: i32, heightmap: crate::proto::Hm) -> i32 {
        let c = &*self.core;
        let motion = &c.terrain.motion;
        let r = crate::terrain::base_height(&c.state, &c.terrain, x, z, |s| motion.opaque(heightmap, s));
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

/// [`crate::spawn::SpawnLevel`] over chunks generated on demand (FULL = decorated with all
/// neighbours decorated, like vanilla's `LIGHT` requirement `FEATURES` at radius 1).
struct GeneratedSpawnLevel<'g> {
    g: &'g NoiseChunkGenerator,
    chunks: ChunkMap,
    decorated: std::collections::HashSet<(i32, i32)>,
    threads: usize,
}

impl GeneratedSpawnLevel<'_> {
    fn ensure_full(&mut self, cx: i32, cz: i32) {
        let need: Vec<(i32, i32)> =
            (cz - 1..=cz + 1).flat_map(|z| (cx - 1..=cx + 1).map(move |x| (x, z))).filter(|p| !self.decorated.contains(p)).collect();
        if need.is_empty() {
            return;
        }
        let mut terrain: Vec<(i32, i32)> = Vec::new();
        for &(x, z) in &need {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let p = (x + dx, z + dz);
                    if !self.chunks.contains_key(&p) && !terrain.contains(&p) {
                        terrain.push(p);
                    }
                }
            }
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let g = self.g;
        let made: Vec<((i32, i32), ProtoChunk)> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..self.threads.clamp(1, terrain.len().max(1)))
                .map(|_| {
                    let (terrain, next) = (&terrain, &next);
                    s.spawn(move || {
                        let mut v = Vec::new();
                        while let Some(&(x, z)) = terrain.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                            v.push(((x, z), g.generate_proto(ChunkPos::new(x, z))));
                        }
                        v
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        self.chunks.extend(made);
        for (x, z) in need {
            // the neighbourhood is complete by construction
            if self.g.decorate_area(&mut self.chunks, (x, z, x, z), 1).is_ok() {
                self.decorated.insert((x, z));
            }
        }
    }
}

impl crate::spawn::SpawnLevel for GeneratedSpawnLevel<'_> {
    fn min_y(&self) -> i32 {
        self.g.core.dim_min_y
    }
    fn has_ceiling(&self) -> bool {
        self.g.core.has_ceiling
    }
    fn spawn_height(&self) -> i32 {
        self.g.spawn_height()
    }
    fn chunk_height(&mut self, hm: crate::proto::Hm, x: i32, z: i32) -> i32 {
        self.ensure_full(x >> 4, z >> 4);
        let preds = &self.g.core.terrain.motion;
        match self.chunks.get_mut(&(x >> 4, z >> 4)) {
            Some(c) => c.get_height(hm, x & 15, z & 15, preds),
            None => self.g.core.dim_min_y - 1,
        }
    }
    fn block(&mut self, x: i32, y: i32, z: i32) -> mc_data::BlockState {
        self.ensure_full(x >> 4, z >> 4);
        self.chunks.get(&(x >> 4, z >> 4)).map_or(mc_data::BlockState::AIR, |c| c.get(x & 15, y, z & 15))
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
