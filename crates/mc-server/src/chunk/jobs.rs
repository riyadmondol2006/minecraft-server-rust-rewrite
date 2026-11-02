//! Work that runs on the worker pool: reading (and upgrading) stored records, structure-start
//! windows, terrain, decoration and the `features` → `initialize_light` conversion. Every job
//! is a pure function of its inputs; results go back to the game thread.

use std::collections::HashMap;
use std::sync::Arc;

use mc_anvil::{ChunkData, RegionStorage, VersionStatus};
use mc_nbt::{Compound, Tag};
use mc_world::{ChunkPos, ChunkStatus};
use parking_lot::Mutex;

use super::WorldGen;
use super::proto_io::{self, GenChunk};

/// A snapshot being written in the background (restored from here, never from stale disk data,
/// when the chunk is needed again before the write finished).
#[derive(Clone)]
pub enum PendingSave {
    Data(Arc<ChunkData>),
    Proto(Arc<GenChunk>),
}

pub type PendingSaves = Arc<Mutex<HashMap<ChunkPos, PendingSave>>>;
/// Entity chunk records being written (`None` = clear the record).
pub type PendingEntitySaves = Arc<Mutex<HashMap<ChunkPos, Option<Arc<Vec<Compound>>>>>>;

/// What a job needs from its level (cheap clones).
#[derive(Clone)]
pub struct JobCtx {
    pub wg: Arc<WorldGen>,
    pub storage: Option<Arc<RegionStorage>>,
    pub entity_storage: Option<Arc<RegionStorage>>,
    pub pending_saves: PendingSaves,
    pub pending_entity_saves: PendingEntitySaves,
    pub biome_names: Arc<Vec<String>>,
}

pub enum Loaded {
    /// Nothing at `terrain` or later (structure data of the record, if any, was restored).
    Missing {
        upgraded: bool,
    },
    Proto {
        wg: Box<GenChunk>,
        upgraded: bool,
    },
    /// `initialize_light` / `light` / `spawn`.
    Lit {
        data: Box<ChunkData>,
        lighted: bool,
        upgraded: bool,
    },
    Full {
        data: Box<ChunkData>,
        entities: Vec<Compound>,
        upgraded: bool,
        entities_upgraded: bool,
    },
    Failed(String),
}

pub enum JobResult {
    Loaded(ChunkPos, Loaded),
    StartsChecked(Vec<ChunkPos>),
    /// With the structure pieces its decoration will place (see `chunk::decoration_pieces`).
    Terrain(ChunkPos, Box<GenChunk>, Option<Box<[super::PieceKey]>>),
    /// A whole chunk from a generator without decoration (superflat).
    Direct(ChunkPos, Box<ChunkData>),
    Decorated {
        center: ChunkPos,
        chunks: Vec<(ChunkPos, Box<GenChunk>)>,
        unimplemented: u64,
    },
    Converted {
        pos: ChunkPos,
        data: Box<ChunkData>,
        entities: Result<(Vec<Compound>, bool), String>,
    },
}

/// Upgrade a stored chunk record to 5023 with mc-datafix (vanilla `ChunkStorage.upgradeChunkTag`).
/// `Ok((record, upgraded))`; errors keep the stored bytes untouched (the caller never writes).
pub fn upgrade_chunk(wg: &WorldGen, nbt: Compound) -> Result<(Compound, bool), String> {
    match mc_anvil::version_status(&nbt) {
        VersionStatus::Current => Ok((nbt, false)),
        VersionStatus::Older(v) => {
            let kind = mc_datafix::DataKind::Chunk(mc_datafix::ChunkContext::new(&wg.dimension, Some(&wg.generator_type)));
            mc_datafix::upgrade(kind, nbt, v).map(|n| (n, true)).map_err(|e| format!("cannot upgrade chunk from DataVersion {v}: {e}"))
        }
        VersionStatus::Newer(v) => Err(format!("written by a newer version (DataVersion {v} > {})", mc_data::WORLD_VERSION)),
        VersionStatus::Missing => Err("record has no DataVersion (pre-1.9 or damaged); not upgradable".into()),
    }
}

/// Upgrade an entity chunk record (`DataKind::Entities`).
pub fn upgrade_entities(nbt: Compound) -> Result<(Compound, bool), String> {
    match mc_anvil::version_status(&nbt) {
        VersionStatus::Current => Ok((nbt, false)),
        VersionStatus::Older(v) => mc_datafix::upgrade(mc_datafix::DataKind::Entities, nbt, v)
            .map(|n| (n, true))
            .map_err(|e| format!("cannot upgrade entity chunk from DataVersion {v}: {e}")),
        VersionStatus::Newer(v) => Err(format!("entity chunk written by a newer version (DataVersion {v})")),
        VersionStatus::Missing => Err("entity chunk has no DataVersion".into()),
    }
}

/// Restore the structure starts/references a record carries (vanilla
/// `SerializableChunkData.unpackStructureStart`). Starts still in memory win: placement may have
/// changed them after the record was written (an evicted proto chunk read back replaced a
/// mineshaft start whose spawner was already placed, so a second chunk placed it again).
fn restore_structures(wg: &WorldGen, pos: ChunkPos, raw: &Compound) {
    if let (Some(m), Some(Tag::Compound(s))) = (&wg.structures, raw.get("structures")) {
        m.load_chunk_structures_keep_live(pos, s);
    }
}

fn classify(ctx: &JobCtx, pos: ChunkPos, data: ChunkData, upgraded: bool) -> Loaded {
    let status = data.chunk.status;
    if status >= ChunkStatus::Full {
        return match load_entities(ctx, pos) {
            Ok((entities, eu)) => Loaded::Full { data: Box::new(data), entities, upgraded, entities_upgraded: eu },
            Err(e) => Loaded::Failed(format!("entity chunk: {e}")),
        };
    }
    if status >= ChunkStatus::InitializeLight {
        let lighted = status >= ChunkStatus::Light && data.chunk.is_light_on;
        return Loaded::Lit { data: Box::new(data), lighted, upgraded };
    }
    if status >= ChunkStatus::Terrain {
        let (Some(noise), Some(biomes)) = (&ctx.wg.noise, &ctx.wg.biomes) else {
            return Loaded::Failed(format!("proto chunk at {} in a dimension without a noise generator", status.name()));
        };
        return match proto_io::data_to_gen(data, noise, biomes) {
            Ok(g) => Loaded::Proto { wg: Box::new(g), upgraded },
            Err(e) => Loaded::Failed(e),
        };
    }
    // empty .. biomes: regenerated from the start (deterministic); starts were restored above
    Loaded::Missing { upgraded }
}

/// Read a chunk (the in-flight save wins over disk), upgrade it if needed and classify it.
pub fn load(ctx: &JobCtx, pos: ChunkPos) -> Loaded {
    let pending = ctx.pending_saves.lock().get(&pos).cloned();
    match pending {
        Some(PendingSave::Proto(g)) => return Loaded::Proto { wg: Box::new((*g).clone()), upgraded: false },
        Some(PendingSave::Data(d)) => return classify(ctx, pos, (*d).clone(), false),
        None => {}
    }
    let Some(storage) = &ctx.storage else { return Loaded::Missing { upgraded: false } };
    let nbt = match storage.read(pos.x, pos.z) {
        Ok(Some(n)) => n,
        Ok(None) => return Loaded::Missing { upgraded: false },
        Err(e) => return Loaded::Failed(format!("region read: {e}")),
    };
    let (nbt, upgraded) = match upgrade_chunk(&ctx.wg, nbt) {
        Ok(v) => v,
        Err(e) => return Loaded::Failed(e),
    };
    restore_structures(&ctx.wg, pos, &nbt);
    match ChunkData::from_nbt(nbt, ctx.wg.min_y, ctx.wg.height, ctx.biome_names.as_ref()) {
        Ok(d) => classify(ctx, pos, d, upgraded),
        Err(e) => Loaded::Failed(format!("unreadable chunk NBT: {e}")),
    }
}

/// vanilla `EntityStorage.loadEntities` (+ upgrade). An in-flight save wins over disk.
pub fn load_entities(ctx: &JobCtx, pos: ChunkPos) -> Result<(Vec<Compound>, bool), String> {
    if let Some(p) = ctx.pending_entity_saves.lock().get(&pos).cloned() {
        return Ok((p.map(|v| (*v).clone()).unwrap_or_default(), false));
    }
    let Some(s) = &ctx.entity_storage else { return Ok((Vec::new(), false)) };
    match s.read(pos.x, pos.z) {
        Ok(Some(rec)) => {
            let (rec, upgraded) = upgrade_entities(rec)?;
            if let Some(Tag::IntArray(p)) = rec.get("Position")
                && (p.len() != 2 || p[0] != pos.x || p[1] != pos.z)
            {
                tracing::warn!("entity chunk {pos} has a mismatched Position {p:?}; loading anyway");
            }
            Ok((crate::entity::persist::chunk_entities(&rec), upgraded))
        }
        Ok(None) => Ok((Vec::new(), false)),
        Err(e) => Err(e.to_string()),
    }
}

/// Make the structure starts of `positions` known: restore them from the stored record, or let
/// the structure manager compute them (vanilla: the `structure_starts` status of chunks within 8
/// of a generating chunk is loaded, else generated).
pub fn check_starts(ctx: &JobCtx, positions: &[ChunkPos]) {
    let (Some(m), Some(storage)) = (&ctx.wg.structures, &ctx.storage) else { return };
    for &pos in positions {
        if let Some(p) = ctx.pending_saves.lock().get(&pos).cloned() {
            if let PendingSave::Data(d) = p {
                restore_structures(&ctx.wg, pos, &d.raw_extra);
            }
            // a pending proto snapshot's starts are still in the manager
            continue;
        }
        match storage.read(pos.x, pos.z) {
            Ok(Some(nbt)) => match upgrade_chunk(&ctx.wg, nbt) {
                Ok((nbt, _)) => restore_structures(&ctx.wg, pos, &nbt),
                Err(e) => tracing::warn!("chunk {pos}: structure starts not restored ({e}); they are recomputed"),
            },
            Ok(None) => {}
            Err(e) => tracing::warn!("chunk {pos}: structure starts not restored ({e}); they are recomputed"),
        }
        // make sure the memo exists (computed if nothing was restored)
        m.starts_at(pos);
    }
}

/// `terrain` status (structure starts/references, biomes, noise, surface, carvers).
pub fn terrain(wg: &WorldGen, pos: ChunkPos) -> JobResult {
    if let Some(noise) = &wg.noise {
        let g = Box::new(GenChunk::new(noise.generate_proto(pos)));
        let pieces = wg.structures.is_some().then(|| super::decoration_pieces(wg, pos));
        return JobResult::Terrain(pos, g, pieces);
    }
    let g = wg.direct.as_ref().expect("a generator");
    let mut chunk = g.generate(pos);
    for s in &mut chunk.sections {
        s.recount();
    }
    chunk.status = ChunkStatus::Features;
    let data = ChunkData {
        chunk,
        block_entities: Vec::new(),
        block_ticks: mc_nbt::List::Empty,
        fluid_ticks: mc_nbt::List::Empty,
        raw_extra: Compound::new(),
    };
    JobResult::Direct(pos, Box::new(data))
}

/// `features` status for `nine[4]` (z-major 3x3).
pub fn decorate(wg: &WorldGen, center: ChunkPos, mut nine: Vec<(ChunkPos, Box<GenChunk>)>) -> JobResult {
    let noise = wg.noise.as_ref().expect("noise generator");
    if let Some(m) = &wg.structures {
        // placement must find the centre's references memoized (see `LockedHooks`)
        let _g = wg.structure_lock.lock();
        m.references_at(center);
    }
    let stats = {
        let mut it = nine.iter_mut();
        let refs: [&mut mc_worldgen::proto::ProtoChunk; 9] = std::array::from_fn(|_| &mut it.next().expect("nine chunks").1.proto);
        noise.decorate(refs)
    };
    nine[4].1.status = ChunkStatus::Features;
    JobResult::Decorated { center, chunks: nine, unimplemented: stats.unimplemented_attempts as u64 }
}

/// `features` → `initialize_light`: the final blocks as a chunk the light engine and the level
/// use, plus the chunk's stored entity record.
pub fn convert(ctx: &JobCtx, pos: ChunkPos, g: Box<GenChunk>) -> JobResult {
    let biomes = ctx.wg.biomes.as_ref().expect("biome map");
    let mut data = proto_io::gen_to_data(&g, biomes);
    data.chunk.status = ChunkStatus::InitializeLight;
    JobResult::Converted { pos, data: Box::new(data), entities: load_entities(ctx, pos) }
}
