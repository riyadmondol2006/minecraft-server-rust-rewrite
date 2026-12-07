//! The light engine of one dimension.
//!
//! vanilla: `LevelLightEngine` (block + sky), `LightEngine`, `BlockLightEngine`,
//! `SkyLightEngine`, `LayerLightSectionStorage`, `BlockLightSectionStorage`,
//! `SkyLightSectionStorage`, `DataLayerStorageMap`. Light data is owned by the engine (like
//! vanilla); chunks are read through [`LightChunkGetter`].
//!
//! Differences from vanilla that do not change results: one storage is shared by both layers
//! for section states / light-enabled / retain flags (vanilla keeps identical copies), there is
//! no visible/updating double buffer (all reads happen between runs), and the hash-set
//! iteration order of `checkBlock` positions differs (the queue algorithm converges to the same
//! fixed point).

use std::collections::VecDeque;

use mc_data::BlockState;
use mc_world::{Chunk, ChunkPos};

use crate::columns::Columns;
use crate::hash::Set;
use crate::layer::DataLayer;
use crate::props::{self, EAST, LightTable, NORTH, OFFSETS, SOUTH, StateLight, UP, WEST};
use crate::sources::{NEGATIVE_INFINITY, SkyLightSources};

mod mirror;
pub use mirror::MirrorChanges;

/// vanilla `LightLayer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LightLayer {
    Block = 0,
    Sky = 1,
}

/// vanilla `LightChunkGetter.getChunkForLighting`: the chunk at `x`, `z` if it is visible to
/// the light engine (vanilla: generated to at least `features`). Absent chunks act as walls of
/// bedrock and contribute no sky sources.
pub trait LightChunkGetter {
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&Chunk>;
}

impl<S: std::hash::BuildHasher> LightChunkGetter for std::collections::HashMap<ChunkPos, Chunk, S> {
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&Chunk> {
        self.get(&ChunkPos::new(x, z))
    }
}

impl<T: LightChunkGetter + ?Sized> LightChunkGetter for &T {
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&Chunk> {
        (**self).chunk_for_lighting(x, z)
    }
}

/// A getter with no chunks (every position is "missing").
pub struct NoChunks;
impl LightChunkGetter for NoChunks {
    fn chunk_for_lighting(&self, _: i32, _: i32) -> Option<&Chunk> {
        None
    }
}

// ---- packing (vanilla BlockPos.asLong / SectionPos.asLong / ChunkPos.pack) -----------------

#[inline]
pub(crate) fn pack(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3FF_FFFF) << 38) | (y as i64 & 0xFFF) | ((z as i64 & 0x3FF_FFFF) << 12)
}
#[inline]
pub(crate) fn unpack(n: i64) -> (i32, i32, i32) {
    ((n >> 38) as i32, ((n << 52) >> 52) as i32, ((n << 26) >> 38) as i32)
}
#[cfg(test)]
fn offset(n: i64, dir: usize) -> i64 {
    let (x, y, z) = unpack(n);
    let (dx, dy, dz) = OFFSETS[dir];
    pack(x + dx, y + dy, z + dz)
}
#[inline]
pub(crate) fn section_key(cx: i32, sy: i32, cz: i32) -> i64 {
    ((cx as i64 & 0x3F_FFFF) << 42) | (sy as i64 & 0xF_FFFF) | ((cz as i64 & 0x3F_FFFF) << 20)
}
#[inline]
pub(crate) fn unpack_section(k: i64) -> (i32, i32, i32) {
    ((k >> 42) as i32, ((k << 44) >> 44) as i32, ((k << 22) >> 42) as i32)
}
#[inline]
fn column_key(cx: i32, cz: i32) -> i64 {
    (cx as u32 as i64) | ((cz as i64) << 32)
}

// ---- queue entries (vanilla LightEngine.QueueEntry) ---------------------------------------

mod entry {
    use super::props::opposite;
    const LEVEL_MASK: u64 = 15;
    const DIRECTIONS_MASK: u64 = 1008;
    const FLAG_FROM_EMPTY_SHAPE: u64 = 1024;
    const FLAG_INCREASE_FROM_EMISSION: u64 = 2048;
    #[inline]
    fn with_level(e: u64, level: i32) -> u64 {
        (e & !15) | (level as u64 & LEVEL_MASK)
    }
    #[inline]
    fn dir_bit(dir: usize) -> u64 {
        1 << (dir + 4)
    }
    pub fn decrease_skip_one_direction(old: i32, skip: usize) -> u64 {
        with_level(DIRECTIONS_MASK & !dir_bit(skip), old)
    }
    pub fn decrease_all_directions(old: i32) -> u64 {
        with_level(DIRECTIONS_MASK, old)
    }
    pub fn increase_light_from_emission(level: i32, from_empty: bool) -> u64 {
        let mut e = DIRECTIONS_MASK | FLAG_INCREASE_FROM_EMISSION;
        if from_empty {
            e |= FLAG_FROM_EMPTY_SHAPE;
        }
        with_level(e, level)
    }
    pub fn increase_skip_one_direction(level: i32, from_empty: bool, skip: usize) -> u64 {
        let mut e = DIRECTIONS_MASK & !dir_bit(skip);
        if from_empty {
            e |= FLAG_FROM_EMPTY_SHAPE;
        }
        with_level(e, level)
    }
    pub fn increase_only_one_direction(level: i32, from_empty: bool, dir: usize) -> u64 {
        let e = if from_empty { FLAG_FROM_EMPTY_SHAPE } else { 0 };
        with_level(e | dir_bit(dir), level)
    }
    pub fn increase_sky_source_in_directions(down: bool, north: bool, south: bool, west: bool, east: bool) -> u64 {
        let mut e = with_level(0, 15);
        for (on, d) in [(down, 0), (north, 2), (south, 3), (west, 4), (east, 5)] {
            if on {
                e |= dir_bit(d);
            }
        }
        e
    }
    #[inline]
    pub fn level(e: u64) -> i32 {
        (e & LEVEL_MASK) as i32
    }
    #[inline]
    pub fn from_empty_shape(e: u64) -> bool {
        e & FLAG_FROM_EMPTY_SHAPE != 0
    }
    #[inline]
    pub fn from_emission(e: u64) -> bool {
        e & FLAG_INCREASE_FROM_EMISSION != 0
    }
    #[inline]
    pub fn propagates(e: u64, dir: usize) -> bool {
        e & dir_bit(dir) != 0
    }
    #[allow(dead_code)]
    pub fn opp(d: usize) -> usize {
        opposite(d)
    }
}

/// vanilla `PULL_LIGHT_IN_ENTRY` = `decreaseAllDirections(1)`.
fn pull_light_in_entry() -> u64 {
    entry::decrease_all_directions(1)
}

// ---- section states (vanilla LayerLightSectionStorage.SectionState) -----------------------

const HAS_DATA_BIT: u8 = 32;
const NEIGHBOR_COUNT_BITS: u8 = 31;

// ---- storage -------------------------------------------------------------------------------

/// A queued (loaded from disk) layer; `Adopted` = it became the stored layer object itself
/// (vanilla keeps the same `DataLayer` instance in both maps until `markNewInconsistencies`).
#[derive(Clone, Debug)]
enum Queued {
    Data(DataLayer),
    Adopted,
}

#[derive(Clone, Debug)]
struct Column {
    /// Section states by light-section index.
    states: Box<[u8]>,
    layers: [Box<[Option<DataLayer>]>; 2],
    queued: [Box<[Option<Queued>]>; 2],
    /// Explicit `topSections` entry (sky).
    sky_top: Option<i32>,
    /// `columnsWithSources`.
    light_on: bool,
    /// `columnsToRetainQueuedDataFor`.
    retain: bool,
    /// The chunk's `ChunkSkyLightSources` (set by `initialize_sources`).
    sources: Option<Box<SkyLightSources>>,
    /// Per layer and light section: 27-bit mask of affected sections around it (bit
    /// `(dx+1)*9 + (dy+1)*3 + (dz+1)`), i.e. vanilla `sectionsAffectedByLightUpdates`.
    affected: [Box<[u32]>; 2],
    dirty: [bool; 2],
}

impl Column {
    fn new(n: usize) -> Self {
        let none_layers = || (0..n).map(|_| None).collect::<Vec<_>>().into_boxed_slice();
        let none_queued = || (0..n).map(|_| None).collect::<Vec<_>>().into_boxed_slice();
        Column {
            states: vec![0; n].into_boxed_slice(),
            layers: [none_layers(), none_layers()],
            queued: [none_queued(), none_queued()],
            sky_top: None,
            light_on: false,
            retain: false,
            sources: None,
            affected: [vec![0; n].into_boxed_slice(), vec![0; n].into_boxed_slice()],
            dirty: [false; 2],
        }
    }
    fn is_unused(&self) -> bool {
        !self.dirty[0]
            && !self.dirty[1]
            && !self.light_on
            && !self.retain
            && self.sources.is_none()
            && self.sky_top.is_none()
            && self.states.iter().all(|&s| s == 0)
            && self.layers.iter().all(|l| l.iter().all(Option::is_none))
            && self.queued.iter().all(|l| l.iter().all(Option::is_none))
    }
}

#[derive(Default, Clone, Debug)]
struct LayerGlobal {
    /// `blockNodesToCheck`.
    to_check: Set<i64>,
    /// `toRemove` (section keys).
    to_remove: Set<i64>,
    has_inconsistencies: bool,
    /// Section keys with a queued entry.
    queued_keys: Set<i64>,
    /// Columns with a non-zero `affected` mask (may contain duplicates).
    dirty_cols: Vec<i64>,
}

struct Ctx<'a, G: ?Sized> {
    getter: &'a G,
    cache: [Option<(i64, Option<&'a Chunk>)>; 2],
}

impl<'a, G: LightChunkGetter + ?Sized> Ctx<'a, G> {
    fn new(getter: &'a G) -> Self {
        Ctx { getter, cache: [None, None] }
    }
    // vanilla: LightEngine.getChunk (2-entry cache)
    #[inline]
    fn chunk(&mut self, cx: i32, cz: i32) -> Option<&'a Chunk> {
        let key = column_key(cx, cz);
        for e in self.cache.iter().flatten() {
            if e.0 == key {
                return e.1;
            }
        }
        let c = self.getter.chunk_for_lighting(cx, cz);
        self.cache[1] = self.cache[0];
        self.cache[0] = Some((key, c));
        c
    }
}

/// Vanilla per-dimension light engine (block light always, sky light if the dimension has
/// skylight). See the crate docs for the call protocol.
#[derive(Clone)]
pub struct LevelLight {
    min_section: i32,
    section_count: i32,
    has_sky: bool,
    t: &'static LightTable,
    cols: Columns<Column>,
    g: [LayerGlobal; 2],
    /// `SkyDataLayerStorageMap.currentLowestY`.
    current_lowest_y: i32,
    /// Per-layer `decreaseQueue` / `increaseQueue` (vanilla: one pair per engine).
    decrease: [VecDeque<(i64, u64)>; 2],
    increase: [VecDeque<(i64, u64)>; 2],
    empty_sources: SkyLightSources,
    bedrock: StateLight,
    air: StateLight,
}

impl std::fmt::Debug for LevelLight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LevelLight")
            .field("min_section", &self.min_section)
            .field("section_count", &self.section_count)
            .field("has_sky", &self.has_sky)
            .field("columns", &self.cols.len())
            .finish()
    }
}

impl LevelLight {
    /// `min_y`/`height` of the dimension type (height a multiple of 16).
    pub fn new(min_y: i32, height: u32, has_sky: bool) -> Self {
        let t = props::table();
        let bedrock = *t.get(mc_data::Block::from_name("minecraft:bedrock").map(|b| b.default_state()).unwrap_or(BlockState::AIR));
        LevelLight {
            min_section: min_y >> 4,
            section_count: (height / 16) as i32,
            has_sky,
            t,
            cols: Columns::default(),
            g: [LayerGlobal::default(), LayerGlobal::default()],
            current_lowest_y: i32::MAX,
            decrease: [VecDeque::new(), VecDeque::new()],
            increase: [VecDeque::new(), VecDeque::new()],
            empty_sources: SkyLightSources::new(min_y),
            bedrock,
            air: *t.get(BlockState::AIR),
        }
    }

    pub fn has_sky(&self) -> bool {
        self.has_sky
    }
    /// vanilla `getMinLightSection()` (one below the world).
    pub fn min_light_section(&self) -> i32 {
        self.min_section - 1
    }
    /// vanilla `getLightSectionCount()` (world sections + 2).
    pub fn light_section_count(&self) -> usize {
        (self.section_count + 2) as usize
    }
    /// vanilla `getMaxLightSection()` (exclusive).
    pub fn max_light_section(&self) -> i32 {
        self.min_light_section() + self.light_section_count() as i32
    }

    #[inline]
    fn layers(&self) -> &'static [LightLayer] {
        if self.has_sky { &[LightLayer::Block, LightLayer::Sky] } else { &[LightLayer::Block] }
    }

    #[inline]
    fn light_index(&self, sy: i32) -> Option<usize> {
        let i = sy - self.min_light_section();
        (i >= 0 && i < self.section_count + 2).then_some(i as usize)
    }

    #[inline]
    fn col(&self, cx: i32, cz: i32) -> Option<&Column> {
        self.cols.get(column_key(cx, cz))
    }
    #[inline]
    fn col_mut(&mut self, cx: i32, cz: i32) -> Option<&mut Column> {
        self.cols.get_mut(column_key(cx, cz))
    }
    fn col_or_insert(&mut self, cx: i32, cz: i32) -> &mut Column {
        let n = self.light_section_count();
        self.cols.get_or_insert_with(column_key(cx, cz), || Column::new(n))
    }

    // ---- storage primitives --------------------------------------------------------------

    /// vanilla `storingLightForSection` (a data layer exists).
    #[inline]
    fn storing(&self, l: LightLayer, cx: i32, sy: i32, cz: i32) -> bool {
        match (self.light_index(sy), self.col(cx, cz)) {
            (Some(i), Some(c)) => c.layers[l as usize][i].is_some(),
            _ => false,
        }
    }
    #[inline]
    fn layer(&self, l: LightLayer, cx: i32, sy: i32, cz: i32) -> Option<&DataLayer> {
        let i = self.light_index(sy)?;
        self.col(cx, cz)?.layers[l as usize][i].as_ref()
    }
    #[inline]
    fn layer_mut(&mut self, l: LightLayer, cx: i32, sy: i32, cz: i32) -> Option<&mut DataLayer> {
        let i = self.light_index(sy)?;
        self.col_mut(cx, cz)?.layers[l as usize][i].as_mut()
    }
    /// Level at a block if its section stores light.
    #[inline]
    fn stored_level(&self, l: LightLayer, x: i32, y: i32, z: i32) -> Option<u8> {
        self.layer(l, x >> 4, y >> 4, z >> 4).map(|d| d.get((x & 15) as usize, (y & 15) as usize, (z & 15) as usize))
    }
    /// vanilla `getStoredLevel` (0 if the section has no layer; vanilla would throw).
    #[inline]
    fn get_stored(&self, l: LightLayer, x: i32, y: i32, z: i32) -> i32 {
        self.stored_level(l, x, y, z).unwrap_or(0) as i32
    }
    /// vanilla `setStoredLevel` (ignored if the section has no layer; vanilla would throw),
    /// including `SectionPos.aroundAndAtBlockPos` → `sectionsAffectedByLightUpdates`.
    #[inline]
    fn set_stored(&mut self, l: LightLayer, x: i32, y: i32, z: i32, v: i32) {
        let Some(i) = self.light_index(y >> 4) else { return };
        let key = column_key(x >> 4, z >> 4);
        let Some(c) = self.cols.get_mut(key) else { return };
        let li = l as usize;
        let Some(d) = c.layers[li][i].as_mut() else { return };
        let (lx, ly, lz) = ((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
        d.set(lx, ly, lz, v as u8);
        c.affected[li][i] |= around_mask(lx, ly, lz);
        if !c.dirty[li] {
            c.dirty[li] = true;
            self.g[li].dirty_cols.push(key);
        }
    }

    fn mark_section_and_neighbors_affected(&mut self, l: LightLayer, cx: i32, sy: i32, cz: i32) {
        let Some(i) = self.light_index(sy) else { return };
        let key = column_key(cx, cz);
        let li = l as usize;
        let c = self.col_or_insert(cx, cz);
        c.affected[li][i] = (1 << 27) - 1;
        if !c.dirty[li] {
            c.dirty[li] = true;
            self.g[li].dirty_cols.push(key);
        }
    }

    // ---- section lifecycle (LayerLightSectionStorage) ------------------------------------

    fn state(&self, cx: i32, sy: i32, cz: i32) -> u8 {
        match (self.light_index(sy), self.col(cx, cz)) {
            (Some(i), Some(c)) => c.states[i],
            _ => 0,
        }
    }

    /// vanilla `LightEventListener.updateSectionStatus` (both layers).
    pub fn update_section_status(&mut self, cx: i32, sy: i32, cz: i32, empty: bool) {
        let state = self.state(cx, sy, cz);
        let new = if empty { state & !HAS_DATA_BIT } else { state | HAS_DATA_BIT };
        if state == new {
            return;
        }
        self.put_section_state(cx, sy, cz, new);
        let inc: i32 = if empty { -1 } else { 1 };
        for ox in -1..=1 {
            for oy in -1..=1 {
                for oz in -1..=1 {
                    if ox == 0 && oy == 0 && oz == 0 {
                        continue;
                    }
                    let (nx, ny, nz) = (cx + ox, sy + oy, cz + oz);
                    let ns = self.state(nx, ny, nz);
                    let count = (ns & NEIGHBOR_COUNT_BITS) as i32 + inc;
                    debug_assert!((0..=26).contains(&count), "neighbor count {count}");
                    let count = count.clamp(0, 26) as u8;
                    self.put_section_state(nx, ny, nz, (ns & !NEIGHBOR_COUNT_BITS) | count);
                }
            }
        }
    }

    fn put_section_state(&mut self, cx: i32, sy: i32, cz: i32, state: u8) {
        let Some(i) = self.light_index(sy) else {
            return;
        };
        if state != 0 {
            let c = self.col_or_insert(cx, cz);
            let prev = std::mem::replace(&mut c.states[i], state);
            if prev == 0 {
                for &l in self.layers() {
                    self.initialize_section(l, cx, sy, cz);
                }
            }
        } else if let Some(c) = self.col_mut(cx, cz) {
            let prev = std::mem::replace(&mut c.states[i], 0);
            if prev != 0 {
                for &l in self.layers() {
                    let g = &mut self.g[l as usize];
                    g.to_remove.insert(section_key(cx, sy, cz));
                    g.has_inconsistencies = true;
                }
            }
        }
    }

    fn initialize_section(&mut self, l: LightLayer, cx: i32, sy: i32, cz: i32) {
        let key = section_key(cx, sy, cz);
        if self.g[l as usize].to_remove.remove(&key) {
            return;
        }
        let layer = self.create_data_layer(l, cx, sy, cz);
        let i = self.light_index(sy).expect("in range");
        self.col_or_insert(cx, cz).layers[l as usize][i] = Some(layer);
        if l == LightLayer::Sky {
            self.sky_on_node_added(cx, sy, cz);
        }
        self.mark_section_and_neighbors_affected(l, cx, sy, cz);
        self.g[l as usize].has_inconsistencies = true;
    }

    /// vanilla `createDataLayer` (Block: queued or empty; Sky: queued, 15/0 above the top
    /// section, else a repeat of the bottom row of the first stored section above).
    fn create_data_layer(&mut self, l: LightLayer, cx: i32, sy: i32, cz: i32) -> DataLayer {
        let i = self.light_index(sy).expect("in range");
        let lowest = self.current_lowest_y;
        let first = self.min_light_section();
        let col = self.col_or_insert(cx, cz);
        // The queued object becomes the stored layer (vanilla shares the instance).
        if let Some(q) = col.queued[l as usize][i].as_mut()
            && let Queued::Data(_) = q
            && let Queued::Data(d) = std::mem::replace(q, Queued::Adopted)
        {
            return d;
        }
        if l == LightLayer::Block {
            return DataLayer::new();
        }
        let top = col.sky_top.unwrap_or(lowest);
        if top == lowest || sy >= top {
            return if col.light_on { DataLayer::filled(15) } else { DataLayer::new() };
        }
        let start = (sy + 1 - first) as usize;
        match col.layers[1].iter().skip(start).flatten().next() {
            Some(d) => d.repeat_first_layer(),
            None => DataLayer::new(),
        }
    }

    // vanilla: SkyLightSectionStorage.onNodeAdded
    fn sky_on_node_added(&mut self, cx: i32, sy: i32, cz: i32) {
        if self.current_lowest_y > sy {
            self.current_lowest_y = sy;
        }
        let lowest = self.current_lowest_y;
        let c = self.col_or_insert(cx, cz);
        let old_top = c.sky_top.unwrap_or(lowest);
        if old_top < sy + 1 {
            c.sky_top = Some(sy + 1);
        }
    }

    // vanilla: SkyLightSectionStorage.onNodeRemoved
    fn sky_on_node_removed(&mut self, cx: i32, sy: i32, cz: i32) {
        let lowest = self.current_lowest_y;
        let Some(c) = self.col(cx, cz) else {
            return;
        };
        if c.sky_top.unwrap_or(lowest) != sy + 1 {
            return;
        }
        let mut y = sy;
        while !self.storing(LightLayer::Sky, cx, y, cz) && y >= lowest {
            y -= 1;
        }
        let storing = self.storing(LightLayer::Sky, cx, y, cz);
        if let Some(c) = self.col_mut(cx, cz) {
            c.sky_top = if storing { Some(y + 1) } else { None };
        }
    }

    /// vanilla `markNewInconsistencies`.
    fn mark_new_inconsistencies(&mut self, l: LightLayer) {
        let li = l as usize;
        if !self.g[li].has_inconsistencies {
            return;
        }
        self.g[li].has_inconsistencies = false;
        let to_remove: Vec<i64> = self.g[li].to_remove.drain().collect();
        for &key in &to_remove {
            let (cx, sy, cz) = unpack_section(key);
            let Some(i) = self.light_index(sy) else { continue };
            let Some(c) = self.col_mut(cx, cz) else { continue };
            let queued = c.queued[li][i].take();
            let stored = c.layers[li][i].take();
            if c.retain {
                let keep = match queued {
                    Some(Queued::Data(d)) => Some(d),
                    Some(Queued::Adopted) | None => stored,
                };
                if let Some(d) = keep {
                    c.queued[li][i] = Some(Queued::Data(d));
                }
            }
            if c.queued[li][i].is_some() {
                self.g[li].queued_keys.insert(key);
            } else {
                self.g[li].queued_keys.remove(&key);
            }
        }
        for &key in &to_remove {
            if l == LightLayer::Sky {
                let (cx, sy, cz) = unpack_section(key);
                self.sky_on_node_removed(cx, sy, cz);
            }
        }
        let queued: Vec<i64> = self.g[li].queued_keys.iter().copied().collect();
        for key in queued {
            let (cx, sy, cz) = unpack_section(key);
            let Some(i) = self.light_index(sy) else {
                self.g[li].queued_keys.remove(&key);
                continue;
            };
            let Some(c) = self.col_mut(cx, cz) else {
                self.g[li].queued_keys.remove(&key);
                continue;
            };
            if c.layers[li][i].is_some() {
                match c.queued[li][i].take() {
                    Some(Queued::Data(d)) => c.layers[li][i] = Some(d),
                    Some(Queued::Adopted) | None => {}
                }
                self.g[li].queued_keys.remove(&key);
            }
        }
        for key in to_remove {
            let (cx, _, cz) = unpack_section(key);
            if self.col(cx, cz).is_some_and(Column::is_unused) {
                self.cols.remove(column_key(cx, cz));
            }
        }
    }

    /// vanilla `queueSectionData(layer, pos, data)` (light read from disk; `None` clears).
    pub fn queue_section_data(&mut self, l: LightLayer, cx: i32, sy: i32, cz: i32, data: Option<DataLayer>) {
        if l == LightLayer::Sky && !self.has_sky {
            return;
        }
        let Some(i) = self.light_index(sy) else { return };
        let key = section_key(cx, sy, cz);
        match data {
            Some(d) => {
                self.col_or_insert(cx, cz).queued[l as usize][i] = Some(Queued::Data(d));
                self.g[l as usize].queued_keys.insert(key);
                self.g[l as usize].has_inconsistencies = true;
            }
            None => {
                if let Some(c) = self.col_mut(cx, cz) {
                    c.queued[l as usize][i] = None;
                }
                self.g[l as usize].queued_keys.remove(&key);
            }
        }
    }

    /// vanilla `retainData(pos, retain)`.
    pub fn retain_data(&mut self, pos: ChunkPos, retain: bool) {
        if retain {
            self.col_or_insert(pos.x, pos.z).retain = true;
        } else if let Some(c) = self.col_mut(pos.x, pos.z) {
            c.retain = false;
        }
    }

    fn light_on(&self, cx: i32, cz: i32) -> bool {
        self.col(cx, cz).is_some_and(|c| c.light_on)
    }

    fn set_light_on(&mut self, cx: i32, cz: i32, on: bool) {
        if on {
            self.col_or_insert(cx, cz).light_on = true;
        } else if let Some(c) = self.col_mut(cx, cz) {
            c.light_on = false;
        }
    }

    /// vanilla `LevelLightEngine.setLightEnabled` (block: flag; sky: flag + fill fully-lit
    /// empty layers with 15).
    pub fn set_light_enabled(&mut self, pos: ChunkPos, enable: bool) {
        self.set_light_on(pos.x, pos.z, enable);
        if !(enable && self.has_sky) {
            return;
        }
        // vanilla: SkyLightEngine.setLightEnabled
        let sources = self.sources(pos.x, pos.z).unwrap_or(&self.empty_sources);
        let highest_non_source_y = sources.highest_lowest_source_y().wrapping_sub(1);
        let lowest_fully_source_section_y = (highest_non_source_y >> 4).wrapping_add(1);
        let top = self.top_section_y(pos.x, pos.z);
        let bottom = self.current_lowest_y.max(lowest_fully_source_section_y);
        let mut sy = top.wrapping_sub(1);
        while sy >= bottom {
            if let Some(d) = self.layer_mut(LightLayer::Sky, pos.x, sy, pos.z)
                && d.is_empty()
            {
                d.fill(15);
            }
            sy -= 1;
        }
    }

    fn sources(&self, cx: i32, cz: i32) -> Option<&SkyLightSources> {
        self.col(cx, cz).and_then(|c| c.sources.as_deref())
    }

    fn top_section_y(&self, cx: i32, cz: i32) -> i32 {
        self.col(cx, cz).and_then(|c| c.sky_top).unwrap_or(self.current_lowest_y)
    }

    /// vanilla `SkyLightSectionStorage.isAboveData`.
    fn is_above_data(&self, cx: i32, sy: i32, cz: i32) -> bool {
        let top = self.top_section_y(cx, cz);
        top == self.current_lowest_y || sy >= top
    }

    /// vanilla `hasLightDataAtOrBelow`.
    #[inline]
    fn has_light_data_at_or_below(&self, sy: i32) -> bool {
        sy >= self.current_lowest_y
    }

    // ---- sky light sources (per chunk) ---------------------------------------------------

    /// vanilla `ChunkAccess.initializeLightSources()`: compute the chunk's sky light sources.
    pub fn initialize_sources(&mut self, chunk: &Chunk) {
        let t = self.t;
        let mut s = SkyLightSources::new(chunk.min_y);
        s.fill_from(t, chunk);
        self.col_or_insert(chunk.pos.x, chunk.pos.z).sources = Some(Box::new(s));
    }

    /// vanilla `ChunkSkyLightSources.update` for a changed block (local `x`/`z`, absolute `y`;
    /// `chunk` must already contain the new block).
    pub fn update_sources(&mut self, chunk: &Chunk, x: usize, y: i32, z: usize) -> bool {
        let t = self.t;
        let min_y = chunk.min_y;
        let c = self.col_or_insert(chunk.pos.x, chunk.pos.z);
        let s = c.sources.get_or_insert_with(|| Box::new(SkyLightSources::new(min_y)));
        s.update(t, chunk, x, y, z)
    }

    /// Forget a chunk's sky light sources (vanilla: they live in the unloaded chunk object).
    pub fn drop_sources(&mut self, pos: ChunkPos) {
        if let Some(c) = self.col_mut(pos.x, pos.z) {
            c.sources = None;
            if c.is_unused() {
                self.cols.remove(column_key(pos.x, pos.z));
            }
        }
    }

    /// The stored sky light sources of a chunk (diagnostics).
    pub fn sky_sources(&self, pos: ChunkPos) -> Option<&SkyLightSources> {
        self.sources(pos.x, pos.z)
    }

    // ---- LightEventListener ---------------------------------------------------------------

    /// vanilla `checkBlock(pos)`: queue a position whose light properties changed.
    pub fn check_block(&mut self, x: i32, y: i32, z: i32) {
        let n = pack(x, y, z);
        for &l in self.layers() {
            self.g[l as usize].to_check.insert(n);
        }
    }

    /// vanilla `hasLightWork()`.
    pub fn has_light_work(&self) -> bool {
        self.layers().iter().any(|&l| {
            let g = &self.g[l as usize];
            g.has_inconsistencies || !g.to_check.is_empty()
        }) || self.decrease.iter().any(|q| !q.is_empty())
            || self.increase.iter().any(|q| !q.is_empty())
    }

    /// vanilla `runLightUpdates()` (block engine, then sky engine). Returns the number of
    /// processed queue entries.
    pub fn run_updates<G: LightChunkGetter + ?Sized>(&mut self, getter: &G) -> usize {
        let mut count = self.run_layer(LightLayer::Block, getter);
        if self.has_sky {
            count += self.run_layer(LightLayer::Sky, getter);
        }
        count
    }

    fn run_layer<G: LightChunkGetter + ?Sized>(&mut self, l: LightLayer, getter: &G) -> usize {
        let mut nodes: Vec<i64> = self.g[l as usize].to_check.drain().collect();
        nodes.sort_unstable();
        let count = self.propagate_changes(l, &nodes, getter);
        self.mark_new_inconsistencies(l);
        count
    }

    /// First half of vanilla `LightEngine.runLightUpdates`: `checkNode` for each node in the
    /// given order, then `propagateDecreases` and `propagateIncreases` (whatever is already
    /// queued runs first). Returns the number of processed queue entries.
    fn propagate_changes<G: LightChunkGetter + ?Sized>(&mut self, l: LightLayer, nodes: &[i64], getter: &G) -> usize {
        let mut ctx = Ctx::new(getter);
        for &n in nodes {
            match l {
                LightLayer::Block => self.block_check_node(n, &mut ctx),
                LightLayer::Sky => self.sky_check_node(n, &mut ctx),
            }
        }
        let mut count = 0;
        while let Some((from, data)) = self.decrease[l as usize].pop_front() {
            match l {
                LightLayer::Block => self.block_propagate_decrease(from, data, &mut ctx),
                LightLayer::Sky => self.sky_propagate_decrease(from, data),
            }
            count += 1;
        }
        while let Some((from, data)) = self.increase[l as usize].pop_front() {
            let (x, y, z) = unpack(from);
            let mut from_level = self.get_stored(l, x, y, z);
            let target = entry::level(data);
            if entry::from_emission(data) && from_level < target {
                self.set_stored(l, x, y, z, target);
                from_level = target;
            }
            if from_level == target {
                match l {
                    LightLayer::Block => self.block_propagate_increase(from, data, from_level, &mut ctx),
                    LightLayer::Sky => self.sky_propagate_increase(from, data, from_level, &mut ctx),
                }
            }
            count += 1;
        }
        count
    }

    #[inline]
    fn enqueue_decrease(&mut self, l: LightLayer, node: i64, data: u64) {
        self.decrease[l as usize].push_back((node, data));
    }
    #[inline]
    fn enqueue_increase(&mut self, l: LightLayer, node: i64, data: u64) {
        self.increase[l as usize].push_back((node, data));
    }

    // vanilla: LightEngine.getState (absent chunk → bedrock)
    #[inline]
    fn state_at<G: LightChunkGetter + ?Sized>(&self, ctx: &mut Ctx<'_, G>, x: i32, y: i32, z: i32) -> StateLight {
        match ctx.chunk(x >> 4, z >> 4) {
            None => self.bedrock,
            Some(c) => *self.t.get(c.get_block((x & 15) as u32, y, (z & 15) as u32)),
        }
    }

    // ---- block light (BlockLightEngine) ---------------------------------------------------

    fn block_emission(&self, x: i32, z: i32, s: &StateLight) -> i32 {
        if s.emission > 0 && self.light_on(x >> 4, z >> 4) { s.emission as i32 } else { 0 }
    }

    fn block_check_node<G: LightChunkGetter + ?Sized>(&mut self, node: i64, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Block;
        let (x, y, z) = unpack(node);
        if !self.storing(l, x >> 4, y >> 4, z >> 4) {
            return;
        }
        let s = self.state_at(ctx, x, y, z);
        let emission = self.block_emission(x, z, &s);
        let old = self.get_stored(l, x, y, z);
        if emission < old {
            self.set_stored(l, x, y, z, 0);
            self.enqueue_decrease(LightLayer::Block, node, entry::decrease_all_directions(old));
        } else {
            self.enqueue_decrease(LightLayer::Block, node, pull_light_in_entry());
        }
        if emission > 0 {
            self.enqueue_increase(LightLayer::Block, node, entry::increase_light_from_emission(emission, s.empty_shape()));
        }
    }

    fn block_propagate_increase<G: LightChunkGetter + ?Sized>(&mut self, from: i64, data: u64, from_level: i32, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Block;
        let (fx, fy, fz) = unpack(from);
        let mut from_state: Option<StateLight> = None;
        for (dir, &(dx, dy, dz)) in OFFSETS.iter().enumerate() {
            if !entry::propagates(data, dir) {
                continue;
            }
            let (tx, ty, tz) = (fx + dx, fy + dy, fz + dz);
            let Some(to_level) = self.stored_level(l, tx, ty, tz) else { continue };
            let to_level = to_level as i32;
            if from_level - 1 <= to_level {
                continue;
            }
            let to_state = self.state_at(ctx, tx, ty, tz);
            let new_level = from_level - to_state.opacity();
            if new_level <= to_level {
                continue;
            }
            let fs =
                *from_state.get_or_insert_with(|| if entry::from_empty_shape(data) { self.air } else { self.state_at(ctx, fx, fy, fz) });
            if !self.t.shape_occludes(&fs, &to_state, dir) {
                self.set_stored(l, tx, ty, tz, new_level);
                if new_level > 1 {
                    self.enqueue_increase(
                        LightLayer::Block,
                        pack(tx, ty, tz),
                        entry::increase_skip_one_direction(new_level, to_state.empty_shape(), props::opposite(dir)),
                    );
                }
            }
        }
    }

    fn block_propagate_decrease<G: LightChunkGetter + ?Sized>(&mut self, from: i64, data: u64, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Block;
        let (fx, fy, fz) = unpack(from);
        let old_from = entry::level(data);
        for (dir, &(dx, dy, dz)) in OFFSETS.iter().enumerate() {
            if !entry::propagates(data, dir) {
                continue;
            }
            let (tx, ty, tz) = (fx + dx, fy + dy, fz + dz);
            let Some(to_level) = self.stored_level(l, tx, ty, tz) else { continue };
            let to_level = to_level as i32;
            if to_level == 0 {
                continue;
            }
            let to = pack(tx, ty, tz);
            // vanilla: toLevel <= oldFromLevel - 1
            if to_level < old_from {
                let to_state = self.state_at(ctx, tx, ty, tz);
                let emission = self.block_emission(tx, tz, &to_state);
                self.set_stored(l, tx, ty, tz, 0);
                if emission < to_level {
                    self.enqueue_decrease(LightLayer::Block, to, entry::decrease_skip_one_direction(to_level, props::opposite(dir)));
                }
                if emission > 0 {
                    self.enqueue_increase(LightLayer::Block, to, entry::increase_light_from_emission(emission, to_state.empty_shape()));
                }
            } else {
                self.enqueue_increase(LightLayer::Block, to, entry::increase_only_one_direction(to_level, false, props::opposite(dir)));
            }
        }
    }

    fn block_propagate_light_sources<G: LightChunkGetter + ?Sized>(&mut self, pos: ChunkPos, ctx: &mut Ctx<'_, G>) {
        self.set_light_on(pos.x, pos.z, true);
        let Some(chunk) = ctx.chunk(pos.x, pos.z) else { return };
        let t = self.t;
        let (bx, bz) = (pos.x << 4, pos.z << 4);
        for (si, section) in chunk.sections.iter().enumerate() {
            if section.has_only_air() || !maybe_has(&section.blocks, |v| t.get(BlockState(v)).emission != 0) {
                continue;
            }
            let by = (chunk.min_section_y() + si as i32) << 4;
            // vanilla: BlockScanUtils.findBlocksInSection (y, z, x order)
            for y in 0..16u32 {
                for z in 0..16u32 {
                    for x in 0..16u32 {
                        let s = t.get(section.get_block(x, y, z));
                        if s.emission != 0 {
                            self.enqueue_increase(
                                LightLayer::Block,
                                pack(bx + x as i32, by + y as i32, bz + z as i32),
                                entry::increase_light_from_emission(s.emission as i32, s.empty_shape()),
                            );
                        }
                    }
                }
            }
        }
    }

    // ---- sky light (SkyLightEngine) -------------------------------------------------------

    /// vanilla `SkyLightEngine.getLowestSourceY(x, z, default)`.
    fn lowest_source_y<G: LightChunkGetter + ?Sized>(&self, ctx: &mut Ctx<'_, G>, x: i32, z: i32, default: i32) -> i32 {
        let (cx, cz) = (x >> 4, z >> 4);
        if ctx.chunk(cx, cz).is_none() {
            return default;
        }
        let s = self.sources(cx, cz).unwrap_or(&self.empty_sources);
        s.lowest_source_y((x & 15) as usize, (z & 15) as usize)
    }

    fn sky_check_node<G: LightChunkGetter + ?Sized>(&mut self, node: i64, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Sky;
        let (x, y, z) = unpack(node);
        let (cx, sy, cz) = (x >> 4, y >> 4, z >> 4);
        let lowest = if self.light_on(cx, cz) { self.lowest_source_y(ctx, x, z, i32::MAX) } else { i32::MAX };
        if lowest != i32::MAX {
            self.update_sources_in_column(x, z, lowest, ctx);
        }
        if !self.storing(l, cx, sy, cz) {
            return;
        }
        if y >= lowest {
            self.enqueue_decrease(LightLayer::Sky, node, entry::decrease_skip_one_direction(15, UP));
            self.enqueue_increase(LightLayer::Sky, node, entry::increase_skip_one_direction(15, false, UP));
            return;
        }
        let old = self.get_stored(l, x, y, z);
        if old > 0 {
            self.set_stored(l, x, y, z, 0);
            self.enqueue_decrease(LightLayer::Sky, node, entry::decrease_all_directions(old));
        } else {
            self.enqueue_decrease(LightLayer::Sky, node, pull_light_in_entry());
        }
    }

    fn update_sources_in_column<G: LightChunkGetter + ?Sized>(&mut self, x: i32, z: i32, lowest: i32, ctx: &mut Ctx<'_, G>) {
        let world_bottom = self.current_lowest_y.wrapping_shl(4);
        self.remove_sources_below(x, z, lowest, world_bottom);
        self.add_sources_above(x, z, lowest, world_bottom, ctx);
    }

    fn remove_sources_below(&mut self, x: i32, z: i32, lowest: i32, world_bottom: i32) {
        if lowest <= world_bottom {
            return;
        }
        let l = LightLayer::Sky;
        let (cx, cz) = (x >> 4, z >> 4);
        let start_y = lowest - 1;
        let mut sy = start_y >> 4;
        while self.has_light_data_at_or_below(sy) {
            if self.storing(l, cx, sy, cz) {
                let bottom = sy << 4;
                let mut y = (bottom + 15).min(start_y);
                while y >= bottom {
                    if self.get_stored(l, x, y, z) != 15 {
                        return;
                    }
                    self.set_stored(l, x, y, z, 0);
                    let e = if y == lowest - 1 { entry::decrease_all_directions(15) } else { entry::decrease_skip_one_direction(15, UP) };
                    self.enqueue_decrease(LightLayer::Sky, pack(x, y, z), e);
                    y -= 1;
                }
            }
            sy -= 1;
        }
    }

    fn add_sources_above<G: LightChunkGetter + ?Sized>(&mut self, x: i32, z: i32, lowest: i32, world_bottom: i32, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Sky;
        let (cx, cz) = (x >> 4, z >> 4);
        let n = NEGATIVE_INFINITY;
        let neighbor_lowest = self
            .lowest_source_y(ctx, x - 1, z, n)
            .max(self.lowest_source_y(ctx, x + 1, z, n))
            .max(self.lowest_source_y(ctx, x, z - 1, n).max(self.lowest_source_y(ctx, x, z + 1, n)));
        let start_y = lowest.max(world_bottom);
        let mut sy = start_y >> 4;
        loop {
            if self.is_above_data(cx, sy, cz) {
                return;
            }
            if self.storing(l, cx, sy, cz) {
                let bottom = sy << 4;
                for y in bottom.max(start_y)..=bottom + 15 {
                    if self.get_stored(l, x, y, z) == 15 {
                        return;
                    }
                    self.set_stored(l, x, y, z, 15);
                    if y < neighbor_lowest || y == lowest {
                        self.enqueue_increase(LightLayer::Sky, pack(x, y, z), entry::increase_skip_one_direction(15, false, UP));
                    }
                }
            }
            sy += 1;
        }
    }

    fn sky_propagate_increase<G: LightChunkGetter + ?Sized>(&mut self, from: i64, data: u64, from_level: i32, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Sky;
        let (fx, fy, fz) = unpack(from);
        let mut from_state: Option<StateLight> = None;
        let empty_below = self.count_empty_sections_below_if_at_border(fx, fy, fz);
        for (dir, &(dx, dy, dz)) in OFFSETS.iter().enumerate() {
            if !entry::propagates(data, dir) {
                continue;
            }
            let (tx, ty, tz) = (fx + dx, fy + dy, fz + dz);
            let Some(to_level) = self.stored_level(l, tx, ty, tz) else { continue };
            let to_level = to_level as i32;
            if from_level - 1 <= to_level {
                continue;
            }
            let to_state = self.state_at(ctx, tx, ty, tz);
            let new_level = from_level - to_state.opacity();
            if new_level <= to_level {
                continue;
            }
            let fs =
                *from_state.get_or_insert_with(|| if entry::from_empty_shape(data) { self.air } else { self.state_at(ctx, fx, fy, fz) });
            if !self.t.shape_occludes(&fs, &to_state, dir) {
                self.set_stored(l, tx, ty, tz, new_level);
                if new_level > 1 {
                    self.enqueue_increase(
                        LightLayer::Sky,
                        pack(tx, ty, tz),
                        entry::increase_skip_one_direction(new_level, to_state.empty_shape(), props::opposite(dir)),
                    );
                }
                self.propagate_from_empty_sections(tx, ty, tz, dir, new_level, true, empty_below);
            }
        }
    }

    fn sky_propagate_decrease(&mut self, from: i64, data: u64) {
        let l = LightLayer::Sky;
        let (fx, fy, fz) = unpack(from);
        let empty_below = self.count_empty_sections_below_if_at_border(fx, fy, fz);
        let old_from = entry::level(data);
        for (dir, &(dx, dy, dz)) in OFFSETS.iter().enumerate() {
            if !entry::propagates(data, dir) {
                continue;
            }
            let (tx, ty, tz) = (fx + dx, fy + dy, fz + dz);
            let Some(to_level) = self.stored_level(l, tx, ty, tz) else { continue };
            let to_level = to_level as i32;
            if to_level == 0 {
                continue;
            }
            // vanilla: toLevel <= oldFromLevel - 1
            if to_level < old_from {
                self.set_stored(l, tx, ty, tz, 0);
                self.enqueue_decrease(
                    LightLayer::Sky,
                    pack(tx, ty, tz),
                    entry::decrease_skip_one_direction(to_level, props::opposite(dir)),
                );
                self.propagate_from_empty_sections(tx, ty, tz, dir, to_level, false, empty_below);
            } else {
                self.enqueue_increase(
                    LightLayer::Sky,
                    pack(tx, ty, tz),
                    entry::increase_only_one_direction(to_level, false, props::opposite(dir)),
                );
            }
        }
    }

    // vanilla: SkyLightEngine.countEmptySectionsBelowIfAtBorder
    fn count_empty_sections_below_if_at_border(&self, x: i32, y: i32, z: i32) -> i32 {
        if y & 15 != 0 {
            return 0;
        }
        let (lx, lz) = (x & 15, z & 15);
        if !(lx == 0 || lx == 15 || lz == 0 || lz == 15) {
            return 0;
        }
        let (cx, sy, cz) = (x >> 4, y >> 4, z >> 4);
        let mut n = 0;
        while !self.storing(LightLayer::Sky, cx, sy - n - 1, cz) && self.has_light_data_at_or_below(sy - n - 1) {
            n += 1;
        }
        n
    }

    // vanilla: SkyLightEngine.propagateFromEmptySections
    #[allow(clippy::too_many_arguments)]
    fn propagate_from_empty_sections(&mut self, x: i32, y: i32, z: i32, dir: usize, level: i32, increase: bool, empty_below: i32) {
        if empty_below == 0 {
            return;
        }
        let (lx, lz) = (x & 15, z & 15);
        let crossed = match dir {
            NORTH => lz == 15,
            SOUTH => lz == 0,
            WEST => lx == 15,
            EAST => lx == 0,
            _ => false,
        };
        if !crossed {
            return;
        }
        let l = LightLayer::Sky;
        let (cx, cz) = (x >> 4, z >> 4);
        let mut sy = (y >> 4) - 1;
        let bottom = sy - empty_below + 1;
        let back = props::opposite(dir);
        while sy >= bottom {
            if self.storing(l, cx, sy, cz) {
                let min_y = sy << 4;
                for ly in (0..16).rev() {
                    let by = min_y + ly;
                    if increase {
                        self.set_stored(l, x, by, z, level);
                        if level > 1 {
                            self.enqueue_increase(LightLayer::Sky, pack(x, by, z), entry::increase_skip_one_direction(level, true, back));
                        }
                    } else {
                        self.set_stored(l, x, by, z, 0);
                        self.enqueue_decrease(LightLayer::Sky, pack(x, by, z), entry::decrease_skip_one_direction(level, back));
                    }
                }
            }
            sy -= 1;
        }
    }

    fn sky_propagate_light_sources<G: LightChunkGetter + ?Sized>(&mut self, pos: ChunkPos, ctx: &mut Ctx<'_, G>) {
        let l = LightLayer::Sky;
        self.set_light_on(pos.x, pos.z, true);
        let empty = &self.empty_sources;
        let src = |s: Option<&SkyLightSources>| s.unwrap_or(empty).clone();
        // vanilla reads the neighbours' sources through getChunkForLighting (absent → empty)
        let visible = |ctx: &mut Ctx<'_, G>, x: i32, z: i32| ctx.chunk(x, z).is_some();
        let pick = |me: &Self, ctx: &mut Ctx<'_, G>, x: i32, z: i32| {
            if visible(ctx, x, z) { src(me.sources(x, z)) } else { me.empty_sources.clone() }
        };
        let sources = pick(self, ctx, pos.x, pos.z);
        let north = pick(self, ctx, pos.x, pos.z - 1);
        let south = pick(self, ctx, pos.x, pos.z + 1);
        let west = pick(self, ctx, pos.x - 1, pos.z);
        let east = pick(self, ctx, pos.x + 1, pos.z);
        let top = self.top_section_y(pos.x, pos.z);
        let bottom = self.current_lowest_y;
        let (min_x, min_z) = (pos.x << 4, pos.z << 4);
        let mut sy = top.wrapping_sub(1);
        while sy >= bottom {
            if self.storing(l, pos.x, sy, pos.z) {
                let sec_min = sy << 4;
                let sec_max = sec_min + 15;
                let mut sources_below = false;
                for z in 0..16usize {
                    for x in 0..16usize {
                        let lowest = sources.lowest_source_y(x, z);
                        if lowest > sec_max {
                            continue;
                        }
                        let n = if z == 0 { north.lowest_source_y(x, 15) } else { sources.lowest_source_y(x, z - 1) };
                        let s = if z == 15 { south.lowest_source_y(x, 0) } else { sources.lowest_source_y(x, z + 1) };
                        let w = if x == 0 { west.lowest_source_y(15, z) } else { sources.lowest_source_y(x - 1, z) };
                        let e = if x == 15 { east.lowest_source_y(0, z) } else { sources.lowest_source_y(x + 1, z) };
                        let neighbor = n.max(s).max(w.max(e));
                        // vanilla writes through getDataLayerToWrite (no affected-section marks)
                        let layer = self.layer_mut(l, pos.x, sy, pos.z).expect("storing");
                        let mut y = sec_max;
                        let stop = sec_min.max(lowest);
                        let mut enqueue: [i32; 16] = [0; 16];
                        let mut ne = 0;
                        while y >= stop {
                            layer.set(x, (y & 15) as usize, z, 15);
                            if y == lowest || y < neighbor {
                                enqueue[ne] = y;
                                ne += 1;
                            }
                            y -= 1;
                        }
                        for &y in &enqueue[..ne] {
                            self.enqueue_increase(
                                LightLayer::Sky,
                                pack(min_x + x as i32, y, min_z + z as i32),
                                entry::increase_sky_source_in_directions(y == lowest, y < n, y < s, y < w, y < e),
                            );
                        }
                        if lowest < sec_min {
                            sources_below = true;
                        }
                    }
                }
                if !sources_below {
                    return;
                }
            }
            sy -= 1;
        }
    }

    /// vanilla `LevelLightEngine.propagateLightSources(pos)`: enable light for the column and
    /// enqueue all of the chunk's block light sources and sky light sources.
    pub fn propagate_light_sources<G: LightChunkGetter + ?Sized>(&mut self, pos: ChunkPos, getter: &G) {
        let mut ctx = Ctx::new(getter);
        self.block_propagate_light_sources(pos, &mut ctx);
        if self.has_sky {
            self.sky_propagate_light_sources(pos, &mut ctx);
        }
    }

    // ---- reading ------------------------------------------------------------------------

    /// vanilla `LayerLightSectionStorage.getDataLayerData`: the layer vanilla would save/send
    /// (queued data first). `None` = no layer for this section.
    pub fn data_layer(&self, l: LightLayer, cx: i32, sy: i32, cz: i32) -> Option<&DataLayer> {
        if l == LightLayer::Sky && !self.has_sky {
            return None;
        }
        let i = self.light_index(sy)?;
        let c = self.col(cx, cz)?;
        match &c.queued[l as usize][i] {
            Some(Queued::Data(d)) => Some(d),
            _ => c.layers[l as usize][i].as_ref(),
        }
    }

    /// vanilla `getLightValue(pos)` of a layer (as seen by gameplay).
    pub fn light_value(&self, l: LightLayer, x: i32, y: i32, z: i32) -> u8 {
        match l {
            LightLayer::Block => self.stored_level(LightLayer::Block, x, y, z).unwrap_or(0),
            LightLayer::Sky => {
                if !self.has_sky {
                    return 0;
                }
                // vanilla: SkyLightSectionStorage.getLightValue(node, false)
                let (cx, mut sy, cz) = (x >> 4, y >> 4, z >> 4);
                let top = self.top_section_y(cx, cz);
                if top == self.current_lowest_y || sy >= top {
                    return 15;
                }
                let mut ly = y & 15;
                let mut layer = self.layer(LightLayer::Sky, cx, sy, cz);
                if layer.is_none() {
                    ly = 0;
                    while layer.is_none() {
                        sy += 1;
                        if sy >= top {
                            return 15;
                        }
                        layer = self.layer(LightLayer::Sky, cx, sy, cz);
                    }
                }
                layer.map_or(15, |d| d.get((x & 15) as usize, ly as usize, (z & 15) as usize))
            }
        }
    }

    /// vanilla `LevelLightEngine.getRawBrightness(pos, skyDampen)`.
    pub fn raw_brightness(&self, x: i32, y: i32, z: i32, sky_dampen: i32) -> i32 {
        let sky = if self.has_sky { self.light_value(LightLayer::Sky, x, y, z) as i32 - sky_dampen } else { 0 };
        let block = self.light_value(LightLayer::Block, x, y, z) as i32;
        block.max(sky)
    }

    /// vanilla `lightOnInColumn`.
    pub fn light_on_in_column(&self, pos: ChunkPos) -> bool {
        self.light_on(pos.x, pos.z)
    }

    /// Drain `sectionsAffectedByLightUpdates` of a layer (vanilla forwards them to
    /// `ChunkSource.onLightUpdate` → `ChunkHolder.sectionLightChanged`). Sorted.
    pub fn take_affected_sections(&mut self, l: LightLayer) -> Vec<(i32, i32, i32)> {
        let li = l as usize;
        let keys = std::mem::take(&mut self.g[li].dirty_cols);
        let min = self.min_light_section();
        let mut set: Set<i64> = Set::default();
        for key in keys {
            let Some(c) = self.cols.get_mut(key) else { continue };
            if !c.dirty[li] {
                continue;
            }
            c.dirty[li] = false;
            let (cx, cz) = (key as i32, (key >> 32) as i32);
            for (i, m) in c.affected[li].iter_mut().enumerate() {
                let mut mask = std::mem::take(m);
                let sy = min + i as i32;
                while mask != 0 {
                    let b = mask.trailing_zeros() as i32;
                    mask &= mask - 1;
                    set.insert(section_key(cx + b / 9 - 1, sy + (b / 3) % 3 - 1, cz + b % 3 - 1));
                }
            }
        }
        // columns kept only for their pending affected bits (e.g. unloaded chunks) can go now
        let mut drop = Vec::new();
        for &k in &set {
            let (cx, _, cz) = unpack_section(k);
            let key = column_key(cx, cz);
            if self.cols.get(key).is_some_and(Column::is_unused) {
                drop.push(key);
            }
        }
        for key in drop {
            self.cols.remove(key);
        }
        let mut v: Vec<(i32, i32, i32)> = set.into_iter().map(unpack_section).collect();
        v.sort_unstable();
        v
    }

    /// Number of columns with engine state (diagnostics).
    pub fn column_count(&self) -> usize {
        self.cols.len()
    }

    /// Light layers held (diagnostics): `[block, sky]` × (with a 2 KiB array, without one).
    pub fn layer_stats(&self) -> [(usize, usize); 2] {
        let mut out = [(0, 0); 2];
        for c in self.cols.values() {
            for (l, o) in out.iter_mut().enumerate() {
                for d in c.layers[l].iter().flatten() {
                    if d.raw().is_some() { o.0 += 1 } else { o.1 += 1 }
                }
            }
        }
        out
    }

    /// Remove every trace of a column (sources, flags, queued data, layers, states) without
    /// touching neighbours. Used by the parallel tile driver; not a vanilla operation.
    pub(crate) fn take_column(&mut self, cx: i32, cz: i32) -> Option<ColumnHandle> {
        self.cols.remove(column_key(cx, cz)).map(ColumnHandle)
    }
    pub(crate) fn put_column(&mut self, cx: i32, cz: i32, c: ColumnHandle) {
        self.cols.insert(column_key(cx, cz), c.0);
    }
    /// Move every column of `other` into `self` (parallel driver).
    pub(crate) fn absorb_columns(&mut self, other: &mut LevelLight) {
        for (key, c) in other.cols.drain() {
            self.cols.insert(key, c);
        }
    }
    pub(crate) fn empty_like(&self) -> LevelLight {
        LevelLight {
            min_section: self.min_section,
            section_count: self.section_count,
            has_sky: self.has_sky,
            t: self.t,
            cols: Columns::default(),
            g: [LayerGlobal::default(), LayerGlobal::default()],
            current_lowest_y: self.current_lowest_y,
            decrease: [VecDeque::new(), VecDeque::new()],
            increase: [VecDeque::new(), VecDeque::new()],
            empty_sources: self.empty_sources.clone(),
            bedrock: self.bedrock,
            air: self.air,
        }
    }
    /// Merge the per-layer bookkeeping of a sub-engine (dirty column lists) into `self`.
    pub(crate) fn absorb_globals(&mut self, other: &mut LevelLight) {
        for li in 0..2 {
            let dirty = std::mem::take(&mut other.g[li].dirty_cols);
            self.g[li].dirty_cols.extend(dirty);
            debug_assert!(other.g[li].to_check.is_empty() && other.g[li].to_remove.is_empty());
        }
    }
}

/// Bits of the 27 sections `SectionPos.aroundAndAtBlockPos` reports for a block at local
/// coordinates (only neighbours across the faces/edges/corners the block touches).
#[inline]
fn around_mask(lx: usize, ly: usize, lz: usize) -> u32 {
    #[inline]
    fn axis(l: usize) -> u32 {
        0b010 | u32::from(l == 0) | (u32::from(l == 15) << 2)
    }
    AROUND[((axis(lx) << 6) | (axis(ly) << 3) | axis(lz)) as usize]
}

static AROUND: [u32; 512] = {
    let mut t = [0u32; 512];
    let mut i = 0;
    while i < 512 {
        let (xm, ym, zm) = ((i >> 6) & 7, (i >> 3) & 7, i & 7);
        let mut m = 0u32;
        let mut a = 0;
        while a < 3 {
            let mut b = 0;
            while b < 3 {
                let mut c = 0;
                while c < 3 {
                    if (xm >> a) & 1 == 1 && (ym >> b) & 1 == 1 && (zm >> c) & 1 == 1 {
                        m |= 1 << (a * 9 + b * 3 + c);
                    }
                    c += 1;
                }
                b += 1;
            }
            a += 1;
        }
        t[i] = m;
        i += 1;
    }
    t
};

/// vanilla `PalettedContainer.maybeHas`: palette test (always true for the global palette).
fn maybe_has(c: &mc_world::BlockContainer, pred: impl Fn(u16) -> bool) -> bool {
    match c.storage() {
        mc_world::palette::Storage::Single(v) => pred(*v),
        mc_world::palette::Storage::Indirect { palette, .. } => palette.iter().any(|&v| pred(v)),
        mc_world::palette::Storage::Direct { .. } => true,
    }
}

/// An owned column moved between engines (parallel driver).
pub(crate) struct ColumnHandle(Column);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_roundtrip() {
        for &(x, y, z) in &[(0, 0, 0), (-1, -65, -1), (29_999_999, 2047, -30_000_000), (-30_000_000, -2048, 5)] {
            assert_eq!(unpack(pack(x, y, z)), (x, y, z));
        }
        for &(x, y, z) in &[(0, 0, 0), (-1, -5, -1), (1_875_000, 127, -1_875_000)] {
            assert_eq!(unpack_section(section_key(x, y, z)), (x, y, z));
        }
        assert_eq!(unpack(offset(pack(0, 0, 0), props::DOWN)), (0, -1, 0));
        assert_eq!(unpack(offset(pack(0, 0, 0), EAST)), (1, 0, 0));
        assert_eq!(unpack(offset(pack(0, 0, 0), WEST)), (-1, 0, 0));
        assert_eq!(unpack(offset(pack(0, 0, 0), SOUTH)), (0, 0, 1));
        let _ = offset(pack(0, 0, 0), UP);
    }
}
