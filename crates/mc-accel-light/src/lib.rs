//! Native propagation core for the lighting part of the `mcrs-accel` Fabric mod (JNI exports in
//! `mc-jni`, Java side `mcrs.accel.light`): runs the propagation half of
//! vanilla 26.3 `LightEngine.runLightUpdates` (`checkNode`, decrease and increase queues) in
//! `mc-light` while the running Java server keeps all of vanilla's section bookkeeping.
//!
//! One [`Engine`] mirrors one dimension: stored light layers, `columnsWithSources`, sky
//! `topSections`/`currentLowestY`, each visible chunk's block states and `ChunkSkyLightSources`.
//! Java pushes what changed since the previous batch as a record stream ([`protocol`]) and
//! gets back the written layers and affected sections. Block-state ids are the server's own
//! registry ids; their light properties come from the server ([`table`]).

pub mod protocol;
mod snapshot;
pub mod table;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use mc_light::{DataLayer, LevelLight, LightChunkGetter, SkyLightSources};
use mc_world::{Chunk, ChunkPos};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Largest supported dimension (vanilla allows 4064 blocks of height).
const MAX_SECTIONS: usize = 254;

/// One dimension's mirror. Mutated only by [`Engine::run`] (vanilla's light thread).
pub struct Engine {
    light: LevelLight,
    min_y: i32,
    sections: usize,
    has_sky: bool,
    /// Size of the server's block-state registry (= table length).
    states: usize,
    chunks: HashMap<ChunkPos, Chunk>,
    batches: u64,
    /// Nanoseconds: applying records, propagating, encoding results; processed queue entries.
    timing: [u64; 4],
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine").field("min_y", &self.min_y).field("sections", &self.sections).field("chunks", &self.chunks.len()).finish()
    }
}

/// The chunks visible to one batch: vanilla `getChunkForLighting` for every chunk the batch
/// may read (Java sends their presence). A read outside that set means the bound the Java
/// side used was wrong; it is recorded and fails the batch instead of reading stale data.
struct BatchChunks<'a> {
    chunks: &'a HashMap<ChunkPos, Chunk>,
    allowed: &'a HashSet<ChunkPos>,
    violation: std::cell::Cell<Option<(i32, i32)>>,
}

impl LightChunkGetter for BatchChunks<'_> {
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&Chunk> {
        let pos = ChunkPos::new(x, z);
        if !self.allowed.contains(&pos) {
            if self.violation.get().is_none() {
                self.violation.set(Some((x, z)));
            }
            return None;
        }
        self.chunks.get(&pos)
    }
}

impl Engine {
    pub fn new(
        min_y: i32,
        height: i32,
        has_sky: bool,
        table: &'static mc_light::props::LightTable,
        bedrock: u32,
        air: u32,
    ) -> Result<Self> {
        if min_y & 15 != 0 || height <= 0 || height & 15 != 0 {
            return Err(Error::new(format!("dimension minY {min_y} / height {height} must be positive multiples of 16")));
        }
        let sections = (height / 16) as usize;
        if sections > MAX_SECTIONS || min_y.checked_add(height).is_none() {
            return Err(Error::new(format!("dimension of {sections} sections is not supported")));
        }
        let states = table.len();
        let id = |v: u32, what: &str| -> Result<mc_data::BlockState> {
            if (v as usize) < states {
                Ok(mc_data::BlockState(v as u16))
            } else {
                Err(Error::new(format!("{what} state id {v} outside the table")))
            }
        };
        let light = LevelLight::with_table(min_y, height as u32, has_sky, table, id(bedrock, "bedrock")?, id(air, "air")?);
        Ok(Engine { light, min_y, sections, has_sky, states, chunks: HashMap::new(), batches: 0, timing: [0; 4] })
    }

    /// Mirrored chunks, engine columns, batches, then nanoseconds spent applying records,
    /// propagating and encoding results, and processed queue entries.
    pub fn stats(&self) -> [i64; 7] {
        let t = self.timing.map(|v| v as i64);
        [self.chunks.len() as i64, self.light.column_count() as i64, self.batches as i64, t[0], t[1], t[2], t[3]]
    }

    /// Apply one batch's record stream and run the propagations it requests. Returns the
    /// encoded results (see [`protocol`]). On error the mirror may be partially updated; the
    /// caller must stop using this engine.
    pub fn run(&mut self, input: &[i64]) -> Result<Vec<i64>> {
        use protocol::*;
        let mut r = Reader::new(input);
        let mut out = Vec::new();
        let mut allowed: HashSet<ChunkPos> = HashSet::new();
        self.batches += 1;
        let mut mark = std::time::Instant::now();
        while !r.done() {
            let tag = r.read()?;
            match tag {
                TAG_CHUNK_ABSENT => {
                    let pos = r.chunk_pos()?;
                    self.chunks.remove(&pos);
                    self.light.mirror_set_sources(pos.x, pos.z, None);
                    allowed.insert(pos);
                }
                TAG_CHUNK_FORGET => {
                    let pos = r.chunk_pos()?;
                    self.chunks.remove(&pos);
                    self.light.mirror_set_sources(pos.x, pos.z, None);
                }
                TAG_CHUNK_KEEP => {
                    let pos = r.chunk_pos()?;
                    if !self.chunks.contains_key(&pos) {
                        return Err(Error::new(format!("chunk {pos:?} marked unchanged but not mirrored")));
                    }
                    allowed.insert(pos);
                }
                TAG_CHUNK => {
                    let pos = r.chunk_pos()?;
                    let chunk = snapshot::decode(&mut r, pos, self.min_y, self.sections, self.states)?;
                    if self.has_sky {
                        let mut lowest = [0i32; 256];
                        for (slot, &v) in lowest.iter_mut().zip(r.take(256)?) {
                            *slot = to_i32(v)?;
                        }
                        self.light.mirror_set_sources(pos.x, pos.z, Some(SkyLightSources::from_lowest(self.min_y, &lowest)));
                    }
                    self.chunks.insert(pos, chunk);
                    allowed.insert(pos);
                }
                TAG_BLOCK => {
                    let (x, y, z) = unpack_block(r.read()?);
                    let state = r.read()?;
                    if state < 0 || state as usize >= self.states {
                        return Err(Error::new(format!("block state id {state} outside the table")));
                    }
                    let pos = ChunkPos::new(x >> 4, z >> 4);
                    let chunk = self.chunks.get_mut(&pos).ok_or_else(|| Error::new(format!("block update in unmirrored chunk {pos:?}")))?;
                    let si = (y - self.min_y) >> 4;
                    if si < 0 || si as usize >= self.sections {
                        return Err(Error::new(format!("block update outside the world at y {y}")));
                    }
                    chunk.sections[si as usize].blocks.set((x & 15) as u32, (y & 15) as u32, (z & 15) as u32, state as u16, self.states);
                }
                TAG_SOURCE_COLUMN => {
                    let (x, _, z) = unpack_block(r.read()?);
                    let lowest = to_i32(r.read()?)?;
                    if self.has_sky {
                        let s = self
                            .light
                            .mirror_sources_mut(x >> 4, z >> 4)
                            .ok_or_else(|| Error::new(format!("sources update in unmirrored chunk {}, {}", x >> 4, z >> 4)))?;
                        s.set_lowest_source_y((x & 15) as usize, (z & 15) as usize, lowest);
                    }
                }
                TAG_LAYER => {
                    let layer = r.layer()?;
                    let (cx, sy, cz) = unpack_section(r.read()?);
                    let kind = r.read()?;
                    let data = match kind {
                        LAYER_ABSENT => None,
                        LAYER_FILLED => {
                            let v = r.read()?;
                            if !(0..=15).contains(&v) {
                                return Err(Error::new(format!("light level {v}")));
                            }
                            Some(DataLayer::filled(v as u8))
                        }
                        LAYER_DATA => {
                            let mut bytes = Box::new([0u8; mc_light::LAYER_BYTES]);
                            for (chunk, &w) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(r.take(LAYER_LONGS)?) {
                                *chunk = w.to_le_bytes();
                            }
                            Some(DataLayer::from_bytes(bytes))
                        }
                        _ => return Err(Error::new(format!("unknown layer kind {kind}"))),
                    };
                    self.light.mirror_set_layer(layer, cx, sy, cz, data);
                }
                TAG_LIGHT_ON => {
                    let pos = r.chunk_pos()?;
                    let on = r.read()? != 0;
                    self.light.mirror_set_light_on(pos.x, pos.z, on);
                }
                TAG_SKY_TOP => {
                    let pos = r.chunk_pos()?;
                    let present = r.read()? != 0;
                    let top = to_i32(r.read()?)?;
                    self.light.mirror_set_sky_top(pos.x, pos.z, present.then_some(top));
                }
                TAG_LOWEST_Y => {
                    let y = to_i32(r.read()?)?;
                    self.light.mirror_set_lowest_y(y);
                }
                TAG_PROPAGATE => {
                    let layer = r.layer()?;
                    let n_dec = r.count()?;
                    let n_inc = r.count()?;
                    let n_nodes = r.count()?;
                    let decrease = pairs(r.take(n_dec.checked_mul(2).ok_or_else(|| Error::new("queue size"))?)?);
                    let increase = pairs(r.take(n_inc.checked_mul(2).ok_or_else(|| Error::new("queue size"))?)?);
                    let nodes = r.take(n_nodes)?;
                    let getter = BatchChunks { chunks: &self.chunks, allowed: &allowed, violation: std::cell::Cell::new(None) };
                    self.timing[0] += mark.elapsed().as_nanos() as u64;
                    mark = std::time::Instant::now();
                    let count = self.light.mirror_propagate(layer, &decrease, &increase, nodes, &getter);
                    self.timing[1] += mark.elapsed().as_nanos() as u64;
                    self.timing[3] += count as u64;
                    mark = std::time::Instant::now();
                    if let Some((x, z)) = getter.violation.get() {
                        return Err(Error::new(format!("propagation read chunk {x}, {z} outside the synced area")));
                    }
                    let changes = self.light.mirror_take_changes(layer);
                    out.push(layer as i64);
                    out.push(count as i64);
                    out.push(changes.written.len() as i64);
                    out.push(changes.affected.len() as i64);
                    for &key in &changes.written {
                        let (cx, sy, cz) = unpack_section(key);
                        let data = self
                            .light
                            .mirror_layer(layer, cx, sy, cz)
                            .and_then(DataLayer::raw)
                            .ok_or_else(|| Error::new("a written layer is not materialized"))?;
                        out.push(key);
                        out.extend(data.as_chunks::<8>().0.iter().map(|&b| i64::from_le_bytes(b)));
                    }
                    out.extend_from_slice(&changes.affected);
                    self.timing[2] += mark.elapsed().as_nanos() as u64;
                    mark = std::time::Instant::now();
                }
                _ => return Err(Error::new(format!("unknown record tag {tag} at {}", r.position()))),
            }
        }
        Ok(out)
    }
}

fn to_i32(v: i64) -> Result<i32> {
    i32::try_from(v).map_err(|_| Error::new(format!("value {v} out of int range")))
}

fn pairs(v: &[i64]) -> Vec<(i64, u64)> {
    v.as_chunks::<2>().0.iter().map(|&[node, data]| (node, data as u64)).collect()
}

/// vanilla `BlockPos.getX/getY/getZ`.
pub fn unpack_block(n: i64) -> (i32, i32, i32) {
    ((n >> 38) as i32, ((n << 52) >> 52) as i32, ((n << 26) >> 38) as i32)
}

/// vanilla `BlockPos.asLong`.
pub fn pack_block(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3FF_FFFF) << 38) | (y as i64 & 0xFFF) | ((z as i64 & 0x3FF_FFFF) << 12)
}

/// vanilla `SectionPos.x/y/z`.
pub fn unpack_section(k: i64) -> (i32, i32, i32) {
    ((k >> 42) as i32, ((k << 44) >> 44) as i32, ((k << 22) >> 42) as i32)
}

/// vanilla `SectionPos.asLong`.
pub fn pack_section(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3F_FFFF) << 42) | (y as i64 & 0xF_FFFF) | ((z as i64 & 0x3F_FFFF) << 20)
}

/// vanilla `ChunkPos.pack`.
pub fn pack_chunk(x: i32, z: i32) -> i64 {
    (x as i64 & 0xFFFF_FFFF) | ((z as i64 & 0xFFFF_FFFF) << 32)
}

// ---- handle registry --------------------------------------------------------------------

#[derive(Default)]
struct Handles {
    next: i64,
    values: HashMap<i64, Arc<Mutex<Engine>>>,
}

fn handles() -> &'static Mutex<Handles> {
    static HANDLES: OnceLock<Mutex<Handles>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(Handles { next: 1, values: HashMap::new() }))
}

pub fn create_handle(engine: Engine) -> Result<i64> {
    let mut h = handles().lock().map_err(|_| Error::new("native handle registry poisoned"))?;
    let id = h.next;
    h.next = h.next.checked_add(1).ok_or_else(|| Error::new("native handle space exhausted"))?;
    h.values.insert(id, Arc::new(Mutex::new(engine)));
    Ok(id)
}

pub fn with_handle<T>(id: i64, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let engine = {
        let h = handles().lock().map_err(|_| Error::new("native handle registry poisoned"))?;
        h.values.get(&id).cloned().ok_or_else(|| Error::new(format!("unknown native light handle {id}")))?
    };
    let mut engine = engine.lock().map_err(|_| Error::new("native light engine poisoned by an earlier panic"))?;
    f(&mut engine)
}

pub fn destroy_handle(id: i64) -> Result<()> {
    let mut h = handles().lock().map_err(|_| Error::new("native handle registry poisoned"))?;
    h.values.remove(&id).map(|_| ()).ok_or_else(|| Error::new(format!("unknown native light handle {id}")))
}

#[cfg(test)]
mod tests;
