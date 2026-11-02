//! The chunk status pipeline (vanilla `ChunkMap` + `DistanceManager` + `ChunkPyramid`).
//!
//! **Levels.** Tickets are rectangles with a vanilla ticket level (players: `PLAYER_LOADING`,
//! level 31 on every chunk within the server view distance; pre-generation: level 33). A chunk's
//! level is `min(ticket level + Chebyshev distance to the ticket)`; the level decides what the
//! chunk must become (vanilla `ChunkLevel`): ≤ 32 ticking (post-processed and sent to clients),
//! 33 `full`, 34 `initialize_light`, 35 `features`, 36 `terrain`, ≤ 44 structure starts known.
//! mcrs requires one ring more than vanilla before `initialize_light` (all 8 neighbours at
//! `features`): no neighbour can write into a chunk after its light sources were computed, which
//! removes vanilla's worldgen light race (crates/mc-light/README.md) and makes light depend only
//! on the final blocks.
//!
//! **Statuses.** `terrain` (structure starts/references + biomes + noise + surface + carvers +
//! Beardifier, `NoiseChunkGenerator::generate_proto`) runs on the worker pool for any number of
//! chunks at once. `features` (`decorate`, 3x3 neighbourhood, writes into all nine) follows the
//! scheduling rule of crates/mc-worldgen/README.md: chunks whose neighbourhoods overlap
//! (Chebyshev ≤ 2) never decorate concurrently, and they decorate in a fixed order — the
//! order of their *decoration keys* `(ticket sequence, band, z, x)`: a chunk waits for every
//! planned, undecorated chunk within distance 2 with a smaller key. Keys are assigned when a
//! ticket first needs a chunk decorated and never change, so the result depends only on the
//! sequence of tickets, never on thread count or timing. A pre-generation task uses one sequence
//! number and advances its ticket row by row inside 32-chunk bands, which yields exactly the
//! z-then-x order of the worldgen differential oracle for areas up to 32 chunks wide.
//! With structures, chunks whose decorations place a common structure piece (mc-worldgen
//! `StructureHooks::referenced_starts`; pieces keep state such as adjusted heights or a placed
//! spawner) follow the same rule at any distance: a chunk waits for every planned, undecorated
//! chunk with a smaller key that shares a piece (or whose pieces are not known yet and could:
//! within 8 chunks of the piece's start) and for every running decoration that shares one.
//! `initialize_light` / `light` run on the game thread (mc-light), `full` promotes the chunk
//! into the level (block entities, ticks, entities), ticking chunks get vanilla's
//! `LevelChunk.postProcessGeneration` before they are sent.
//!
//! Every position is read from disk before anything is generated there; records that cannot be
//! read or upgraded are never generated over or written (`failed`).

pub mod bonus;
mod drive;
pub mod hash;
pub mod jobs;
pub mod proto_io;
pub mod serve;
pub mod tickets;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mc_anvil::ChunkData;
use mc_nbt::Compound;
use mc_world::ChunkPos;
use mc_worldgen::{ChunkGenerator, NoiseChunkGenerator};

use proto_io::{BiomeMap, GenChunk};
pub use tickets::{Ticket, TicketSet};

/// Chunk-position maps of the pipeline and the level ([`hash::PosHasher`]: the per-tick scans
/// and block reads do ~10^5..10^6 lookups per tick).
pub type PosMap<V> = HashMap<ChunkPos, V, hash::BuildPosHasher>;
pub type PosSet = HashSet<ChunkPos, hash::BuildPosHasher>;

/// vanilla `ChunkLevel` values as used by mcrs (see the module docs).
pub mod level {
    /// vanilla PLAYER_LOADING ticket level (`ChunkLevel.byStatus(ENTITY_TICKING)`).
    pub const PLAYER: u8 = 31;
    /// ≤ this: ticking holder (post-processed, sent to clients).
    pub const TICKING: u8 = 32;
    pub const FULL: u8 = 33;
    pub const INIT_LIGHT: u8 = 34;
    /// mcrs: the extra ring that keeps decorations away from initialized chunks.
    pub const FEATURES: u8 = 35;
    pub const TERRAIN: u8 = 36;
    /// Structure starts are needed up to 8 chunks around a terrain chunk.
    pub const MAX: u8 = TERRAIN + 8;
}

/// Decoration order key: `(ticket sequence, band, z, x)`.
pub type Key = (u64, i32, i32, i32);

/// A structure piece a decoration places: `(structure, start chunk x, start chunk z, piece index
/// or -1 for the whole start)` (mc-worldgen `StructureHooks::referenced_starts`).
pub type PieceKey = (usize, i32, i32, i32);

/// What exists of a chunk that is not (yet) a full chunk of the level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// Being read from disk.
    Unknown,
    /// Nothing usable on disk: generate from `empty`.
    Missing,
    Terrain,
    Features,
    InitLight,
    Light,
    /// Unreadable / not upgradable: never generated, never written.
    Failed,
}

/// Work currently holding an entry's data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    No,
    Load,
    Terrain,
    /// Centre of a running decoration.
    Decorate,
    /// Part of the 3x3 of a running decoration.
    Held,
    Convert,
}

pub struct Entry {
    pub status: Status,
    pub busy: Busy,
    pub key: Option<Key>,
    /// Proto chunk (`terrain` / `features`) while idle.
    pub proto: Option<Box<GenChunk>>,
    /// Converted chunk (`initialize_light` / `light`).
    pub lit: Option<Box<ChunkData>>,
    /// Entity records for the `full` promotion (proto entities + `entities/` record).
    pub entities: Vec<Compound>,
    /// Changed since read from disk (save before dropping).
    pub dirty: bool,
    /// The stored record was upgraded by mc-datafix (write it with `write_replacing`).
    pub upgraded: bool,
    pub entities_upgraded: bool,
    /// Saved light (status ≥ light with `isLightOn`): `initialize_light(lighted = true)`.
    pub lighted: bool,
    /// Tick since which no ticket needs the entry (for delayed eviction).
    pub unneeded_since: Option<u64>,
    /// The structure starts within 9 chunks are known (terrain of the 3x3 and decoration may
    /// run).
    pub starts_ready: bool,
    /// Structure pieces the decoration places (sorted, deduplicated); computed once the starts
    /// window is known.
    pub pieces: Option<Box<[PieceKey]>>,
}

impl Entry {
    fn new() -> Entry {
        Entry {
            status: Status::Unknown,
            busy: Busy::No,
            key: None,
            proto: None,
            lit: None,
            entities: Vec::new(),
            dirty: false,
            upgraded: false,
            entities_upgraded: false,
            lighted: false,
            unneeded_since: None,
            starts_ready: false,
            pieces: None,
        }
    }
}

/// The structure hooks the generator calls, around mc-worldgen's `StructureManager`.
/// `references_at` and `beardifier_for` hold many structure-start mutexes at once in different
/// orders, so concurrent terrain jobs can deadlock (observed with 8 workers); both are serialized
/// here (memoized / ≈ 0.03 ms per chunk). Placement holds one start at a time and runs in
/// parallel.
pub struct LockedHooks {
    pub inner: Arc<mc_worldgen::structure::integration::StructureManager>,
    pub lock: Arc<parking_lot::Mutex<()>>,
}

impl mc_worldgen::hooks::StructureHooks for LockedHooks {
    fn create_starts(&self, chunk: &mut mc_worldgen::proto::ProtoChunk) {
        self.inner.create_starts(chunk);
    }
    fn create_references(&self, chunk: &mut mc_worldgen::proto::ProtoChunk) {
        let _g = self.lock.lock();
        self.inner.create_references(chunk);
    }
    fn beardifier(&self, pos: ChunkPos) -> Option<Arc<dyn mc_worldgen::hooks::ContextSampler>> {
        let _g = self.lock.lock();
        self.inner.beardifier(pos)
    }
    fn step_structure_count(&self, step: usize) -> usize {
        self.inner.step_structure_count(step)
    }
    fn referenced_starts(&self, chunk: ChunkPos) -> Vec<PieceKey> {
        // may compute the chunk's references (multi-lock): serialized like `create_references`
        let _g = self.lock.lock();
        self.inner.referenced_starts(chunk)
    }
    fn place_structure(
        &self,
        step: usize,
        index: usize,
        region: &mut mc_worldgen::region::WorldGenRegion,
        random: &mut mc_worldgen::random::WorldgenRandom,
        writable: mc_worldgen::bbox::BoundingBox,
    ) {
        self.inner.place_structure(step, index, region, random, writable);
    }
}

/// The structure pieces a chunk's decoration places, sorted and deduplicated (empty without
/// structures). Needs the chunk's references (computed by its terrain job or restored from its
/// record); called on the worker after terrain so the tick thread never waits for the
/// structure lock the terrain jobs hold.
pub fn decoration_pieces(wg: &WorldGen, pos: ChunkPos) -> Box<[PieceKey]> {
    let Some(m) = &wg.structures else { return Box::default() };
    let mut v = {
        let _g = wg.structure_lock.lock();
        mc_worldgen::hooks::StructureHooks::referenced_starts(&**m, pos)
    };
    v.sort_unstable();
    v.dedup();
    v.into_boxed_slice()
}

/// The generator side of a level.
pub struct WorldGen {
    pub dimension: String,
    /// `minecraft:noise` / `minecraft:flat` (mc-datafix chunk context).
    pub generator_type: String,
    pub noise: Option<NoiseChunkGenerator>,
    /// Generators that produce whole chunks (superflat): no decoration.
    pub direct: Option<Arc<dyn ChunkGenerator>>,
    pub structures: Option<Arc<mc_worldgen::structure::integration::StructureManager>>,
    /// Serializes the structure manager's multi-lock calls (see [`LockedHooks`]).
    pub structure_lock: Arc<parking_lot::Mutex<()>>,
    pub biomes: Option<BiomeMap>,
    pub min_y: i32,
    pub height: u32,
    pub sea_level: i32,
}

impl WorldGen {
    /// A noise dimension; `structures` = the manager and the lock its [`LockedHooks`] use.
    pub fn noise(
        dimension: &str,
        g: NoiseChunkGenerator,
        structures: Option<(Arc<mc_worldgen::structure::integration::StructureManager>, Arc<parking_lot::Mutex<()>>)>,
    ) -> WorldGen {
        let (structures, lock) = match structures {
            Some((m, l)) => (Some(m), l),
            None => (None, Arc::new(parking_lot::Mutex::new(()))),
        };
        let biomes = Some(BiomeMap::new(&g));
        WorldGen {
            dimension: dimension.into(),
            generator_type: "minecraft:noise".into(),
            min_y: g.min_y(),
            height: g.height(),
            sea_level: g.sea_level(),
            noise: Some(g),
            direct: None,
            structures,
            structure_lock: lock,
            biomes,
        }
    }
    pub fn direct(dimension: &str, generator_type: &str, g: Arc<dyn ChunkGenerator>) -> WorldGen {
        WorldGen {
            dimension: dimension.into(),
            generator_type: generator_type.into(),
            min_y: g.min_y(),
            height: g.height(),
            sea_level: g.sea_level(),
            noise: None,
            direct: Some(g),
            structures: None,
            structure_lock: Arc::new(parking_lot::Mutex::new(())),
            biomes: None,
        }
    }
}

/// Counters for metrics and tests.
#[derive(Clone, Debug, Default)]
pub struct PipelineStats {
    pub loaded_records: u64,
    pub terrain: u64,
    pub decorated: u64,
    pub lit: u64,
    pub promoted: u64,
    pub saved_proto: u64,
    pub upgraded: u64,
    pub unimplemented_feature_attempts: u64,
}

/// Per-level pipeline state (owned by `game::level::Level`).
pub struct Pipeline {
    pub entries: PosMap<Entry>,
    pub tickets: TicketSet,
    /// Positions whose structure starts are known to the structure manager (read from disk or
    /// computed).
    pub starts_checked: PosSet,
    pub starts_pending: PosSet,
    /// Disk jobs (loads, structure-start windows) on the pool.
    pub io_jobs: usize,
    /// Generation jobs (terrain, decoration, conversion) on the pool.
    pub cpu_jobs: usize,
    /// Full chunks read from disk waiting for `initialize_light` (`lighted` flag).
    pub full_light_pending: Vec<(ChunkPos, bool)>,
    pub results_tx: crossbeam_channel::Sender<jobs::JobResult>,
    pub results_rx: crossbeam_channel::Receiver<jobs::JobResult>,
    /// Converted chunks waiting for `initialize_light` on the game thread.
    pub to_init_light: PosSet,
    pub stats: PipelineStats,
    /// Positions of failed records (also kept as `Status::Failed` entries).
    pub failed: PosSet,
    /// A decoration next to an already-full chunk was skipped (logged once).
    pub warned_full_neighbour: bool,
    /// Measured cost of lighting one chunk (moving average, ns): sizes the light sub-batches
    /// so the step stays within its time budget.
    pub light_ns_per_chunk: u64,
}

impl Default for Pipeline {
    fn default() -> Self {
        let (results_tx, results_rx) = crossbeam_channel::unbounded();
        Pipeline {
            entries: PosMap::default(),
            tickets: TicketSet::default(),
            starts_checked: PosSet::default(),
            starts_pending: PosSet::default(),
            io_jobs: 0,
            cpu_jobs: 0,
            full_light_pending: Vec::new(),
            results_tx,
            results_rx,
            to_init_light: PosSet::default(),
            stats: PipelineStats::default(),
            failed: PosSet::default(),
            warned_full_neighbour: false,
            light_ns_per_chunk: 1_000_000,
        }
    }
}

impl Pipeline {
    pub fn status(&self, pos: ChunkPos) -> Option<Status> {
        self.entries.get(&pos).map(|e| e.status)
    }
    /// Chunks in the pipeline (not yet full) — for metrics.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Chunks generated or being generated that some ticket still waits for.
    pub fn in_progress(&self) -> usize {
        self.entries.values().filter(|e| e.status != Status::Failed && e.unneeded_since.is_none()).count()
    }
}

/// Chebyshev distance.
#[inline]
pub fn cheb(a: ChunkPos, b: ChunkPos) -> i32 {
    (a.x - b.x).abs().max((a.z - b.z).abs())
}

#[cfg(test)]
pub(crate) mod tests;
