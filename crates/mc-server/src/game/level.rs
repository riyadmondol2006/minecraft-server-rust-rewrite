//! One dimension: loaded chunks, asynchronous load/generation on a worker pool, persistence via
//! mc-anvil, and cached network encoding of chunks (vanilla `ServerLevel` / `ChunkMap`, much
//! simplified: chunks are either absent, in flight, or fully loaded).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crossbeam_channel::{Receiver, Sender};
use mc_anvil::{ChunkData, RegionStorage};
use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};
use mc_protocol::packets::play::{BlockEntityInfo, HeightmapData, LevelChunkWithLight, LightData};
use mc_protocol::types::BitSet;
use mc_protocol::encode_packet;
use mc_world::{Chunk, ChunkPos, ChunkStatus, HeightmapType, LightNibbles};
use mc_worldgen::ChunkGenerator;
use tracing::{debug, warn};

use crate::data::DimensionType;
use crate::metrics::Metrics;

pub struct LoadedChunk {
    pub data: ChunkData,
    pub dirty: bool,
    /// Cached `level_chunk_with_light` payload (id + body); cleared on any change.
    pub packet: Option<Arc<Vec<u8>>>,
    /// Number of players whose tracking view contains this chunk.
    pub viewers: u32,
    /// Tick at which the chunk stopped being viewed (for delayed unload).
    pub unviewed_since: Option<u64>,
}

pub enum ChunkResult {
    Loaded(ChunkPos, Box<ChunkData>, bool),
    Failed(ChunkPos, String),
    /// Re-inserted synchronously from a pending save (reported so viewers get it).
    Restored(ChunkPos),
}

pub struct Level {
    pub name: String,
    pub dim: DimensionType,
    pub sea_level: i32,
    pub generator: Arc<dyn ChunkGenerator>,
    pub generator_name: String,
    pub storage: Option<Arc<RegionStorage>>,
    pub chunks: HashMap<ChunkPos, LoadedChunk>,
    pub in_flight: HashSet<ChunkPos>,
    /// Chunks whose stored data could not be read: never regenerated (that would overwrite the
    /// original data) and never re-requested.
    pub failed: HashSet<ChunkPos>,
    results_tx: Sender<ChunkResult>,
    results_rx: Receiver<ChunkResult>,
    pub biomes: Arc<Vec<String>>,
    pool: Arc<rayon::ThreadPool>,
    /// Dedicated region-write workers (`mcrs.toml` threads.io-threads).
    io_pool: Arc<rayon::ThreadPool>,
    metrics: Arc<Metrics>,
    /// Chunk snapshots being written in the background. A chunk requested while its save is in
    /// flight is restored from here (never from possibly stale disk data).
    pending_saves: Arc<parking_lot::Mutex<HashMap<ChunkPos, Arc<ChunkData>>>>,
}

impl Level {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: String,
        dim: DimensionType,
        generator: Arc<dyn ChunkGenerator>,
        generator_name: String,
        storage: Option<Arc<RegionStorage>>,
        biomes: Arc<Vec<String>>,
        pool: Arc<rayon::ThreadPool>,
        io_pool: Arc<rayon::ThreadPool>,
        metrics: Arc<Metrics>,
    ) -> Self {
        let (results_tx, results_rx) = crossbeam_channel::unbounded();
        let sea_level = generator.sea_level();
        Level {
            name,
            dim,
            sea_level,
            generator,
            generator_name,
            storage,
            chunks: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            results_tx,
            results_rx,
            biomes,
            pool,
            io_pool,
            metrics,
            pending_saves: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        }
    }

    pub fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    /// Request a chunk (load from disk, else generate) on the worker pool.
    pub fn request(&mut self, pos: ChunkPos) {
        if self.chunks.contains_key(&pos) || self.failed.contains(&pos) || self.in_flight.contains(&pos) {
            return;
        }
        if let Some(data) = self.pending_saves.lock().get(&pos).cloned() {
            // Still being written: reuse the in-memory snapshot (and keep it dirty).
            self.chunks.insert(
                pos,
                LoadedChunk { data: (*data).clone(), dirty: true, packet: None, viewers: 0, unviewed_since: None },
            );
            let _ = self.results_tx.send(ChunkResult::Restored(pos));
            self.metrics.chunk_gen_queued.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.in_flight.insert(pos);
        self.metrics.chunk_gen_queued.fetch_add(1, Ordering::Relaxed);
        let generator = self.generator.clone();
        let storage = self.storage.clone();
        let biomes = self.biomes.clone();
        let tx = self.results_tx.clone();
        let (min_y, height) = (self.dim.min_y, self.dim.height);
        let metrics = self.metrics.clone();
        self.pool.spawn(move || {
            let r = load_or_generate(pos, generator.as_ref(), storage.as_deref(), &biomes, min_y, height, &metrics);
            let _ = tx.send(r);
        });
    }

    /// Drain finished jobs; returns positions that became loaded.
    pub fn collect_results(&mut self, tick: u64) -> Vec<ChunkPos> {
        let mut done = Vec::new();
        while let Ok(r) = self.results_rx.try_recv() {
            self.metrics.chunk_gen_queued.fetch_sub(1, Ordering::Relaxed);
            match r {
                ChunkResult::Loaded(pos, data, generated) => {
                    self.in_flight.remove(&pos);
                    self.chunks.insert(
                        pos,
                        LoadedChunk {
                            data: *data,
                            dirty: generated,
                            packet: None,
                            viewers: 0,
                            unviewed_since: Some(tick),
                        },
                    );
                    done.push(pos);
                }
                ChunkResult::Restored(pos) => done.push(pos),
                ChunkResult::Failed(pos, e) => {
                    self.in_flight.remove(&pos);
                    self.failed.insert(pos);
                    tracing::error!(
                        "chunk {pos} in {} could not be loaded and will not be sent or overwritten: {e}",
                        self.name
                    );
                }
            }
        }
        done
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    // ---- blocks ------------------------------------------------------------------------

    pub fn get_block(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let c = self.chunks.get(&ChunkPos::new(x >> 4, z >> 4))?;
        if y < self.dim.min_y || y >= self.dim.min_y + self.dim.height as i32 {
            return Some(BlockState::AIR);
        }
        Some(c.data.chunk.get_block((x & 15) as u32, y, (z & 15) as u32))
    }

    /// Set a block in a loaded chunk; updates heightmaps and invalidates the packet cache.
    /// Returns the previous state, or `None` if the chunk is not loaded / y out of range.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, s: BlockState) -> Option<BlockState> {
        if y < self.dim.min_y || y >= self.dim.min_y + self.dim.height as i32 {
            return None;
        }
        let c = self.chunks.get_mut(&ChunkPos::new(x >> 4, z >> 4))?;
        let (lx, lz) = ((x & 15) as u32, (z & 15) as u32);
        let old = c.data.chunk.set_block(lx, y, lz, s);
        if old != s {
            c.dirty = true;
            c.packet = None;
            update_heightmaps_column(&mut c.data.chunk, lx, lz);
            // Removing a block removes its block entity.
            if old.physical().block_entity {
                c.data.block_entities.retain(|be| !be_at(be, x, y, z));
            }
        }
        Some(old)
    }

    // ---- network encoding --------------------------------------------------------------

    /// `level_chunk_with_light` payload for a loaded chunk (cached).
    pub fn chunk_packet(&mut self, pos: ChunkPos) -> Option<Arc<Vec<u8>>> {
        let has_sky = self.dim.has_skylight;
        let c = self.chunks.get_mut(&pos)?;
        if c.packet.is_none() {
            c.packet = Some(Arc::new(encode_chunk(&c.data, has_sky)));
        }
        c.packet.clone()
    }

    /// Positions of loaded chunks without a cached packet among `wanted` (for parallel encoding).
    pub fn encode_missing(&mut self, wanted: &[ChunkPos]) {
        let has_sky = self.dim.has_skylight;
        let todo: Vec<ChunkPos> = wanted
            .iter()
            .copied()
            .filter(|p| self.chunks.get(p).is_some_and(|c| c.packet.is_none()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if todo.len() <= 1 {
            for p in todo {
                self.chunk_packet(p);
            }
            return;
        }
        let chunks = &self.chunks;
        let encoded: Vec<(ChunkPos, Vec<u8>)> = self.pool.install(|| {
            use rayon::prelude::*;
            todo.par_iter().filter_map(|p| chunks.get(p).map(|c| (*p, encode_chunk(&c.data, has_sky)))).collect()
        });
        for (p, bytes) in encoded {
            if let Some(c) = self.chunks.get_mut(&p) {
                c.packet = Some(Arc::new(bytes));
            }
        }
    }

    // ---- saving --------------------------------------------------------------------------

    /// Write dirty chunks (or all with `all`). With `wait`, block until written (shutdown,
    /// `save-all flush`); otherwise snapshots are written in the background without stalling the
    /// tick. Returns the number of chunks scheduled.
    pub fn save_chunks(&mut self, all: bool, wait: bool) -> usize {
        if self.storage.is_none() {
            return 0;
        }
        let mut jobs = Vec::new();
        for (pos, c) in self.chunks.iter_mut() {
            if c.dirty || all {
                jobs.push((*pos, Arc::new(c.data.clone())));
                c.dirty = false;
            }
        }
        let n = jobs.len();
        self.write_async(jobs);
        if wait {
            self.wait_for_saves();
        }
        n
    }

    /// Block until all background saves finished.
    pub fn wait_for_saves(&self) {
        while !self.pending_saves.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn write_async(&self, jobs: Vec<(ChunkPos, Arc<ChunkData>)>) {
        let Some(storage) = self.storage.clone() else { return };
        if jobs.is_empty() {
            return;
        }
        {
            let mut pending = self.pending_saves.lock();
            for (p, d) in &jobs {
                pending.insert(*p, d.clone());
            }
        }
        let pending = self.pending_saves.clone();
        let biomes = self.biomes.clone();
        let name = self.name.clone();
        for chunk_jobs in jobs.chunks(64) {
            let chunk_jobs = chunk_jobs.to_vec();
            let (storage, pending, biomes, name) = (storage.clone(), pending.clone(), biomes.clone(), name.clone());
            self.io_pool.spawn(move || {
                for (pos, data) in chunk_jobs {
                    match data.to_nbt(biomes.as_ref()) {
                        Ok(nbt) => {
                            if let Err(e) = storage.write(pos.x, pos.z, &nbt) {
                                warn!("failed to save chunk {pos} in {name}: {e}");
                            }
                        }
                        Err(e) => warn!("failed to serialize chunk {pos} in {name}: {e}"),
                    }
                    let mut p = pending.lock();
                    if p.get(&pos).is_some_and(|d| Arc::ptr_eq(d, &data)) {
                        p.remove(&pos);
                    }
                }
            });
        }
    }

    /// Unload unviewed chunks: each must have been unviewed for at least `grace` ticks, and at
    /// most `cache` of them are kept (oldest unloaded first). Dirty chunks are saved first.
    pub fn unload_unviewed(&mut self, tick: u64, grace: u64, keep: &HashSet<ChunkPos>, cache: usize) -> usize {
        let mut idle: Vec<(u64, ChunkPos)> = self
            .chunks
            .iter()
            .filter(|(p, c)| c.viewers == 0 && !keep.contains(p))
            .filter_map(|(p, c)| c.unviewed_since.map(|t| (t, *p)))
            .filter(|(t, _)| tick >= t + grace)
            .collect();
        if idle.len() <= cache {
            // Cached chunks do not need their encoded packets.
            for (_, p) in &idle {
                if let Some(c) = self.chunks.get_mut(p) {
                    c.packet = None;
                }
            }
            return 0;
        }
        idle.sort_unstable();
        let victims: Vec<ChunkPos> = idle[..idle.len() - cache].iter().map(|(_, p)| *p).collect();
        self.evict(&victims);
        victims.len()
    }

    /// Save (if dirty) and remove the given chunks if nobody views them.
    pub fn drop_unviewed(&mut self, positions: &[ChunkPos]) {
        let victims: Vec<ChunkPos> =
            positions.iter().copied().filter(|p| self.chunks.get(p).is_some_and(|c| c.viewers == 0)).collect();
        self.evict(&victims);
    }

    fn evict(&mut self, victims: &[ChunkPos]) {
        let mut dirty = Vec::new();
        for p in victims {
            if let Some(c) = self.chunks.remove(p)
                && c.dirty
            {
                dirty.push((*p, Arc::new(c.data)));
            }
        }
        self.write_async(dirty);
    }
}

fn be_at(be: &Compound, x: i32, y: i32, z: i32) -> bool {
    be.get("x").and_then(|v| v.as_i32()) == Some(x)
        && be.get("y").and_then(|v| v.as_i32()) == Some(y)
        && be.get("z").and_then(|v| v.as_i32()) == Some(z)
}

fn load_or_generate(
    pos: ChunkPos,
    generator: &dyn ChunkGenerator,
    storage: Option<&RegionStorage>,
    biomes: &Vec<String>,
    min_y: i32,
    height: u32,
    metrics: &Metrics,
) -> ChunkResult {
    // Stored chunk data is never replaced on read errors: fail loudly and keep the file intact.
    let mut keep_raw = Compound::new();
    if let Some(s) = storage {
        match s.read(pos.x, pos.z) {
            Ok(Some(nbt)) => match ChunkData::from_nbt(nbt, min_y, height, biomes) {
                Ok(mut data) if data.chunk.status >= ChunkStatus::Terrain => {
                    finalize_chunk(&mut data.chunk);
                    metrics.chunks_loaded_from_disk.fetch_add(1, Ordering::Relaxed);
                    return ChunkResult::Loaded(pos, Box::new(data), false);
                }
                Ok(data) => {
                    // No terrain yet (e.g. structure starts / biomes only): generating terrain
                    // loses nothing; keep the stored extra data (structure starts/references).
                    debug!("chunk {pos} on disk has status {:?}; generating terrain", data.chunk.status);
                    keep_raw = data.raw_extra;
                }
                Err(e) => return ChunkResult::Failed(pos, format!("unreadable chunk NBT: {e}")),
            },
            Ok(None) => {}
            Err(e) => return ChunkResult::Failed(pos, format!("region read: {e}")),
        }
    }
    let mut chunk = generator.generate(pos);
    if chunk.min_y != min_y || chunk.height() != height {
        return ChunkResult::Failed(pos, "generator geometry does not match dimension type".into());
    }
    // Keep the generator's status (noise terrain = minecraft:terrain) so the official server can
    // resume generation of the missing stages if the world is moved back to it.
    finalize_chunk(&mut chunk);
    metrics.chunks_generated.fetch_add(1, Ordering::Relaxed);
    ChunkResult::Loaded(
        pos,
        Box::new(ChunkData {
            chunk,
            block_entities: Vec::new(),
            block_ticks: List::Empty,
            fluid_ticks: List::Empty,
            raw_extra: keep_raw,
        }),
        true,
    )
}

/// Recompute section counters, client heightmaps and the simplified sky light.
fn finalize_chunk(chunk: &mut Chunk) {
    for s in &mut chunk.sections {
        s.recount();
    }
    for t in [HeightmapType::WorldSurface, HeightmapType::MotionBlocking, HeightmapType::MotionBlockingNoLeaves] {
        recompute_heightmap(chunk, t);
    }
}

/// vanilla: Heightmap.Types predicates
fn heightmap_pred(t: HeightmapType, s: BlockState) -> bool {
    match t {
        HeightmapType::WorldSurface | HeightmapType::WorldSurfaceWg => !s.is_air(),
        HeightmapType::MotionBlocking | HeightmapType::OceanFloor | HeightmapType::OceanFloorWg => {
            blocks_motion(s) || (t == HeightmapType::MotionBlocking && s.has_fluid())
        }
        HeightmapType::MotionBlockingNoLeaves => (blocks_motion(s) || s.has_fluid()) && !is_leaves(s),
    }
}

/// vanilla: BlockBehaviour.BlockStateBase.blocksMotion (legacy solid, minus cobweb/bamboo sapling)
fn blocks_motion(s: BlockState) -> bool {
    let n = s.block().name();
    n != "minecraft:cobweb" && n != "minecraft:bamboo_sapling" && s.physical().solid
}

fn is_leaves(s: BlockState) -> bool {
    s.block().name().ends_with("_leaves")
}

fn recompute_heightmap(chunk: &mut Chunk, t: HeightmapType) {
    chunk.recompute_heightmap(t, |s| heightmap_pred(t, s));
}

fn update_heightmaps_column(chunk: &mut Chunk, x: u32, z: u32) {
    let min_y = chunk.min_y;
    let max_y = chunk.max_y();
    for t in [HeightmapType::WorldSurface, HeightmapType::MotionBlocking, HeightmapType::MotionBlockingNoLeaves] {
        let mut h = 0u16;
        for y in (min_y..=max_y).rev() {
            if heightmap_pred(t, chunk.get_block(x, y, z)) {
                h = (y - min_y + 1) as u16;
                break;
            }
        }
        chunk.heightmap_mut(t).set_relative(x as usize, z as usize, h);
    }
}

/// Simplified sky light: 15 down to the first light-blocking block in each column, then
/// attenuated by each block's light_block (no horizontal propagation). No block light.
fn sky_light_sections(chunk: &Chunk) -> Vec<LightNibbles> {
    let n = chunk.sections.len();
    let mut out: Vec<LightNibbles> = (0..n).map(|_| LightNibbles::new(0)).collect();
    for z in 0..16usize {
        for x in 0..16usize {
            let mut level: i32 = 15;
            for y in (chunk.min_y..=chunk.max_y()).rev() {
                let s = chunk.get_block(x as u32, y, z as u32);
                let opacity = s.physical().light_block as i32;
                if opacity > 0 {
                    level = (level - opacity).max(0);
                } else if level < 15 {
                    // Below the direct-sky column light no longer passes without loss.
                    level -= 1;
                }
                if level == 0 {
                    break;
                }
                let si = ((y - chunk.min_y) >> 4) as usize;
                out[si].set(x, (y & 15) as usize, z, level as u8);
            }
        }
    }
    out
}

/// vanilla: ClientboundLevelChunkWithLightPacket(LevelChunk, LightEngine, null, null)
pub fn encode_chunk(data: &ChunkData, has_sky: bool) -> Vec<u8> {
    let chunk = &data.chunk;
    let height = chunk.height();
    let mut sections = Vec::with_capacity(chunk.sections.len() * 64);
    for s in &chunk.sections {
        s.write_network(&mut sections);
    }
    let heightmaps = [HeightmapType::WorldSurface, HeightmapType::MotionBlocking, HeightmapType::MotionBlockingNoLeaves]
        .into_iter()
        .filter_map(|t| {
            chunk.heightmap(t).map(|h| HeightmapData { kind: t.network_id(), data: h.to_longs(height) })
        })
        .collect();
    let n = chunk.sections.len();
    let mut light = LightData {
        sky_y_mask: BitSet::new(),
        block_y_mask: BitSet::new(),
        empty_sky_y_mask: BitSet::new(),
        empty_block_y_mask: BitSet::new(),
        sky_updates: Vec::new(),
        block_updates: Vec::new(),
    };
    // Light sections span one below and one above the chunk (index 0 = min section - 1). Like
    // vanilla, data layers exist only up to one section above the highest non-empty section; the
    // client treats sections above that as open sky.
    let top = chunk.sections.iter().rposition(|s| !s.has_only_air());
    if let Some(top) = top {
        let last = (top + 2).min(n + 1); // light index of the section above the top one
        if has_sky {
            let sky = sky_light_sections(chunk);
            for i in 0..=last {
                let nib = match i {
                    0 => None,
                    i if i == n + 1 => Some(LightNibbles::new(15)),
                    i => Some(sky[i - 1].clone()),
                };
                match nib {
                    Some(l) if !l.is_uniform(0) => {
                        light.sky_y_mask.set(i);
                        light.sky_updates.push(l.0.to_vec());
                    }
                    _ => light.empty_sky_y_mask.set(i),
                }
            }
        }
        for i in 0..=last {
            light.empty_block_y_mask.set(i);
        }
    }
    let block_entities = data.block_entities.iter().filter_map(block_entity_info).collect();
    let p = LevelChunkWithLight {
        x: chunk.pos.x,
        z: chunk.pos.z,
        heightmaps,
        data: sections,
        block_entities,
        light,
    };
    encode_packet(&p)
}

/// Block entities whose saved data equals their client update tag (vanilla `getUpdateTag` for
/// these types is `saveCustomOnly`/`saveWithoutMetadata`); others are sent with no data.
fn block_entity_info(be: &Compound) -> Option<BlockEntityInfo> {
    let id = be.get("id")?.as_str()?;
    let kind = mc_data::registries::BLOCK_ENTITY_TYPE.id_of(id)? as i32;
    let x = be.get("x")?.as_i32()?;
    let y = be.get("y")?.as_i32()?;
    let z = be.get("z")?.as_i32()?;
    let sends_data = matches!(
        id,
        "minecraft:sign" | "minecraft:hanging_sign" | "minecraft:banner" | "minecraft:skull" | "minecraft:decorated_pot"
    );
    let tag = sends_data.then(|| {
        let mut c = be.clone();
        for k in ["id", "x", "y", "z", "keepPacked"] {
            c.shift_remove(k);
        }
        Tag::Compound(c)
    });
    Some(BlockEntityInfo { packed_xz: (((x & 15) << 4) | (z & 15)) as u8, y: y as i16, kind, tag })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_chunk_encodes_and_decodes() {
        let plains = 0u16;
        let generator = mc_worldgen::flat::FlatGenerator::classic(plains);
        let mut chunk = generator.generate(ChunkPos::new(0, 0));
        finalize_chunk(&mut chunk);
        let data = ChunkData {
            chunk,
            block_entities: Vec::new(),
            block_ticks: List::Empty,
            fluid_ticks: List::Empty,
            raw_extra: Compound::new(),
        };
        let payload = encode_chunk(&data, true);
        let (id, body) = mc_protocol::packets::split_id(&payload).unwrap();
        assert_eq!(id, mc_data::packets::play::clientbound::LEVEL_CHUNK_WITH_LIGHT);
        let p: LevelChunkWithLight = mc_protocol::packets::decode_body(body).unwrap();
        assert_eq!(p.heightmaps.len(), 3);
        // vanilla flat: light data for the bottom section and the one above, bottom boundary empty
        assert_eq!(p.light.sky_updates.len(), 2);
        assert_eq!(count(&p.light.empty_sky_y_mask, 26), 1);
        assert_eq!(count(&p.light.empty_block_y_mask, 26), 3);
        // Grass at y=-61 → WORLD_SURFACE height = -60 - (-64) = 4
        assert_eq!(data.chunk.heightmap(HeightmapType::WorldSurface).unwrap().get_relative(0, 0), 4);
    }

    #[test]
    fn region_round_trip_keeps_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let storage = RegionStorage::new(dir.path(), false);
        let generator = mc_worldgen::flat::FlatGenerator::classic(0);
        let mut chunk = generator.generate(ChunkPos::new(0, 0));
        chunk.status = ChunkStatus::Full;
        let stone = BlockState::parse("minecraft:stone").unwrap();
        chunk.set_block(5, -60, 5, stone);
        let data = ChunkData { chunk, block_entities: vec![], block_ticks: List::Empty, fluid_ticks: List::Empty, raw_extra: Compound::new() };
        let biomes: Vec<String> = vec!["minecraft:plains".into()];
        storage.write(0, 0, &data.to_nbt(&biomes).unwrap()).unwrap();
        let metrics = Metrics::new();
        match load_or_generate(ChunkPos::new(0, 0), &generator, Some(&storage), &biomes, -64, 384, &metrics) {
            ChunkResult::Loaded(_, d, generated) => {
                assert!(!generated, "should come from disk, status {:?}", d.chunk.status);
                assert_eq!(d.chunk.get_block(5, -60, 5), stone);
            }
            ChunkResult::Failed(_, e) => panic!("{e}"),
            ChunkResult::Restored(_) => panic!("unexpected restore"),
        }
    }

    fn count(b: &BitSet, n: usize) -> usize {
        (0..n).filter(|i| b.get(*i)).count()
    }
}
