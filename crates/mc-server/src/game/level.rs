//! One dimension (vanilla `ServerLevel` state + `ChunkMap`/`ServerChunkCache` storage):
//! loaded chunks with their block entities, scheduled ticks and entities; asynchronous
//! load/generation on a worker pool; persistence via mc-anvil (`region/` and `entities/`);
//! cached network encoding of chunks; per-section block-change batching (vanilla
//! `ChunkHolder.changedBlocksPerSection`).
//!
//! OWNERSHIP: architect (core). Chunk status is simplified: a chunk is absent, in flight, or
//! fully loaded; ticking levels come from player simulation distance (vanilla
//! `DistanceManager` PLAYER_SIMULATION tickets: entity ticking = Chebyshev distance
//! ≤ simulation distance, block ticking ≤ simulation distance + 1).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crossbeam_channel::{Receiver, Sender};
use mc_anvil::{ChunkData, RegionStorage};
use mc_data::{Block, BlockState};
use mc_nbt::{Compound, List, Tag};
use mc_protocol::encode_packet;
use mc_protocol::packets::play::{HeightmapData, LevelChunkWithLight, LightData};
use mc_protocol::types::{BitSet, BlockPos};
use mc_world::{Chunk, ChunkPos, ChunkStatus, HeightmapType, LightNibbles};
use mc_worldgen::ChunkGenerator;
use mc_worldgen::random::LegacyRandom;
use tracing::{debug, warn};

use crate::block::neighbor::NeighborUpdater;
use crate::block_entity::BlockEntity;
use crate::data::DimensionType;
use crate::entity::EntityStore;
use crate::metrics::Metrics;
use crate::physics::collide::{BlockView, BorderBox};
use crate::ticks::{FluidType, LevelTicks};

pub struct LoadedChunk {
    pub data: ChunkData,
    pub dirty: bool,
    /// Cached `level_chunk_with_light` payload (id + body); cleared on any change.
    pub packet: Option<Arc<Vec<u8>>>,
    /// Number of players whose tracking view contains this chunk.
    pub viewers: u32,
    /// Tick at which the chunk stopped being viewed (for delayed unload).
    pub unviewed_since: Option<u64>,
    /// Typed block entities (the `data.block_entities` list is only filled when saving).
    pub block_entities: HashMap<BlockPos, BlockEntity>,
    /// vanilla ChunkHolder.changedBlocksPerSection (`(x << 8) | (z << 4) | y` local positions)
    pub section_changes: Option<Vec<Option<Vec<u16>>>>,
    /// cache of [`Level::randomly_ticking_sections`] (cleared on block changes)
    pub ticking_sections: Option<Vec<bool>>,
    /// Entities of this chunk were loaded from `entities/` (or the chunk is new).
    pub entities_loaded: bool,
}

pub enum ChunkResult {
    /// (pos, chunk, generated, entity records from `entities/`)
    Loaded(ChunkPos, Box<ChunkData>, bool, Vec<Compound>),
    Failed(ChunkPos, String),
    /// Re-inserted synchronously from a pending save (reported so viewers get it).
    Restored(ChunkPos),
}

/// vanilla BlockEventData
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockEventData {
    pub pos: BlockPos,
    pub block: Block,
    pub b0: i32,
    pub b1: i32,
}

/// Entity chunk records being written (`None` = clear the record).
type PendingEntitySaves = Arc<parking_lot::Mutex<HashMap<ChunkPos, Option<Arc<Vec<Compound>>>>>>;

pub struct Level {
    pub name: String,
    pub dim: DimensionType,
    pub sea_level: i32,
    pub generator: Arc<dyn ChunkGenerator>,
    pub generator_name: String,
    pub storage: Option<Arc<RegionStorage>>,
    /// `entities/` region storage (vanilla EntityStorage).
    pub entity_storage: Option<Arc<RegionStorage>>,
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
    /// Entity chunk records being written (`None` = clear the record).
    pending_entity_saves: PendingEntitySaves,
    /// Chunks known to have no entity record on disk (vanilla EntityStorage.emptyChunks).
    empty_entity_chunks: HashSet<ChunkPos>,

    // ---- gameplay state (vanilla ServerLevel) ---------------------------------------------
    pub entities: EntityStore,
    pub block_ticks: LevelTicks<Block>,
    pub fluid_ticks: LevelTicks<FluidType>,
    /// vanilla blockEvents (ObjectLinkedOpenHashSet: insertion order, no duplicates)
    pub block_events: std::collections::VecDeque<BlockEventData>,
    /// vanilla Level.random (LegacyRandomSource)
    pub random: LegacyRandom,
    /// vanilla Level.randValue (getBlockRandomPos LCG)
    pub rand_value: i32,
    /// vanilla ServerLevel.threadSafeRandom (sound seeds; kept apart from `random`)
    pub thread_safe_random: LegacyRandom,
    /// vanilla Level.subTickCount
    pub sub_tick_count: i64,
    pub neighbors: NeighborUpdater,
    changed_chunks: Vec<ChunkPos>,
    changed_set: HashSet<ChunkPos>,
    /// Chunks within simulation distance of a player (entity ticking / block ticking).
    entity_ticking: HashSet<ChunkPos>,
    block_ticking: HashSet<ChunkPos>,
    /// Server view distance (for entity tracking ranges).
    pub view_distance: i32,
    pub border: BorderBox,
    /// vanilla Level rain/thunder levels (0..1) and their previous values
    pub rain_level: f32,
    pub o_rain_level: f32,
    pub thunder_level: f32,
    pub o_thunder_level: f32,
}

impl Level {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: String,
        dim: DimensionType,
        generator: Arc<dyn ChunkGenerator>,
        generator_name: String,
        storage: Option<Arc<RegionStorage>>,
        entity_storage: Option<Arc<RegionStorage>>,
        biomes: Arc<Vec<String>>,
        pool: Arc<rayon::ThreadPool>,
        io_pool: Arc<rayon::ThreadPool>,
        metrics: Arc<Metrics>,
        max_chained_neighbor_updates: i32,
        view_distance: i32,
    ) -> Self {
        let (results_tx, results_rx) = crossbeam_channel::unbounded();
        let sea_level = generator.sea_level();
        // vanilla RandomSource.create() / randValue = RandomSource.create().nextInt()
        let seed: i64 = rand::random();
        let mut random = LegacyRandom::new(seed);
        let rand_value = random.next_int();
        Level {
            name,
            dim,
            sea_level,
            generator,
            generator_name,
            storage,
            entity_storage,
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
            pending_entity_saves: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            empty_entity_chunks: HashSet::new(),
            entities: EntityStore::new(),
            block_ticks: LevelTicks::default(),
            fluid_ticks: LevelTicks::default(),
            block_events: std::collections::VecDeque::new(),
            random,
            rand_value,
            thread_safe_random: LegacyRandom::new(rand::random()),
            rain_level: 0.0,
            o_rain_level: 0.0,
            thunder_level: 0.0,
            o_thunder_level: 0.0,
            sub_tick_count: 0,
            neighbors: NeighborUpdater::new(max_chained_neighbor_updates),
            changed_chunks: Vec::new(),
            changed_set: HashSet::new(),
            entity_ticking: HashSet::new(),
            block_ticking: HashSet::new(),
            view_distance,
            // vanilla WorldBorder defaults: centre 0,0, size 5.9999968E7
            border: BorderBox { min_x: -29_999_984.0, min_z: -29_999_984.0, max_x: 29_999_984.0, max_z: 29_999_984.0 },
        }
    }

    pub fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    pub fn max_y(&self) -> i32 {
        self.dim.min_y + self.dim.height as i32 - 1
    }

    pub fn border_box(&self) -> BorderBox {
        self.border
    }

    /// Request a chunk (load from disk, else generate) on the worker pool.
    pub fn request(&mut self, pos: ChunkPos) {
        if self.chunks.contains_key(&pos) || self.failed.contains(&pos) || self.in_flight.contains(&pos) {
            return;
        }
        if let Some(data) = self.pending_saves.lock().get(&pos).cloned() {
            // Still being written: reuse the in-memory snapshot (and keep it dirty).
            self.chunks.insert(pos, new_loaded((*data).clone(), true, None));
            let _ = self.results_tx.send(ChunkResult::Restored(pos));
            self.metrics.chunk_gen_queued.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.in_flight.insert(pos);
        self.metrics.chunk_gen_queued.fetch_add(1, Ordering::Relaxed);
        let generator = self.generator.clone();
        let storage = self.storage.clone();
        let entity_storage = self.entity_storage.clone();
        let pending_entities = self.pending_entity_saves.lock().get(&pos).cloned();
        let biomes = self.biomes.clone();
        let tx = self.results_tx.clone();
        let (min_y, height) = (self.dim.min_y, self.dim.height);
        let metrics = self.metrics.clone();
        self.pool.spawn(move || {
            let r = match load_or_generate(pos, generator.as_ref(), storage.as_deref(), &biomes, min_y, height, &metrics) {
                ChunkResult::Loaded(p, d, g, _) => {
                    // entity records: an in-flight save wins over disk (never read stale data)
                    let ents = match pending_entities {
                        Some(Some(v)) => Ok((*v).clone()),
                        Some(None) => Ok(Vec::new()),
                        None => load_entities(entity_storage.as_deref(), pos),
                    };
                    match ents {
                        Ok(e) => ChunkResult::Loaded(p, d, g, e),
                        Err(e) => ChunkResult::Failed(pos, format!("entity chunk: {e}")),
                    }
                }
                other => other,
            };
            let _ = tx.send(r);
        });
    }

    /// Drain finished jobs; returns (position, entity records) of chunks that became loaded.
    pub fn collect_results(&mut self, tick: u64) -> Vec<(ChunkPos, Vec<Compound>)> {
        let mut done = Vec::new();
        while let Ok(r) = self.results_rx.try_recv() {
            self.metrics.chunk_gen_queued.fetch_sub(1, Ordering::Relaxed);
            match r {
                ChunkResult::Loaded(pos, data, generated, entities) => {
                    self.in_flight.remove(&pos);
                    self.chunks.insert(pos, new_loaded(*data, generated, Some(tick)));
                    done.push((pos, entities));
                }
                ChunkResult::Restored(pos) => {
                    let ents = match self.pending_entity_saves.lock().get(&pos).cloned() {
                        Some(Some(v)) => (*v).clone(),
                        _ => Vec::new(),
                    };
                    done.push((pos, ents));
                }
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

    /// Turn the stored block entities and scheduled ticks of a newly loaded chunk into live
    /// state (vanilla `LevelChunk` post-load + `LevelTicks.addContainer`).
    pub fn activate_chunk(&mut self, pos: ChunkPos, game_time: i64) {
        let Some(c) = self.chunks.get_mut(&pos) else { return };
        if !c.block_entities.is_empty() {
            return; // already active (restored from a pending save)
        }
        let raw = std::mem::take(&mut c.data.block_entities);
        for be in raw {
            let (Some(x), Some(y), Some(z)) = (
                be.get("x").and_then(|v| v.as_i32()),
                be.get("y").and_then(|v| v.as_i32()),
                be.get("z").and_then(|v| v.as_i32()),
            ) else {
                continue;
            };
            let bp = BlockPos::new(x, y, z);
            if (x >> 4, z >> 4) != (pos.x, pos.z) {
                warn!("block entity at {bp:?} is outside chunk {pos}; dropped");
                continue;
            }
            let state = c.data.chunk.get_block((x & 15) as u32, y, (z & 15) as u32);
            if let Some(b) = crate::block_entity::load(&be, bp, state) {
                c.block_entities.insert(bp, b);
            }
        }
        let bt = std::mem::take(&mut c.data.block_ticks);
        let ft = std::mem::take(&mut c.data.fluid_ticks);
        self.block_ticks.load_chunk(pos, &bt, game_time);
        self.fluid_ticks.load_chunk(pos, &ft, game_time);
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

    /// Sky light at a position under mcrs's simplified light model (the same column algorithm
    /// as [`sky_light_sections`], i.e. what clients receive): vertical only, no block light.
    /// Above the world 15, below it / unloaded 0, no sky (Nether/End) 0.
    pub fn approx_sky_light(&self, pos: BlockPos) -> i32 {
        if !self.dim.has_skylight {
            return 0;
        }
        let Some(c) = self.chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { return 0 };
        let chunk = &c.data.chunk;
        if pos.y > chunk.max_y() {
            return 15;
        }
        if pos.y < chunk.min_y {
            return 0;
        }
        let (x, z) = ((pos.x & 15) as u32, (pos.z & 15) as u32);
        let mut level: i32 = 15;
        for y in (pos.y..=chunk.max_y()).rev() {
            let opacity = chunk.get_block(x, y, z).physical().light_block as i32;
            if opacity > 0 {
                level = (level - opacity).max(0);
            } else if level < 15 {
                level -= 1;
            }
            if level <= 0 {
                return 0;
            }
        }
        level
    }

    pub fn section_is_empty(&self, pos: BlockPos) -> bool {
        let Some(c) = self.chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { return true };
        let i = (pos.y - self.dim.min_y) >> 4;
        c.data.chunk.sections.get(i as usize).is_none_or(|s| s.has_only_air())
    }

    /// Store a block without side effects (heightmaps + packet cache invalidation only).
    /// Returns the previous state, or `None` if the chunk is not loaded / y out of range.
    pub fn raw_set_block(&mut self, pos: BlockPos, s: BlockState) -> Option<BlockState> {
        if pos.y < self.dim.min_y || pos.y >= self.dim.min_y + self.dim.height as i32 {
            return None;
        }
        let c = self.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?;
        let (lx, lz) = ((pos.x & 15) as u32, (pos.z & 15) as u32);
        let old = c.data.chunk.set_block(lx, pos.y, lz, s);
        if old != s {
            c.dirty = true;
            c.packet = None;
            c.ticking_sections = None;
            update_heightmaps_column(&mut c.data.chunk, lx, lz);
        }
        Some(old)
    }

    pub fn mark_dirty(&mut self, cp: ChunkPos) {
        if let Some(c) = self.chunks.get_mut(&cp) {
            c.dirty = true;
            c.packet = None;
        }
    }

    // ---- block entities ------------------------------------------------------------------------

    pub fn block_entity(&self, pos: BlockPos) -> Option<&BlockEntity> {
        self.chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?.block_entities.get(&pos)
    }
    pub fn block_entity_mut(&mut self, pos: BlockPos) -> Option<&mut BlockEntity> {
        self.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?.block_entities.get_mut(&pos)
    }
    pub fn set_block_entity(&mut self, be: BlockEntity) {
        let cp = ChunkPos::new(be.pos.x >> 4, be.pos.z >> 4);
        if let Some(c) = self.chunks.get_mut(&cp) {
            c.dirty = true;
            c.packet = None;
            c.block_entities.insert(be.pos, be);
        }
    }
    pub fn remove_block_entity(&mut self, pos: BlockPos) -> Option<BlockEntity> {
        let c = self.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?;
        let r = c.block_entities.remove(&pos);
        if r.is_some() {
            c.dirty = true;
            c.packet = None;
        }
        r
    }
    /// Take a block entity out for its tick (`put_back_block_entity` restores it unless the
    /// block was replaced meanwhile).
    pub fn take_block_entity(&mut self, pos: BlockPos) -> Option<BlockEntity> {
        self.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?.block_entities.remove(&pos)
    }
    pub fn put_back_block_entity(&mut self, be: BlockEntity) {
        let cp = ChunkPos::new(be.pos.x >> 4, be.pos.z >> 4);
        if let Some(c) = self.chunks.get_mut(&cp)
            && !c.block_entities.contains_key(&be.pos)
            && c.data.chunk.get_block((be.pos.x & 15) as u32, be.pos.y, (be.pos.z & 15) as u32).block() == be.state.block()
        {
            c.block_entities.insert(be.pos, be);
        }
    }
    /// Positions of ticking block entities in block-ticking chunks (vanilla
    /// `blockEntityTickers` filtered by `shouldTickBlocksAt`), in a stable order.
    pub fn ticking_block_entities(&self) -> Vec<BlockPos> {
        let mut v: Vec<BlockPos> = self
            .chunks
            .iter()
            .filter(|(cp, _)| self.entity_ticking.contains(cp))
            .flat_map(|(_, c)| c.block_entities.values().filter(|be| be.logic.ticks(be.state)).map(|be| be.pos))
            .collect();
        v.sort_by_key(|p| (p.x >> 4, p.z >> 4, p.y, p.x, p.z));
        v
    }

    // ---- client block-change batching (vanilla ChunkHolder) -----------------------------------

    /// vanilla ChunkHolder.blockChanged
    pub fn block_changed(&mut self, pos: BlockPos) {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let n = (self.dim.height / 16) as usize;
        let si = ((pos.y - self.dim.min_y) >> 4) as usize;
        let Some(c) = self.chunks.get_mut(&cp) else { return };
        if si >= n {
            return;
        }
        let sections = c.section_changes.get_or_insert_with(|| vec![None; n]);
        let rel = (((pos.x & 15) << 8) | ((pos.z & 15) << 4) | (pos.y & 15)) as u16;
        let set = sections[si].get_or_insert_with(Vec::new);
        if !set.contains(&rel) {
            set.push(rel);
        }
        if self.changed_set.insert(cp) {
            self.changed_chunks.push(cp);
        }
    }
    pub fn take_changed_chunks(&mut self) -> Vec<ChunkPos> {
        self.changed_set.clear();
        std::mem::take(&mut self.changed_chunks)
    }
    pub fn take_section_changes(&mut self, cp: ChunkPos) -> Option<Vec<Option<Vec<u16>>>> {
        self.chunks.get_mut(&cp)?.section_changes.take()
    }

    // ---- ticking ranges ---------------------------------------------------------------------------

    /// Recompute ticking chunks from player chunk positions (vanilla PLAYER_SIMULATION tickets
    /// propagated by Chebyshev distance).
    pub fn update_ticking(&mut self, player_chunks: &[ChunkPos], simulation_distance: i32) {
        self.entity_ticking.clear();
        self.block_ticking.clear();
        let r = simulation_distance + 1;
        for c in player_chunks {
            for x in c.x - r..=c.x + r {
                for z in c.z - r..=c.z + r {
                    let cp = ChunkPos::new(x, z);
                    if !self.chunks.contains_key(&cp) {
                        continue;
                    }
                    let d = (x - c.x).abs().max((z - c.z).abs());
                    self.block_ticking.insert(cp);
                    if d <= simulation_distance {
                        self.entity_ticking.insert(cp);
                    }
                }
            }
        }
    }
    /// The entity-ticking chunk set (vanilla `isPositionTickingWithEntitiesLoaded`).
    pub fn entity_ticking_set(&self) -> &HashSet<ChunkPos> {
        &self.entity_ticking
    }
    /// Per-section `LevelChunkSection.isRandomlyTicking` (a randomly ticking block or fluid in
    /// the palette), cached until the chunk's blocks change.
    pub fn randomly_ticking_sections(&mut self, cp: ChunkPos) -> Vec<bool> {
        let Some(c) = self.chunks.get_mut(&cp) else { return Vec::new() };
        if let Some(v) = &c.ticking_sections {
            return v.clone();
        }
        let v: Vec<bool> = c
            .data
            .chunk
            .sections
            .iter()
            .map(|s| {
                !s.has_only_air()
                    && s.blocks.distinct().into_iter().any(|id| {
                        let st = BlockState(id);
                        // lava is the only randomly ticking fluid
                        st.is_randomly_ticking() || st.fluid().kind.ends_with("lava")
                    })
            })
            .collect();
        c.ticking_sections = Some(v.clone());
        v
    }
    /// vanilla `Level.canHaveWeather`
    pub fn can_have_weather(&self) -> bool {
        self.dim.has_skylight && !self.dim.has_ceiling && self.name != "minecraft:the_end"
    }
    /// vanilla `Level.isRaining` (rain level > 0.2)
    pub fn is_raining(&self) -> bool {
        self.can_have_weather() && self.rain_level as f64 > 0.2
    }
    /// vanilla `Level.isThundering` (thunder level > 0.9)
    pub fn is_thundering(&self) -> bool {
        self.can_have_weather() && self.thunder_level as f64 > 0.9
    }
    pub fn is_entity_ticking(&self, cp: ChunkPos) -> bool {
        self.entity_ticking.contains(&cp)
    }
    pub fn is_block_ticking(&self, cp: ChunkPos) -> bool {
        self.block_ticking.contains(&cp)
    }
    /// Entity-ticking chunks in a stable order (vanilla iterates its own ticking chunk set).
    pub fn entity_ticking_chunks(&self) -> Vec<ChunkPos> {
        let mut v: Vec<ChunkPos> = self.entity_ticking.iter().copied().collect();
        v.sort_by_key(|c| (c.x, c.z));
        v
    }

    // ---- network encoding --------------------------------------------------------------

    /// `level_chunk_with_light` payload for a loaded chunk (cached).
    pub fn chunk_packet(&mut self, pos: ChunkPos) -> Option<Arc<Vec<u8>>> {
        let has_sky = self.dim.has_skylight;
        let c = self.chunks.get_mut(&pos)?;
        if c.packet.is_none() {
            c.packet = Some(Arc::new(encode_chunk(&c.data, &c.block_entities, has_sky)));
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
            todo.par_iter()
                .filter_map(|p| chunks.get(p).map(|c| (*p, encode_chunk(&c.data, &c.block_entities, has_sky))))
                .collect()
        });
        for (p, bytes) in encoded {
            if let Some(c) = self.chunks.get_mut(&p) {
                c.packet = Some(Arc::new(bytes));
            }
        }
    }

    // ---- saving --------------------------------------------------------------------------

    /// Snapshot of a chunk for saving: block entities and scheduled ticks written into it.
    fn snapshot(&self, pos: ChunkPos, game_time: i64) -> Option<ChunkData> {
        let c = self.chunks.get(&pos)?;
        let mut d = c.data.clone();
        let mut bes: Vec<&BlockEntity> = c.block_entities.values().collect();
        bes.sort_by_key(|b| (b.pos.y, b.pos.z, b.pos.x));
        d.block_entities = bes.into_iter().map(|b| b.save_full()).collect();
        d.block_ticks = self.block_ticks.save_chunk(pos, game_time);
        d.fluid_ticks = self.fluid_ticks.save_chunk(pos, game_time);
        Some(d)
    }

    /// Entity records of a chunk (vanilla EntityStorage.storeEntities input).
    fn entity_records(&self, pos: ChunkPos) -> Vec<Compound> {
        self.entities.in_chunk(pos).into_iter().filter_map(|h| self.entities.get(h)).filter_map(crate::entity::persist::save).collect()
    }

    /// Write dirty chunks (or all with `all`) and every loaded chunk's entities. With `wait`,
    /// block until written (shutdown, `save-all flush`); otherwise snapshots are written in the
    /// background without stalling the tick. Returns the number of chunks scheduled.
    pub fn save_chunks(&mut self, all: bool, wait: bool, game_time: i64) -> usize {
        if self.storage.is_none() {
            return 0;
        }
        let positions: Vec<ChunkPos> = self.chunks.keys().copied().collect();
        let mut jobs = Vec::new();
        let mut entity_jobs = Vec::new();
        for pos in positions {
            let dirty = self.chunks.get(&pos).is_some_and(|c| c.dirty);
            if dirty || all {
                if let Some(d) = self.snapshot(pos, game_time) {
                    jobs.push((pos, Arc::new(d)));
                }
                if let Some(c) = self.chunks.get_mut(&pos) {
                    c.dirty = false;
                }
            }
            if self.chunks.get(&pos).is_some_and(|c| c.entities_loaded) {
                entity_jobs.push((pos, self.entity_records(pos)));
            }
        }
        let n = jobs.len();
        self.write_async(jobs);
        self.write_entities_async(entity_jobs);
        if wait {
            self.wait_for_saves();
        }
        n
    }

    /// Block until all background saves finished.
    pub fn wait_for_saves(&self) {
        while !self.pending_saves.lock().is_empty() || !self.pending_entity_saves.lock().is_empty() {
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

    /// vanilla EntityStorage.storeEntities: empty chunks clear their record once.
    fn write_entities_async(&mut self, jobs: Vec<(ChunkPos, Vec<Compound>)>) {
        let Some(storage) = self.entity_storage.clone() else { return };
        let mut work: Vec<(ChunkPos, Option<Arc<Vec<Compound>>>)> = Vec::new();
        for (pos, ents) in jobs {
            if ents.is_empty() {
                if self.empty_entity_chunks.insert(pos) {
                    work.push((pos, None));
                }
            } else {
                self.empty_entity_chunks.remove(&pos);
                work.push((pos, Some(Arc::new(ents))));
            }
        }
        if work.is_empty() {
            return;
        }
        {
            let mut pending = self.pending_entity_saves.lock();
            for (p, d) in &work {
                pending.insert(*p, d.clone());
            }
        }
        let pending = self.pending_entity_saves.clone();
        let name = self.name.clone();
        self.io_pool.spawn(move || {
            for (pos, ents) in work {
                let r = match &ents {
                    Some(list) => storage.write(pos.x, pos.z, &mc_anvil::entity_chunk(pos.x, pos.z, (**list).clone())),
                    None => storage.clear(pos.x, pos.z),
                };
                if let Err(e) = r {
                    warn!("failed to save entities of chunk {pos} in {name}: {e}");
                }
                let mut p = pending.lock();
                let same = match (p.get(&pos), &ents) {
                    (Some(Some(a)), Some(b)) => Arc::ptr_eq(a, b),
                    (Some(None), None) => true,
                    _ => false,
                };
                if same {
                    p.remove(&pos);
                }
            }
        });
    }

    /// Unload unviewed chunks: each must have been unviewed for at least `grace` ticks, and at
    /// most `cache` of them are kept (oldest unloaded first). Returns the unloaded positions.
    pub fn unload_unviewed(&mut self, tick: u64, grace: u64, keep: &HashSet<ChunkPos>, cache: usize, game_time: i64) -> Vec<ChunkPos> {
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
            return Vec::new();
        }
        idle.sort_unstable();
        let victims: Vec<ChunkPos> = idle[..idle.len() - cache].iter().map(|(_, p)| *p).collect();
        self.evict(&victims, game_time);
        victims
    }

    /// Save (if dirty) and remove the given chunks if nobody views them. Returns the removed.
    pub fn drop_unviewed(&mut self, positions: &[ChunkPos], game_time: i64) -> Vec<ChunkPos> {
        let victims: Vec<ChunkPos> =
            positions.iter().copied().filter(|p| self.chunks.get(p).is_some_and(|c| c.viewers == 0)).collect();
        self.evict(&victims, game_time);
        victims
    }

    /// Save and drop chunks with their block entities, ticks and entities (vanilla chunk
    /// unload + `PersistentEntitySectionManager` unload: entities are saved, then removed).
    fn evict(&mut self, victims: &[ChunkPos], game_time: i64) {
        let mut dirty = Vec::new();
        let mut entity_jobs = Vec::new();
        for p in victims {
            let is_dirty = self.chunks.get(p).is_some_and(|c| c.dirty);
            if is_dirty && let Some(d) = self.snapshot(*p, game_time) {
                dirty.push((*p, Arc::new(d)));
            }
            if self.chunks.get(p).is_some_and(|c| c.entities_loaded) {
                entity_jobs.push((*p, self.entity_records(*p)));
                for h in self.entities.in_chunk(*p) {
                    if let Some(e) = self.entities.remove(h) {
                        // clients that track it are told by the tracker (unloaded chunks are
                        // never viewed, so seen_by is normally empty here)
                        for (_, out) in &e.base.tracked.seen_by {
                            out.send(&mc_protocol::packets::play::RemoveEntities { ids: vec![e.base.id] });
                        }
                    }
                }
            }
            self.block_ticks.unload_chunk(*p);
            self.fluid_ticks.unload_chunk(*p);
            self.chunks.remove(p);
        }
        self.write_async(dirty);
        self.write_entities_async(entity_jobs);
    }
}

fn new_loaded(data: ChunkData, dirty: bool, unviewed_since: Option<u64>) -> LoadedChunk {
    LoadedChunk {
        data,
        dirty,
        packet: None,
        viewers: 0,
        unviewed_since,
        block_entities: HashMap::new(),
        section_changes: None,
        ticking_sections: None,
        entities_loaded: false,
    }
}

impl BlockView for Level {
    #[inline]
    fn chunk(&self, cx: i32, cz: i32) -> Option<&Chunk> {
        self.chunks.get(&ChunkPos::new(cx, cz)).map(|c| &c.data.chunk)
    }
}

/// Read an entity chunk record (vanilla EntityStorage.loadEntities). Unreadable records are an
/// error (the chunk then fails to load and nothing is overwritten).
fn load_entities(storage: Option<&RegionStorage>, pos: ChunkPos) -> Result<Vec<Compound>, String> {
    let Some(s) = storage else { return Ok(Vec::new()) };
    match s.read(pos.x, pos.z) {
        Ok(Some(rec)) => {
            if let Some(Tag::IntArray(p)) = rec.get("Position")
                && (p.len() != 2 || p[0] != pos.x || p[1] != pos.z)
            {
                warn!("entity chunk {pos} has a mismatched Position {p:?}; loading anyway");
            }
            Ok(crate::entity::persist::chunk_entities(&rec))
        }
        Ok(None) => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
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
                    return ChunkResult::Loaded(pos, Box::new(data), false, Vec::new());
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
        Vec::new(),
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
pub fn sky_light_sections(chunk: &Chunk) -> Vec<LightNibbles> {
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
pub fn encode_chunk(data: &ChunkData, block_entities: &HashMap<BlockPos, BlockEntity>, has_sky: bool) -> Vec<u8> {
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
    // Block entities: live typed ones, or (chunks not yet activated) the stored list.
    let mut infos: Vec<mc_protocol::packets::play::BlockEntityInfo> = block_entities.values().map(|b| b.chunk_info()).collect();
    if block_entities.is_empty() {
        infos = data
            .block_entities
            .iter()
            .filter_map(|c| {
                let x = c.get("x")?.as_i32()?;
                let y = c.get("y")?.as_i32()?;
                let z = c.get("z")?.as_i32()?;
                let state = data.chunk.get_block((x & 15) as u32, y, (z & 15) as u32);
                crate::block_entity::load(c, BlockPos::new(x, y, z), state).map(|b| b.chunk_info())
            })
            .collect();
    }
    infos.sort_by_key(|i| (i.y, i.packed_xz));
    let p = LevelChunkWithLight { x: chunk.pos.x, z: chunk.pos.z, heightmaps, data: sections, block_entities: infos, light };
    encode_packet(&p)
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
        let payload = encode_chunk(&data, &HashMap::new(), true);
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
            ChunkResult::Loaded(_, d, generated, _) => {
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
