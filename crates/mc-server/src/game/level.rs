//! One dimension (vanilla `ServerLevel` state + `ChunkMap`/`ServerChunkCache` storage): full
//! chunks with their block entities, scheduled ticks and entities; the chunk status pipeline
//! (`crate::chunk`, generation and loading on the worker pool); the light engine (mc-light);
//! persistence via mc-anvil (`region/` and `entities/`); cached network encoding of chunks;
//! per-section block-change batching (vanilla `ChunkHolder.changedBlocksPerSection`).
//!
//! OWNERSHIP: gameplay agent D (world pipeline). Ticking ranges come from player simulation
//! distance (vanilla `DistanceManager` PLAYER_SIMULATION tickets: entity ticking = Chebyshev
//! distance ≤ simulation distance, block ticking ≤ simulation distance + 1); loading levels
//! from `chunk::tickets`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mc_anvil::{ChunkData, RegionStorage};
use mc_data::{Block, BlockState};
use mc_light::{LevelLight, LightLayer};
use mc_nbt::{Compound, Tag};
use mc_protocol::encode_packet;
use mc_protocol::packets::play::{HeightmapData, LevelChunkWithLight, LightData};
use mc_protocol::types::BlockPos;
use mc_world::{Chunk, ChunkPos, HeightmapType};
use mc_worldgen::random::LegacyRandom;
use parking_lot::Mutex;
use tracing::warn;

use crate::block::neighbor::NeighborUpdater;
use crate::block_entity::BlockEntity;
use crate::chunk::jobs::{JobCtx, PendingEntitySaves, PendingSave, PendingSaves};
use crate::chunk::tickets::{Owner, Ticket};
use crate::chunk::{Pipeline, PosMap, PosSet, Status, WorldGen};
use crate::data::DimensionType;
use crate::entity::EntityStore;
use crate::metrics::Metrics;
use crate::physics::collide::{BlockView, BorderBox};
use crate::ticks::{FluidType, LevelTicks};

/// Chunks per region-file write batch (one data + one header fsync per batch with
/// `sync-chunk-writes`; serialization of a batch runs as one worker-pool job).
const SAVE_BATCH: usize = 128;

/// Light state of a full chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChunkLight {
    /// Loaded from disk, not yet known to the engine.
    None,
    /// `initialize_light` done, needs `light` (neighbours at `initialize_light` first).
    Initialized,
    Lit,
}

pub struct LoadedChunk {
    pub data: ChunkData,
    pub dirty: bool,
    /// Cached `level_chunk_with_light` payload (id + body), shared by every player it is sent
    /// to; cleared on any block, block entity or light change.
    pub packet: Option<Arc<Vec<u8>>>,
    /// Tick the cached packet was last used (packet cache eviction).
    pub packet_used: u64,
    /// Number of players whose tracking view contains this chunk.
    pub viewers: u32,
    /// Tick at which the chunk stopped being viewed (kept for callers; unloading uses levels).
    pub unviewed_since: Option<u64>,
    /// Typed block entities (the `data.block_entities` list is only filled when saving).
    pub block_entities: BlockEntities,
    /// vanilla ChunkHolder.changedBlocksPerSection (`(x << 8) | (z << 4) | y` local positions)
    pub section_changes: Option<Vec<Option<Vec<u16>>>>,
    /// cache of [`Level::randomly_ticking_sections`] (cleared on block changes)
    pub ticking_sections: Option<Vec<bool>>,
    /// Entities of this chunk were loaded from `entities/` (or the chunk is new).
    pub entities_loaded: bool,
    pub light: ChunkLight,
    /// vanilla ChunkHolder ticking future complete: post-processed, its 3x3 neighbourhood is
    /// full, sent to players whose view contains it.
    pub ready: bool,
    /// Tick since which no ticket reaches the chunk (level > 44).
    pub unneeded_since: Option<u64>,
    /// A player ticket needed the chunk (it may stay in the `chunk-cache-size` cache).
    pub cacheable: bool,
}

/// vanilla BlockEventData
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockEventData {
    pub pos: BlockPos,
    pub block: Block,
    pub b0: i32,
    pub b1: i32,
}

/// Typed block entities of a chunk (randomized aHash: positions come from players).
pub type BlockEntities = HashMap<BlockPos, BlockEntity, ahash::RandomState>;

/// Records that must be written with `write_replacing` (upgraded by mc-datafix).
pub type ReplaceSet = Arc<Mutex<HashSet<ChunkPos>>>;

pub struct Level {
    pub name: String,
    pub dim: DimensionType,
    pub sea_level: i32,
    pub wg: Arc<WorldGen>,
    pub generator_name: String,
    pub storage: Option<Arc<RegionStorage>>,
    /// `entities/` region storage (vanilla EntityStorage).
    pub entity_storage: Option<Arc<RegionStorage>>,
    /// Full chunks (vanilla `LevelChunk`s); gameplay sees only these.
    pub chunks: PosMap<LoadedChunk>,
    /// Some full chunk may be at `ChunkLight::Initialized` (the light step scans the full chunks
    /// only while this is set instead of every tick).
    pub(crate) full_initialized_hint: bool,
    /// The last unload pass hit its per-tick bound (more chunks wait to be unloaded).
    pub(crate) unload_backlog: bool,
    /// Chunks below `full` (`crate::chunk`).
    pub pipeline: Pipeline,
    /// vanilla `ThreadedLevelLightEngine` (mc-light; owns all light data).
    pub light: LevelLight,
    pub biomes: Arc<Vec<String>>,
    pub(crate) pool: Arc<rayon::ThreadPool>,
    /// Small pool for parallel work the tick waits for (chunk packet encoding); never queued
    /// behind generation jobs.
    tick_pool: Arc<rayon::ThreadPool>,
    /// Dedicated region-write workers (`mcrs.toml` threads.io-threads).
    io_pool: Arc<rayon::ThreadPool>,
    pub(crate) metrics: Arc<Metrics>,
    /// Snapshots being written in the background (a chunk needed again while its save is in
    /// flight is restored from here, never from possibly stale disk data).
    pub(crate) pending_saves: PendingSaves,
    pub(crate) pending_entity_saves: PendingEntitySaves,
    /// Serializes "is this still the newest snapshot?" + write, so an older snapshot can never
    /// overwrite a newer one on a second I/O thread.
    write_lock: Arc<Mutex<()>>,
    /// Orders the entity-record writes like `write_lock` does for chunks.
    entity_write_lock: Arc<Mutex<()>>,
    pub(crate) replace: ReplaceSet,
    pub(crate) replace_entities: ReplaceSet,
    /// Chunks known to have no entity record on disk (vanilla EntityStorage.emptyChunks).
    empty_entity_chunks: PosSet,
    /// Full chunks that are not `ready` yet.
    pub(crate) not_ready: PosSet,
    /// `force_area` tickets (tests, tools).
    pub forced: Vec<Ticket>,
    /// The write-protection check before saves (`SessionLock::check`); `false` = saving refused.
    pub(crate) save_allowed: Arc<std::sync::atomic::AtomicBool>,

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
    changed_set: PosSet,
    /// Chunks within simulation distance of a player (entity ticking / block ticking).
    entity_ticking: PosSet,
    /// `entity_ticking` sorted by (x, z), rebuilt when it changes (spawning and random ticks
    /// iterate it twice per tick).
    entity_ticking_sorted: Vec<ChunkPos>,
    block_ticking: PosSet,
    /// Server view distance (for entity tracking ranges).
    pub view_distance: i32,
    pub border: BorderBox,
    /// vanilla Level rain/thunder levels (0..1) and their previous values
    pub rain_level: f32,
    pub o_rain_level: f32,
    pub thunder_level: f32,
    pub o_thunder_level: f32,
    /// vanilla `ServerLevel.getPoiManager()` (agent A2: `crate::entity::poi`)
    pub poi: crate::entity::poi::PoiManager,
    /// vanilla ChunkMap.chunksToEagerlySave (insertion order, no duplicates) and
    /// nextChunkSaveTime (wall-clock ms) — see [`Level::save_chunks_eagerly`].
    eager_save: std::collections::VecDeque<ChunkPos>,
    eager_set: PosSet,
    next_save_ms: PosMap<u64>,
}

impl Level {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: String,
        dim: DimensionType,
        wg: Arc<WorldGen>,
        generator_name: String,
        storage: Option<Arc<RegionStorage>>,
        entity_storage: Option<Arc<RegionStorage>>,
        biomes: Arc<Vec<String>>,
        pool: Arc<rayon::ThreadPool>,
        tick_pool: Arc<rayon::ThreadPool>,
        io_pool: Arc<rayon::ThreadPool>,
        metrics: Arc<Metrics>,
        max_chained_neighbor_updates: i32,
        view_distance: i32,
    ) -> Self {
        let sea_level = wg.sea_level;
        // vanilla RandomSource.create() / randValue = RandomSource.create().nextInt()
        let seed: i64 = rand::random();
        let mut random = LegacyRandom::new(seed);
        let rand_value = random.next_int();
        let light = crate::light::engine_for(dim.min_y, dim.height, dim.has_skylight);
        Level {
            name,
            dim,
            sea_level,
            wg,
            generator_name,
            storage,
            entity_storage,
            chunks: PosMap::default(),
            full_initialized_hint: false,
            unload_backlog: false,
            pipeline: Pipeline::default(),
            light,
            biomes,
            pool,
            tick_pool,
            io_pool,
            metrics,
            pending_saves: Arc::new(Mutex::new(HashMap::new())),
            pending_entity_saves: Arc::new(Mutex::new(HashMap::new())),
            write_lock: Arc::new(Mutex::new(())),
            entity_write_lock: Arc::new(Mutex::new(())),
            replace: Arc::new(Mutex::new(HashSet::new())),
            replace_entities: Arc::new(Mutex::new(HashSet::new())),
            empty_entity_chunks: PosSet::default(),
            not_ready: PosSet::default(),
            forced: Vec::new(),
            save_allowed: Arc::new(std::sync::atomic::AtomicBool::new(true)),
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
            poi: Default::default(),
            sub_tick_count: 0,
            neighbors: NeighborUpdater::new(max_chained_neighbor_updates),
            changed_chunks: Vec::new(),
            changed_set: PosSet::default(),
            entity_ticking: PosSet::default(),
            entity_ticking_sorted: Vec::new(),
            block_ticking: PosSet::default(),
            view_distance,
            // vanilla WorldBorder defaults: centre 0,0, size 5.9999968E7
            border: BorderBox { min_x: -29_999_984.0, min_z: -29_999_984.0, max_x: 29_999_984.0, max_z: 29_999_984.0 },
            eager_save: std::collections::VecDeque::new(),
            eager_set: PosSet::default(),
            next_save_ms: PosMap::default(),
        }
    }

    /// vanilla LevelChunk.markUnsaved → ChunkMap.setChunkUnsaved (queue for eager saving).
    fn queue_eager_save(&mut self, cp: ChunkPos) {
        if self.eager_set.insert(cp) {
            self.eager_save.push_back(cp);
        }
    }

    /// vanilla ChunkMap.saveChunksEagerly: every tick, write up to 20 unsaved full chunks (at most
    /// 128 writes in flight), each chunk at most once per 10 s, while the tick has time left.
    /// Bounds what a crash (kill -9, power loss, OOM) loses to about 10 s of block changes,
    /// instead of everything since the last 5-minute autosave. Returns the chunks written.
    pub fn save_chunks_eagerly(&mut self, game_time: i64, now_ms: u64, have_time: &dyn Fn() -> bool) -> usize {
        if self.storage.is_none() {
            self.eager_save.clear();
            self.eager_set.clear();
            return 0;
        }
        let mut saved = 0;
        let mut jobs = Vec::new();
        // vanilla iterates the whole set; bound the scan per tick (cooldown entries rotate back)
        let scan = self.eager_save.len().min(1024);
        for _ in 0..scan {
            if saved >= 20 || self.pending_saves.lock().len() + jobs.len() >= 128 || !have_time() {
                break;
            }
            let Some(cp) = self.eager_save.pop_front() else { break };
            let dirty = self.chunks.get(&cp).is_some_and(|c| c.dirty);
            if !dirty {
                self.eager_set.remove(&cp);
                continue;
            }
            if self.next_save_ms.get(&cp).is_some_and(|&t| now_ms < t) {
                self.eager_save.push_back(cp);
                continue;
            }
            if let Some(d) = self.snapshot(cp, game_time) {
                jobs.push((cp, PendingSave::Data(Arc::new(d))));
            }
            if let Some(c) = self.chunks.get_mut(&cp) {
                c.dirty = false;
            }
            self.eager_set.remove(&cp);
            self.next_save_ms.insert(cp, now_ms + 10_000);
            saved += 1;
        }
        if self.next_save_ms.len() > 4 * self.chunks.len().max(1024) {
            let chunks = &self.chunks;
            self.next_save_ms.retain(|p, _| chunks.contains_key(p));
        }
        self.write_async(jobs);
        saved
    }

    pub(crate) fn job_ctx(&self) -> JobCtx {
        JobCtx {
            wg: self.wg.clone(),
            storage: self.storage.clone(),
            entity_storage: self.entity_storage.clone(),
            pending_saves: self.pending_saves.clone(),
            pending_entity_saves: self.pending_entity_saves.clone(),
            biome_names: self.biomes.clone(),
        }
    }

    /// A full chunk is loaded (vanilla `getChunkNow != null`).
    pub fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    /// Ready to be sent / ticking-ready (vanilla ticking future complete).
    pub fn is_sendable(&self, pos: ChunkPos) -> bool {
        self.chunks.get(&pos).is_some_and(|c| c.ready)
    }

    pub fn max_y(&self) -> i32 {
        self.dim.min_y + self.dim.height as i32 - 1
    }

    pub fn border_box(&self) -> BorderBox {
        self.border
    }

    /// Keep the square `[x0, x1] x [z0, z1]` at `full` (a forced ticket, vanilla `FORCED`-like
    /// at level 33). Replaces an earlier area with the same `id`.
    pub fn force_area(&mut self, id: u32, x0: i32, z0: i32, x1: i32, z1: i32) {
        self.forced.retain(|t| t.owner != Owner::Forced(id));
        let seq = self.pipeline.tickets.next_seq();
        self.forced.push(Ticket { owner: Owner::Forced(id), seq, band: 0, level: crate::chunk::level::FULL, x0, z0, x1, z1 });
    }
    pub fn unforce_area(&mut self, id: u32) {
        self.forced.retain(|t| t.owner != Owner::Forced(id));
    }

    /// Generation / load work still waiting for a ticket.
    pub fn in_flight(&self) -> usize {
        self.pipeline.in_progress()
    }

    /// Turn the stored block entities and scheduled ticks of a newly loaded chunk into live
    /// state (vanilla `LevelChunk` post-load + `LevelTicks.addContainer`; generated chunks:
    /// `LevelChunk.promotePendingBlockEntity`, `DUMMY` placeholders are created from the state).
    pub fn activate_chunk(&mut self, pos: ChunkPos, game_time: i64) {
        let Some(c) = self.chunks.get_mut(&pos) else { return };
        if !c.block_entities.is_empty() {
            return; // already active (restored from a pending save)
        }
        let raw = std::mem::take(&mut c.data.block_entities);
        for be in raw {
            let (Some(x), Some(y), Some(z)) =
                (be.get("x").and_then(|v| v.as_i32()), be.get("y").and_then(|v| v.as_i32()), be.get("z").and_then(|v| v.as_i32()))
            else {
                continue;
            };
            let bp = BlockPos::new(x, y, z);
            if (x >> 4, z >> 4) != (pos.x, pos.z) {
                warn!("block entity at {bp:?} is outside chunk {pos}; dropped");
                continue;
            }
            let state = c.data.chunk.get_block((x & 15) as u32, y, (z & 15) as u32);
            let made = if be.get("id").and_then(|v| v.as_str()) == Some("DUMMY") {
                // vanilla promotePendingBlockEntity: newBlockEntity from the state, if any
                let b = crate::block_entity::create_for_state(state, bp);
                if b.is_none() {
                    warn!(
                        "Tried to load a DUMMY block entity @ {bp:?} but found not block entity block {} at location",
                        state.block().name()
                    );
                }
                b
            } else {
                crate::block_entity::load(&be, bp, state)
            };
            if let Some(b) = made {
                c.block_entities.insert(bp, b);
            }
        }
        let bt = std::mem::take(&mut c.data.block_ticks);
        let ft = std::mem::take(&mut c.data.fluid_ticks);
        self.block_ticks.load_chunk(pos, &bt, game_time);
        self.fluid_ticks.load_chunk(pos, &ft, game_time);
    }

    // ---- blocks ------------------------------------------------------------------------

    pub fn get_block(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let c = self.chunks.get(&ChunkPos::new(x >> 4, z >> 4))?;
        if y < self.dim.min_y || y >= self.dim.min_y + self.dim.height as i32 {
            return Some(BlockState::AIR);
        }
        Some(c.data.chunk.get_block((x & 15) as u32, y, (z & 15) as u32))
    }

    /// Sky light at a position (vanilla `getBrightness(LightLayer.SKY, pos)`, mc-light).
    /// Unloaded chunks read 0 like vanilla's empty light storage outside loaded sections; no-sky
    /// dimensions 0.
    pub fn approx_sky_light(&self, pos: BlockPos) -> i32 {
        if !self.dim.has_skylight || !self.chunks.contains_key(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) {
            return 0;
        }
        self.light.light_value(LightLayer::Sky, pos.x, pos.y, pos.z) as i32
    }

    /// vanilla `Level.getBrightness(layer, pos)`.
    pub fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        self.light.light_value(layer, pos.x, pos.y, pos.z) as i32
    }

    /// vanilla `BlockAndLightGetter.canSeeSky` (sky light 15 at the position).
    pub fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.brightness(LightLayer::Sky, pos) >= 15
    }

    /// vanilla `Level.getRawBrightness(pos, skyDarken)` (`max(sky - skyDarken, block)`).
    pub fn raw_brightness(&self, pos: BlockPos, sky_darken: i32) -> i32 {
        self.light.raw_brightness(pos.x, pos.y, pos.z, sky_darken)
    }

    pub fn section_is_empty(&self, pos: BlockPos) -> bool {
        let Some(c) = self.chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { return true };
        let i = (pos.y - self.dim.min_y) >> 4;
        c.data.chunk.sections.get(i as usize).is_none_or(|s| s.has_only_air())
    }

    /// Store a block without side effects: heightmaps (vanilla `Heightmap.update`), the light
    /// engine (vanilla `LevelChunk.setBlockState` → `checkBlock` / section status), packet cache
    /// invalidation. Returns the previous state, or `None` if the chunk is not loaded / y out of
    /// range. Light becomes visible after the per-tick `run_updates`.
    pub fn raw_set_block(&mut self, pos: BlockPos, s: BlockState) -> Option<BlockState> {
        if pos.y < self.dim.min_y || pos.y >= self.dim.min_y + self.dim.height as i32 {
            return None;
        }
        let preds = self.wg.noise.as_ref().map(|g| &g.core.terrain.motion);
        let c = self.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?;
        let (lx, lz) = ((pos.x & 15) as u32, (pos.z & 15) as u32);
        let si = ((pos.y - self.dim.min_y) >> 4) as usize;
        let section_was_empty = c.data.chunk.sections.get(si).is_none_or(|s| s.has_only_air());
        let old = c.data.chunk.set_block(lx, pos.y, lz, s);
        if old != s {
            c.dirty = true;
            c.packet = None;
            c.ticking_sections = None;
            update_heightmaps(&mut c.data.chunk, lx, pos.y, lz, s, preds);
            if c.light != ChunkLight::None {
                self.light.block_changed(&c.data.chunk, pos.x, pos.y, pos.z, old, s, section_was_empty);
            }
            self.queue_eager_save(ChunkPos::new(pos.x >> 4, pos.z >> 4));
        }
        Some(old)
    }

    pub fn mark_dirty(&mut self, cp: ChunkPos) {
        if let Some(c) = self.chunks.get_mut(&cp) {
            c.dirty = true;
            c.packet = None;
            self.queue_eager_save(cp);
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
            self.queue_eager_save(cp);
        }
    }
    pub fn remove_block_entity(&mut self, pos: BlockPos) -> Option<BlockEntity> {
        let c = self.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?;
        let r = c.block_entities.remove(&pos);
        if r.is_some() {
            c.dirty = true;
            c.packet = None;
            self.queue_eager_save(ChunkPos::new(pos.x >> 4, pos.z >> 4));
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
            && c.data.chunk.get_block((be.pos.x & 15) as u32, be.pos.y, (be.pos.z & 15) as u32).block() == be.state.block()
        {
            // A block entity that changed its own block state while taken out (furnace `lit`,
            // brewing stand bottles) got a fresh one of the same type from `ensure_for_state`;
            // vanilla keeps the original object, so the ticked one replaces it (agent C fix).
            match c.block_entities.get(&be.pos) {
                None => {
                    c.block_entities.insert(be.pos, be);
                }
                Some(fresh) if fresh.kind == be.kind => {
                    let mut be = be;
                    be.state = fresh.state;
                    c.block_entities.insert(be.pos, be);
                }
                Some(_) => {}
            }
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
    /// propagated by Chebyshev distance). Only ticking-ready chunks tick (vanilla: the chunk's
    /// holder must be at least block/entity ticking).
    pub fn update_ticking(&mut self, player_chunks: &[ChunkPos], simulation_distance: i32) {
        let before = std::mem::take(&mut self.entity_ticking);
        self.block_ticking.clear();
        let r = simulation_distance + 1;
        for c in player_chunks {
            for x in c.x - r..=c.x + r {
                for z in c.z - r..=c.z + r {
                    let cp = ChunkPos::new(x, z);
                    if !self.chunks.get(&cp).is_some_and(|c| c.ready) {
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
        // scheduled ticks parked in chunks that could not tick are re-checked when this changes
        if self.entity_ticking != before {
            self.block_ticks.unpark_all();
            self.fluid_ticks.unpark_all();
            let mut v: Vec<ChunkPos> = self.entity_ticking.iter().copied().collect();
            v.sort_by_key(|c| (c.x, c.z));
            self.entity_ticking_sorted = v;
        }
    }
    /// The entity-ticking chunk set (vanilla `isPositionTickingWithEntitiesLoaded`).
    pub fn entity_ticking_set(&self) -> &PosSet {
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
        self.entity_ticking_sorted.clone()
    }

    // ---- network encoding --------------------------------------------------------------

    /// `level_chunk_with_light` payload for a loaded chunk (cached, shared by all players).
    pub fn chunk_packet(&mut self, pos: ChunkPos, tick: u64) -> Option<Arc<Vec<u8>>> {
        if !self.chunks.contains_key(&pos) {
            return None;
        }
        let light = crate::light::packet_light(self.light.packet_data(pos, None, None));
        let c = self.chunks.get_mut(&pos)?;
        if c.packet.is_none() {
            let mut bytes = encode_chunk(&c.data, &c.block_entities, light);
            bytes.shrink_to_fit();
            c.packet = Some(Arc::new(bytes));
        }
        c.packet_used = tick;
        c.packet.clone()
    }

    /// Encode the chunks among `wanted` without a cached packet in parallel.
    pub fn encode_missing(&mut self, wanted: &[ChunkPos]) {
        let todo: Vec<ChunkPos> = wanted
            .iter()
            .copied()
            .filter(|p| self.chunks.get(p).is_some_and(|c| c.packet.is_none()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if todo.len() <= 1 {
            return;
        }
        // light data is read on this thread (the engine is not Sync), blocks in parallel
        let lights: Vec<(ChunkPos, LightData)> =
            todo.iter().map(|p| (*p, crate::light::packet_light(self.light.packet_data(*p, None, None)))).collect();
        let chunks = &self.chunks;
        // the tick waits for this: run it on the tick pool, not behind queued generation jobs
        // (that cost 140-320 ms ticks with walking players)
        let encoded: Vec<(ChunkPos, Vec<u8>)> = self.tick_pool.install(|| {
            use rayon::prelude::*;
            lights.into_par_iter().filter_map(|(p, l)| chunks.get(&p).map(|c| (p, encode_chunk(&c.data, &c.block_entities, l)))).collect()
        });
        for (p, mut bytes) in encoded {
            if let Some(c) = self.chunks.get_mut(&p) {
                // the cache budget counts lengths: spare capacity would be held uncounted
                bytes.shrink_to_fit();
                c.packet = Some(Arc::new(bytes));
            }
        }
    }

    /// Bound the shared packet cache: drop the least recently used payloads beyond `budget`
    /// bytes (they are rebuilt on demand).
    pub fn trim_packet_cache(&mut self, budget: usize) {
        let total: usize = self.chunks.values().filter_map(|c| c.packet.as_ref()).map(|p| p.len()).sum();
        if total <= budget {
            return;
        }
        let mut v: Vec<(u64, ChunkPos, usize)> =
            self.chunks.iter().filter_map(|(p, c)| c.packet.as_ref().map(|b| (c.packet_used, *p, b.len()))).collect();
        v.sort_unstable();
        let mut over = total - budget;
        for (_, p, n) in v {
            if over == 0 {
                break;
            }
            if let Some(c) = self.chunks.get_mut(&p) {
                c.packet = None;
            }
            over = over.saturating_sub(n);
        }
    }

    // ---- saving --------------------------------------------------------------------------

    /// The `structures` compound to save for `pos` (the structure manager's copy when it is
    /// authoritative, otherwise whatever the record had).
    /// The structure manager's copy of `pos` is authoritative: the I/O job writes it (the memo
    /// is not pruned while a save is pending).
    pub(crate) fn wants_structures(&self, pos: ChunkPos) -> bool {
        self.wg.structures.is_some() && self.pipeline.starts_checked.contains(&pos)
    }

    /// Records without structure data get vanilla's empty `structures` compound (what vanilla
    /// writes when `generate-structures=false` or nothing is near).
    fn ensure_structures_key(raw: &mut Compound) {
        if !raw.contains_key("structures") {
            let mut c = Compound::new();
            c.insert("References".into(), Tag::Compound(Compound::new()));
            c.insert("starts".into(), Tag::Compound(Compound::new()));
            raw.insert("structures".into(), Tag::Compound(c));
        }
    }

    /// Snapshot of a full chunk for saving: block entities, scheduled ticks, light, structures.
    fn snapshot(&self, pos: ChunkPos, game_time: i64) -> Option<ChunkData> {
        let c = self.chunks.get(&pos)?;
        Some(self.snapshot_of(pos, c.data.clone(), &c.block_entities, c.light, game_time))
    }

    /// [`Level::snapshot`] from the chunk's data (moved out when the chunk is unloaded).
    fn snapshot_of(&self, pos: ChunkPos, mut d: ChunkData, block_entities: &BlockEntities, light: ChunkLight, game_time: i64) -> ChunkData {
        let mut bes: Vec<&BlockEntity> = block_entities.values().collect();
        bes.sort_by_key(|b| (b.pos.y, b.pos.z, b.pos.x));
        if !block_entities.is_empty() || d.block_entities.is_empty() {
            d.block_entities = bes.into_iter().map(|b| b.save_full()).collect();
        }
        d.block_ticks = self.block_ticks.save_chunk(pos, game_time);
        d.fluid_ticks = self.fluid_ticks.save_chunk(pos, game_time);
        if light != ChunkLight::None {
            crate::light::apply_saved_light(&mut d, self.light.saved_sections(pos), light == ChunkLight::Lit);
        }
        if !self.wants_structures(pos) {
            Self::ensure_structures_key(&mut d.raw_extra);
        }
        d.chunk.last_update = game_time;
        d
    }

    /// Snapshot of a pipeline chunk (proto or lit) for saving.
    pub(crate) fn entry_snapshot(&self, pos: ChunkPos, game_time: i64) -> Option<PendingSave> {
        let e = self.pipeline.entries.get(&pos)?;
        if let Some(g) = &e.proto {
            let mut g = (**g).clone();
            g.proto.expand();
            if !self.wants_structures(pos) {
                Self::ensure_structures_key(&mut g.extra);
            }
            g.extra.insert("LastUpdate".into(), Tag::Long(game_time));
            return Some(PendingSave::Proto(Arc::new(g)));
        }
        let d = e.lit.as_ref()?;
        let mut d = (**d).clone();
        let lit = e.status >= Status::Light;
        if e.status >= Status::InitLight {
            crate::light::apply_saved_light(&mut d, self.light.saved_sections(pos), lit);
            d.chunk.status = if lit { mc_world::ChunkStatus::Light } else { mc_world::ChunkStatus::InitializeLight };
        }
        if !self.wants_structures(pos) {
            Self::ensure_structures_key(&mut d.raw_extra);
        }
        d.chunk.last_update = game_time;
        Some(PendingSave::Data(Arc::new(d)))
    }

    /// [`Self::entry_snapshot`] of an entry that was removed from the pipeline: moves the chunk
    /// instead of copying it (eviction).
    pub(crate) fn entry_into_save(&self, pos: ChunkPos, e: crate::chunk::Entry, game_time: i64) -> Option<PendingSave> {
        if let Some(g) = e.proto {
            let mut g = *g;
            g.proto.expand();
            if !self.wants_structures(pos) {
                Self::ensure_structures_key(&mut g.extra);
            }
            g.extra.insert("LastUpdate".into(), Tag::Long(game_time));
            return Some(PendingSave::Proto(Arc::new(g)));
        }
        let mut d = *e.lit?;
        let lit = e.status >= Status::Light;
        if e.status >= Status::InitLight {
            crate::light::apply_saved_light(&mut d, self.light.saved_sections(pos), lit);
            d.chunk.status = if lit { mc_world::ChunkStatus::Light } else { mc_world::ChunkStatus::InitializeLight };
        }
        if !self.wants_structures(pos) {
            Self::ensure_structures_key(&mut d.raw_extra);
        }
        d.chunk.last_update = game_time;
        Some(PendingSave::Data(Arc::new(d)))
    }

    /// Entity records of a chunk (vanilla EntityStorage.storeEntities input).
    fn entity_records(&self, pos: ChunkPos) -> Vec<Compound> {
        self.entities.in_chunk(pos).into_iter().filter_map(|h| self.entities.get(h)).filter_map(crate::entity::persist::save).collect()
    }

    /// Write dirty chunks (or all with `all`), dirty pipeline chunks and every loaded chunk's
    /// entities. With `wait`, block until written and fsynced (shutdown, `save-all flush`);
    /// otherwise snapshots are written in the background. Returns the number of chunks
    /// scheduled.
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
                    jobs.push((pos, PendingSave::Data(Arc::new(d))));
                }
                if let Some(c) = self.chunks.get_mut(&pos) {
                    c.dirty = false;
                }
            }
            if self.chunks.get(&pos).is_some_and(|c| c.entities_loaded) {
                entity_jobs.push((pos, self.entity_records(pos)));
            }
        }
        // vanilla saveAllChunks also writes proto chunks
        let protos: Vec<ChunkPos> = self
            .pipeline
            .entries
            .iter()
            .filter(|(_, e)| e.dirty && matches!(e.status, Status::Terrain | Status::Features | Status::InitLight | Status::Light))
            .filter(|(_, e)| e.proto.is_some() || e.lit.is_some())
            .map(|(p, _)| *p)
            .collect();
        for p in protos {
            if let Some(s) = self.entry_snapshot(p, game_time) {
                jobs.push((p, s));
                if let Some(e) = self.pipeline.entries.get_mut(&p) {
                    e.dirty = false;
                }
            }
        }
        let n = jobs.len();
        self.write_async(jobs);
        self.write_entities_async(entity_jobs);
        if wait {
            self.wait_for_saves();
            for s in [&self.storage, &self.entity_storage].into_iter().flatten() {
                if let Err(e) = s.flush_all() {
                    tracing::error!("failed to flush region files of {}: {e}", self.name);
                }
            }
        }
        n
    }

    /// Block until all background saves finished.
    pub fn wait_for_saves(&self) {
        while !self.pending_saves.lock().is_empty() || !self.pending_entity_saves.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// vanilla `RegionFileStorage.close` for both storages (shutdown).
    pub fn close_storage(&self) {
        self.wait_for_saves();
        for s in [&self.storage, &self.entity_storage].into_iter().flatten() {
            if let Err(e) = s.close_all() {
                tracing::error!("failed to close region files of {}: {e}", self.name);
            }
        }
    }

    pub(crate) fn write_async(&self, jobs: Vec<(ChunkPos, PendingSave)>) {
        let Some(storage) = self.storage.clone() else { return };
        if jobs.is_empty() {
            return;
        }
        let mut jobs: Vec<(ChunkPos, PendingSave, bool)> = jobs.into_iter().map(|(p, j)| (p, j, self.wants_structures(p))).collect();
        if !self.save_allowed.load(std::sync::atomic::Ordering::Relaxed) {
            warn!("not saving {} chunks of {}: the world's session lock is no longer held", jobs.len(), self.name);
            return;
        }
        {
            let mut pending = self.pending_saves.lock();
            for (p, d, _) in &jobs {
                pending.insert(*p, d.clone());
            }
        }
        // region by region: a batch then costs one data + one header fsync (`RegionStorage::
        // write_batch`) instead of two per chunk
        jobs.sort_unstable_by_key(|(p, _, _)| (p.x >> 5, p.z >> 5, p.z, p.x));
        let pending = self.pending_saves.clone();
        let biomes = self.biomes.clone();
        let wg = self.wg.clone();
        let name = self.name.clone();
        let lock = self.write_lock.clone();
        let replace = self.replace.clone();
        let mut rest = jobs.as_slice();
        while !rest.is_empty() {
            let region = (rest[0].0.x >> 5, rest[0].0.z >> 5);
            let n = rest.iter().take(SAVE_BATCH).take_while(|(p, _, _)| (p.x >> 5, p.z >> 5) == region).count();
            let (batch, tail) = rest.split_at(n);
            rest = tail;
            let batch = batch.to_vec();
            let (storage, pending, biomes, wg, name, lock, replace) =
                (storage.clone(), pending.clone(), biomes.clone(), wg.clone(), name.clone(), lock.clone(), replace.clone());
            let io_pool = self.io_pool.clone();
            // serialization + compression on the worker pool (CPU), the region write on the I/O pool
            self.pool.spawn(move || {
                let prepared: Vec<(ChunkPos, PendingSave, mc_anvil::Result<Vec<u8>>)> = batch
                    .into_iter()
                    .map(|(pos, snap, structures)| {
                        let nbt = match &snap {
                            PendingSave::Data(d) => d.to_nbt(biomes.as_ref()),
                            PendingSave::Proto(g) => match &wg.biomes {
                                Some(b) => crate::chunk::proto_io::gen_to_data(g, b).to_nbt(biomes.as_ref()),
                                None => Err(mc_anvil::Error::Invalid("proto chunk without a biome map".into())),
                            },
                        };
                        // the structure manager's `structures` (serialized here, not on the tick)
                        let nbt = nbt.map(|mut n| {
                            if structures && let Some(m) = &wg.structures {
                                let s = {
                                    let _s = wg.structure_lock.lock();
                                    m.chunk_structures_nbt(pos)
                                };
                                n.insert("structures".into(), Tag::Compound(s));
                            }
                            n
                        });
                        let body = nbt.and_then(|n| storage.prepare(&n));
                        (pos, snap, body)
                    })
                    .collect();
                io_pool.spawn(move || {
                    let _g = lock.lock();
                    let mut ops = Vec::with_capacity(prepared.len());
                    let mut meta = Vec::with_capacity(prepared.len());
                    for (pos, snap, body) in prepared {
                        // only the newest snapshot of a chunk is written
                        if !pending.lock().get(&pos).is_some_and(|d| same_snapshot(d, &snap)) {
                            continue;
                        }
                        match body {
                            Ok(body) => {
                                let replacing = replace.lock().remove(&pos);
                                ops.push(mc_anvil::BatchOp { x: pos.x, z: pos.z, body: Some(body), replacing });
                                meta.push((pos, snap, replacing));
                            }
                            Err(e) => {
                                warn!("failed to serialize chunk {pos} in {name}: {e}");
                                let mut p = pending.lock();
                                if p.get(&pos).is_some_and(|d| same_snapshot(d, &snap)) {
                                    p.remove(&pos);
                                }
                            }
                        }
                    }
                    let results = storage.write_batch(&ops);
                    for ((pos, snap, replacing), r) in meta.into_iter().zip(results) {
                        if let Err(e) = r {
                            warn!("failed to save chunk {pos} in {name}: {e}");
                            if replacing {
                                replace.lock().insert(pos);
                            }
                        }
                        let mut p = pending.lock();
                        if p.get(&pos).is_some_and(|d| same_snapshot(d, &snap)) {
                            p.remove(&pos);
                        }
                    }
                });
            });
        }
    }

    /// vanilla EntityStorage.storeEntities: empty chunks clear their record once.
    fn write_entities_async(&mut self, jobs: Vec<(ChunkPos, Vec<Compound>)>) {
        let Some(storage) = self.entity_storage.clone() else { return };
        if !self.save_allowed.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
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
        let lock = self.entity_write_lock.clone();
        let replace = self.replace_entities.clone();
        // region by region, one `write_batch` per region (see `write_async`)
        work.sort_unstable_by_key(|(p, _)| (p.x >> 5, p.z >> 5, p.z, p.x));
        self.io_pool.spawn(move || {
            let same = |p: &HashMap<ChunkPos, Option<Arc<Vec<Compound>>>>, pos: &ChunkPos, ents: &Option<Arc<Vec<Compound>>>| match (
                p.get(pos),
                ents,
            ) {
                (Some(Some(a)), Some(b)) => Arc::ptr_eq(a, b),
                (Some(None), None) => true,
                _ => false,
            };
            let mut rest = work.as_slice();
            while !rest.is_empty() {
                let region = (rest[0].0.x >> 5, rest[0].0.z >> 5);
                let n = rest.iter().take(SAVE_BATCH).take_while(|(p, _)| (p.x >> 5, p.z >> 5) == region).count();
                let (batch, tail) = rest.split_at(n);
                rest = tail;
                let _g = lock.lock();
                let mut ops = Vec::with_capacity(batch.len());
                let mut meta = Vec::with_capacity(batch.len());
                for (pos, ents) in batch {
                    if !same(&pending.lock(), pos, ents) {
                        continue; // a newer snapshot is pending
                    }
                    let body = match ents {
                        Some(list) => match storage.prepare(&mc_anvil::entity_chunk(pos.x, pos.z, (**list).clone())) {
                            Ok(b) => Some(b),
                            Err(e) => {
                                warn!("failed to serialize entities of chunk {pos} in {name}: {e}");
                                let mut p = pending.lock();
                                if same(&p, pos, ents) {
                                    p.remove(pos);
                                }
                                continue;
                            }
                        },
                        None => None,
                    };
                    let replacing = body.is_some() && replace.lock().remove(pos);
                    ops.push(mc_anvil::BatchOp { x: pos.x, z: pos.z, body, replacing });
                    meta.push((*pos, ents.clone(), replacing));
                }
                let results = storage.write_batch(&ops);
                for ((pos, ents, replacing), r) in meta.into_iter().zip(results) {
                    if let Err(e) = r {
                        warn!("failed to save entities of chunk {pos} in {name}: {e}");
                        if replacing {
                            replace.lock().insert(pos);
                        }
                    }
                    let mut p = pending.lock();
                    if same(&p, &pos, &ents) {
                        p.remove(&pos);
                    }
                }
            }
        });
    }

    /// Unload full chunks no ticket reaches any more: each must have been unneeded for at least
    /// `grace` ticks; at most `cache` of the chunks players needed stay (oldest unloaded first),
    /// chunks only pre-generation needed are not cached. Returns the unloaded positions.
    pub fn unload_unneeded(&mut self, tick: u64, grace: u64, cache: usize, game_time: i64, max: usize) -> Vec<ChunkPos> {
        let mut idle: Vec<(u64, ChunkPos, bool)> = self
            .chunks
            .iter()
            .filter_map(|(p, c)| c.unneeded_since.map(|t| (t, *p, c.cacheable)))
            // chunks only pre-generation needed go at once (no grace, no cache)
            .filter(|(t, _, cacheable)| !cacheable || tick >= t + grace)
            .collect();
        idle.sort_unstable_by_key(|(t, p, _)| (*t, p.x, p.z));
        let cached = idle.iter().filter(|(_, _, c)| *c).count();
        let mut drop_cached = cached.saturating_sub(cache);
        let mut victims = Vec::new();
        for (_, p, cacheable) in idle {
            if !cacheable {
                victims.push(p);
            } else if drop_cached > 0 {
                drop_cached -= 1;
                victims.push(p);
            } else if let Some(c) = self.chunks.get_mut(&p) {
                // cached chunks do not need their encoded packets
                c.packet = None;
            }
        }
        victims.truncate(max);
        self.evict(&victims, game_time);
        victims
    }

    /// Save (if dirty) and drop full chunks with their block entities, ticks, entities and light
    /// (vanilla chunk unload + `PersistentEntitySectionManager` unload + light
    /// `updateChunkStatus`).
    pub(crate) fn evict(&mut self, victims: &[ChunkPos], game_time: i64) {
        crate::entity::poi::on_chunks_unloaded(self, victims); // agent A2 hook
        let mut dirty = Vec::new();
        let mut entity_jobs = Vec::new();
        let (mut t_ent, mut t_snap, mut t_light) = (std::time::Duration::ZERO, std::time::Duration::ZERO, std::time::Duration::ZERO);
        for p in victims {
            let t0 = std::time::Instant::now();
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
            let t1 = std::time::Instant::now();
            t_ent += t1 - t0;
            if let Some(c) = self.chunks.remove(p) {
                if c.dirty {
                    let d = self.snapshot_of(*p, c.data, &c.block_entities, c.light, game_time);
                    dirty.push((*p, PendingSave::Data(Arc::new(d))));
                }
                let t2 = std::time::Instant::now();
                t_snap += t2 - t1;
                if c.light != ChunkLight::None {
                    self.light.unload_chunk(*p);
                }
                t_light += t2.elapsed();
            }
            self.block_ticks.unload_chunk(*p);
            self.fluid_ticks.unload_chunk(*p);
            self.not_ready.remove(p);
        }
        if t_ent + t_snap + t_light > std::time::Duration::from_millis(20) {
            tracing::debug!("evict {} chunks: entities {:?}, snapshots {:?}, light {:?}", victims.len(), t_ent, t_snap, t_light);
        }
        self.write_async(dirty);
        self.write_entities_async(entity_jobs);
    }

    /// Insert a full chunk (generated or loaded).
    pub(crate) fn insert_full(&mut self, pos: ChunkPos, data: ChunkData, dirty: bool, light: ChunkLight, tick: u64) {
        if light == ChunkLight::Initialized {
            self.full_initialized_hint = true;
        }
        self.chunks.insert(
            pos,
            LoadedChunk {
                data,
                dirty,
                packet: None,
                packet_used: tick,
                viewers: 0,
                unviewed_since: Some(tick),
                block_entities: BlockEntities::default(),
                section_changes: None,
                ticking_sections: None,
                entities_loaded: false,
                light,
                ready: false,
                unneeded_since: None,
                cacheable: false,
            },
        );
        self.not_ready.insert(pos);
        if dirty {
            // vanilla setUnsavedListener: a promoted chunk with unsaved changes is queued at once
            self.queue_eager_save(pos);
        }
    }
}

fn same_snapshot(a: &PendingSave, b: &PendingSave) -> bool {
    match (a, b) {
        (PendingSave::Data(x), PendingSave::Data(y)) => Arc::ptr_eq(x, y),
        (PendingSave::Proto(x), PendingSave::Proto(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

impl BlockView for Level {
    #[inline]
    fn chunk(&self, cx: i32, cz: i32) -> Option<&Chunk> {
        self.chunks.get(&ChunkPos::new(cx, cz)).map(|c| &c.data.chunk)
    }
}

/// vanilla `Heightmap.Types` predicates; the data-driven `blocks_motion_in_heightmap*` tags of
/// the generator when there is one (exactly what worldgen uses), else the physical approximation.
fn heightmap_opaque(t: HeightmapType, s: BlockState, preds: Option<&mc_worldgen::proto::HmPreds>) -> bool {
    use mc_worldgen::proto::Hm;
    if let Some(p) = preds {
        let hm = match t {
            HeightmapType::WorldSurfaceWg => Hm::WorldSurfaceWg,
            HeightmapType::WorldSurface => Hm::WorldSurface,
            HeightmapType::OceanFloorWg => Hm::OceanFloorWg,
            HeightmapType::OceanFloor => Hm::OceanFloor,
            HeightmapType::MotionBlocking => Hm::MotionBlocking,
            HeightmapType::MotionBlockingNoLeaves => Hm::MotionBlockingNoLeaves,
        };
        return p.opaque(hm, s);
    }
    let blocks_motion = {
        let n = s.block().name();
        n != "minecraft:cobweb" && n != "minecraft:bamboo_sapling" && s.physical().solid
    };
    match t {
        HeightmapType::WorldSurface | HeightmapType::WorldSurfaceWg => !s.is_air(),
        HeightmapType::OceanFloor | HeightmapType::OceanFloorWg => blocks_motion,
        HeightmapType::MotionBlocking => blocks_motion || s.has_fluid(),
        HeightmapType::MotionBlockingNoLeaves => (blocks_motion || s.has_fluid()) && !s.block().name().ends_with("_leaves"),
    }
}

/// vanilla `Heightmap.update` for every heightmap the chunk has.
fn update_heightmaps(chunk: &mut Chunk, x: u32, y: i32, z: u32, s: BlockState, preds: Option<&mc_worldgen::proto::HmPreds>) {
    let min_y = chunk.min_y;
    let kinds: Vec<HeightmapType> = chunk.heightmaps.iter().map(|h| h.kind).collect();
    for t in kinds {
        let first = min_y + chunk.heightmap(t).map_or(0, |h| h.get_relative(x as usize, z as usize) as i32);
        if y <= first - 2 {
            continue;
        }
        let new = if heightmap_opaque(t, s, preds) {
            if y >= first { Some(y + 1) } else { None }
        } else if first - 1 == y {
            let mut found = min_y;
            for yy in (min_y..y).rev() {
                if heightmap_opaque(t, chunk.get_block(x, yy, z), preds) {
                    found = yy + 1;
                    break;
                }
            }
            Some(found)
        } else {
            None
        };
        if let Some(h) = new {
            chunk.heightmap_mut(t).set_relative(x as usize, z as usize, (h - min_y) as u16);
        }
    }
}

/// vanilla: ClientboundLevelChunkWithLightPacket(LevelChunk, LightEngine, null, null)
pub fn encode_chunk(data: &ChunkData, block_entities: &BlockEntities, light: LightData) -> Vec<u8> {
    let chunk = &data.chunk;
    let height = chunk.height();
    let mut sections = Vec::with_capacity(chunk.sections.len() * 64);
    for s in &chunk.sections {
        s.write_network(&mut sections);
    }
    // vanilla ClientboundLevelChunkPacketData: heightmaps with `sendToClient` (WORLD_SURFACE,
    // MOTION_BLOCKING, MOTION_BLOCKING_NO_LEAVES)
    let heightmaps = [HeightmapType::WorldSurface, HeightmapType::MotionBlocking, HeightmapType::MotionBlockingNoLeaves]
        .into_iter()
        .filter_map(|t| chunk.heightmap(t).map(|h| HeightmapData { kind: t.network_id(), data: h.to_longs(height) }))
        .collect();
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

/// Recompute section counters and the client heightmaps of a chunk built outside the
/// generator (tests, flat chunks without heightmaps).
pub fn finalize_chunk(chunk: &mut Chunk) {
    for s in &mut chunk.sections {
        s.recount();
    }
    for t in [HeightmapType::WorldSurface, HeightmapType::MotionBlocking, HeightmapType::MotionBlockingNoLeaves, HeightmapType::OceanFloor]
    {
        chunk.recompute_heightmap(t, |s| heightmap_opaque(t, s, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_nbt::List;
    use mc_worldgen::ChunkGenerator;

    #[test]
    fn flat_chunk_encodes_and_decodes_with_engine_light() {
        let generator = mc_worldgen::flat::FlatGenerator::classic(0);
        let mut chunk = generator.generate(ChunkPos::new(0, 0));
        finalize_chunk(&mut chunk);
        let mut light = LevelLight::new(-64, 384, true);
        let mut map = HashMap::new();
        for x in -1..=1 {
            for z in -1..=1 {
                let mut c = generator.generate(ChunkPos::new(x, z));
                finalize_chunk(&mut c);
                map.insert(ChunkPos::new(x, z), c);
            }
        }
        let list: Vec<(&Chunk, bool)> = map.values().map(|c| (c, false)).collect();
        light.initialize_light(&list, &map);
        light.light_chunks(&[(ChunkPos::new(0, 0), false)], &map);
        let data =
            ChunkData { chunk, block_entities: Vec::new(), block_ticks: List::Empty, fluid_ticks: List::Empty, raw_extra: Compound::new() };
        let payload =
            encode_chunk(&data, &BlockEntities::default(), crate::light::packet_light(light.packet_data(ChunkPos::new(0, 0), None, None)));
        let (id, body) = mc_protocol::packets::split_id(&payload).unwrap();
        assert_eq!(id, mc_data::packets::play::clientbound::LEVEL_CHUNK_WITH_LIGHT);
        let p: LevelChunkWithLight = mc_protocol::packets::decode_body(body).unwrap();
        assert_eq!(p.heightmaps.len(), 3);
        // vanilla flat: sky layers for the bottom section and the one above, the boundary below
        // the world empty (same masks the official server sends, tests/vanilla_diff.rs)
        assert_eq!(p.light.sky_updates.len(), 2);
        assert!(p.light.empty_sky_y_mask.get(0));
        // Grass at y=-61 → WORLD_SURFACE height = -60 - (-64) = 4
        assert_eq!(data.chunk.heightmap(HeightmapType::WorldSurface).unwrap().get_relative(0, 0), 4);
    }

    #[test]
    fn saved_light_round_trips_through_the_record() {
        let generator = mc_worldgen::flat::FlatGenerator::classic(0);
        let mut map = HashMap::new();
        for x in -1..=1 {
            for z in -1..=1 {
                let mut c = generator.generate(ChunkPos::new(x, z));
                finalize_chunk(&mut c);
                map.insert(ChunkPos::new(x, z), c);
            }
        }
        let mut light = LevelLight::new(-64, 384, true);
        let list: Vec<(&Chunk, bool)> = map.values().map(|c| (c, false)).collect();
        light.initialize_light(&list, &map);
        light.light_chunks(&[(ChunkPos::new(0, 0), false)], &map);
        let pos = ChunkPos::new(0, 0);
        let mut chunk = map[&pos].clone();
        chunk.status = mc_world::ChunkStatus::Full;
        let mut data =
            ChunkData { chunk, block_entities: Vec::new(), block_ticks: List::Empty, fluid_ticks: List::Empty, raw_extra: Compound::new() };
        let saved = light.saved_sections(pos);
        crate::light::apply_saved_light(&mut data, saved.clone(), true);
        let biomes: Vec<String> = vec!["minecraft:plains".into()];
        let nbt = data.to_nbt(&biomes).unwrap();
        let back = ChunkData::from_nbt(nbt, -64, 384, &biomes).unwrap();
        assert!(back.chunk.is_light_on);
        // reload into a fresh engine and compare what it would save again
        let mut l2 = LevelLight::new(-64, 384, true);
        l2.load_chunk_light(pos, crate::light::stored_light(&back));
        l2.initialize_light(&[(&back.chunk, true)], &mc_light::NoChunks);
        // same values; a reloaded engine may materialize all-zero layers the first one left
        // unmaterialized (mc-light README: semantically identical, not saved by vanilla either way)
        let again = l2.saved_sections(pos);
        for s in &saved {
            let a = again.iter().find(|a| a.y == s.y).unwrap_or_else(|| panic!("section {} kept", s.y));
            assert_eq!(a.block_light, s.block_light, "block light of section {}", s.y);
            assert_eq!(a.sky_light, s.sky_light, "sky light of section {}", s.y);
        }
        for a in again.iter().filter(|a| !saved.iter().any(|s| s.y == a.y)) {
            assert!(a.block_light.iter().chain(a.sky_light.iter()).all(|l| l.iter().all(|&b| b == 0)), "extra section {} is all zero", a.y);
        }
    }

    #[test]
    fn heightmap_update_matches_rescan() {
        let generator = mc_worldgen::flat::FlatGenerator::classic(0);
        let mut chunk = generator.generate(ChunkPos::new(0, 0));
        finalize_chunk(&mut chunk);
        let stone = BlockState::parse("minecraft:stone").unwrap();
        for (y, s) in [(10, stone), (20, stone), (20, BlockState::AIR), (10, BlockState::AIR), (-61, BlockState::AIR)] {
            chunk.set_block(3, y, 4, s);
            update_heightmaps(&mut chunk, 3, y, 4, s, None);
            let mut fresh = chunk.clone();
            finalize_chunk(&mut fresh);
            assert_eq!(chunk.heightmaps, fresh.heightmaps, "after setting y={y}");
        }
    }
}
