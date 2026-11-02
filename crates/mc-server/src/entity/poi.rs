//! vanilla `PoiManager` / `PoiSection` / `PoiRecord`: points of interest per chunk section with
//! tickets (job sites, beds, bells, …), queries in vanilla order, the village-distance tracker
//! (`sectionsToVillage`), and `<dimension>/poi/r.x.z.mca` persistence through mc-anvil.
//!
//! * Records come from blocks: `Level.updatePOIOnBlockStateChange` ([`on_block_state_change`]),
//!   and on chunk load `PoiManager.checkConsistencyWithBlocks` ([`on_chunk_loaded`]: invalid
//!   or missing sections are rebuilt from the chunk's blocks; worldgen-placed POIs therefore
//!   appear when the generated chunk becomes full, like vanilla's `WorldGenRegion.setBlock`
//!   hook).
//! * Query order: chunks by `ChunkPos.rangeClosed` (x fastest), sections bottom-up, types in
//!   registry order (vanilla: identity-hash order of type holders, i.e. arbitrary), records of a
//!   type in `java.util.HashSet` order (`BlockPos.hashCode` buckets, capacity history kept).
//! * I/O: a chunk's POI column is read when the chunk becomes full (synchronously, only if its
//!   region file exists) or on first query (vanilla `getOrLoad` reads synchronously too);
//!   dirty columns are written by a background writer on autosave / unload / stop.
//!
//! OWNERSHIP: agent A2 (villagers / brain AI).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mc_data::BlockState;
use mc_protocol::types::BlockPos;
use parking_lot::Mutex;

use crate::game::ctx::Ctx;
use crate::game::level::Level;

/// POI type ids (= `minecraft:point_of_interest_type` registry ids = `mc_anvil::POI_TYPES`).
pub mod types {
    pub const ARMORER: u8 = 0;
    pub const BUTCHER: u8 = 1;
    pub const CARTOGRAPHER: u8 = 2;
    pub const CLERIC: u8 = 3;
    pub const FARMER: u8 = 4;
    pub const FISHERMAN: u8 = 5;
    pub const FLETCHER: u8 = 6;
    pub const LEATHERWORKER: u8 = 7;
    pub const LIBRARIAN: u8 = 8;
    pub const MASON: u8 = 9;
    pub const SHEPHERD: u8 = 10;
    pub const TOOLSMITH: u8 = 11;
    pub const WEAPONSMITH: u8 = 12;
    pub const HOME: u8 = 13;
    pub const MEETING: u8 = 14;
    pub const BEEHIVE: u8 = 15;
    pub const BEE_NEST: u8 = 16;
    pub const NETHER_PORTAL: u8 = 17;
    pub const LODESTONE: u8 = 18;
    pub const TEST_INSTANCE: u8 = 19;
    pub const LIGHTNING_ROD: u8 = 20;
    pub const COUNT: usize = 21;
}

pub fn type_name(t: u8) -> &'static str {
    mc_anvil::POI_TYPES.get(t as usize).map(|i| i.id).unwrap_or("minecraft:home")
}
pub fn max_tickets(t: u8) -> i32 {
    mc_anvil::POI_TYPES.get(t as usize).map(|i| i.max_tickets).unwrap_or(0)
}
pub fn valid_range(t: u8) -> i32 {
    mc_anvil::POI_TYPES.get(t as usize).map(|i| i.valid_range).unwrap_or(1)
}
pub fn type_by_name(n: &str) -> Option<u8> {
    let n = mc_registry::qualified(n);
    mc_anvil::POI_TYPES.iter().position(|i| i.id == n).map(|i| i as u8)
}

/// vanilla `PoiTypes.forState` as a table over every block state.
pub fn type_for_state(s: BlockState) -> Option<u8> {
    static TABLE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        (0..mc_data::BlockState::COUNT as u32)
            .map(|i| {
                let st = BlockState(i as u16);
                mc_anvil::poi_type_for_state(st).and_then(|p| type_by_name(p.id)).unwrap_or(u8::MAX)
            })
            .collect()
    });
    t.get(s.0 as usize).copied().filter(|v| *v != u8::MAX)
}

/// vanilla `PoiManager.Occupancy`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occupancy {
    HasSpace,
    IsOccupied,
    Any,
}

/// A POI as queries see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Poi {
    pub pos: BlockPos,
    pub ty: u8,
    pub free: i32,
}

impl Poi {
    pub fn has_space(&self) -> bool {
        self.free > 0
    }
    pub fn is_occupied(&self) -> bool {
        self.free != max_tickets(self.ty)
    }
    fn occupancy(&self, o: Occupancy) -> bool {
        match o {
            Occupancy::HasSpace => self.has_space(),
            Occupancy::IsOccupied => self.is_occupied(),
            Occupancy::Any => true,
        }
    }
}

#[derive(Clone, Debug)]
struct Rec {
    poi: Poi,
    /// insertion sequence (order inside a HashSet bucket)
    seq: u64,
}

#[derive(Clone, Debug)]
struct Section {
    valid: bool,
    recs: Vec<Rec>,
    /// per type: (java HashSet table capacity, live count); `None` = no set created yet
    sets: [Option<(u32, u32)>; types::COUNT],
}

impl Section {
    fn new(valid: bool) -> Section {
        Section { valid, recs: Vec::new(), sets: [None; types::COUNT] }
    }
    fn find(&self, pos: BlockPos) -> Option<usize> {
        self.recs.iter().position(|r| r.poi.pos == pos)
    }
    /// vanilla PoiSection.add(record): false if the same type is already there
    fn add(&mut self, poi: Poi, seq: u64) -> bool {
        if let Some(i) = self.find(poi.pos) {
            if self.recs[i].poi.ty == poi.ty {
                return false;
            }
            tracing::warn!("POI data mismatch: already registered at {:?}", poi.pos);
            let old = self.recs.remove(i);
            if let Some((_, n)) = &mut self.sets[old.poi.ty as usize] {
                *n -= 1;
            }
        }
        let set = self.sets[poi.ty as usize].get_or_insert((16, 0));
        set.1 += 1;
        // java HashMap: resize when ++size > threshold (capacity × 0.75)
        if set.1 > set.0 * 3 / 4 {
            set.0 *= 2;
        }
        self.recs.push(Rec { poi, seq });
        true
    }
    fn remove(&mut self, pos: BlockPos) -> Option<Poi> {
        let i = self.find(pos)?;
        let r = self.recs.remove(i);
        if let Some((_, n)) = &mut self.sets[r.poi.ty as usize] {
            *n -= 1;
        }
        Some(r.poi)
    }
    /// vanilla getRecords(predicate, occupancy): by type, HashSet order inside a type
    fn records(&self, pred: &mut dyn FnMut(u8) -> bool, occ: Occupancy, out: &mut Vec<Poi>) {
        for t in 0..types::COUNT as u8 {
            let Some((cap, _)) = self.sets[t as usize] else { continue };
            if !pred(t) {
                continue;
            }
            let mut v: Vec<&Rec> = self.recs.iter().filter(|r| r.poi.ty == t).collect();
            v.sort_by_key(|r| (java_bucket(r.poi.pos, cap), r.seq));
            out.extend(v.into_iter().map(|r| r.poi).filter(|p| p.occupancy(occ)));
        }
    }
}

/// `java.util.HashMap` bucket of a `BlockPos` key in a table of `cap` entries.
fn java_bucket(p: BlockPos, cap: u32) -> u32 {
    // Vec3i.hashCode: (y + z * 31) * 31 + x
    let h = p.y.wrapping_add(p.z.wrapping_mul(31)).wrapping_mul(31).wrapping_add(p.x) as u32;
    (h ^ (h >> 16)) & (cap - 1)
}

fn section_key(x: i32, y: i32, z: i32) -> (i32, i32, i32) {
    (x, y, z)
}

/// vanilla `BlockPos.asLong` (cache keys of behaviours)
pub fn pos_key(p: BlockPos) -> i64 {
    ((p.x as i64 & 0x3FFFFFF) << 38) | ((p.z as i64 & 0x3FFFFFF) << 12) | (p.y as i64 & 0xFFF)
}

/// A pending background write (column → NBT; `None` = clear).
type Pending = Arc<Mutex<HashMap<(i32, i32), Option<mc_nbt::Compound>>>>;

/// Per-level POI state (vanilla `PoiManager`).
#[derive(Default)]
pub struct PoiManager {
    /// loaded sections (`None` value = loaded and empty)
    sections: HashMap<(i32, i32, i32), Option<Section>>,
    /// chunk columns whose stored data has been read
    columns: HashSet<(i32, i32)>,
    dirty: HashSet<(i32, i32)>,
    seq: u64,
    storage: Option<Arc<mc_anvil::RegionStorage>>,
    /// region files known to exist (None = not scanned yet)
    regions: Option<HashSet<(i32, i32)>>,
    pending: Pending,
    writer: Option<std::sync::mpsc::Sender<WriterJob>>,
    /// tag bitsets (lazily from the data pack): `#village`, `#acquirable_job_site`
    tags: Option<(u32, u32)>,
    /// village-center sections (an occupied `#village` POI) for `sectionsToVillage`
    centers: HashSet<(i32, i32, i32)>,
    centers_dirty: HashSet<(i32, i32, i32)>,
}

enum WriterJob {
    Write((i32, i32)),
    Flush(std::sync::mpsc::Sender<()>),
}

impl PoiManager {
    fn storage(&mut self, level_storage: Option<&Arc<mc_anvil::RegionStorage>>) -> Option<Arc<mc_anvil::RegionStorage>> {
        if self.storage.is_none() {
            let ls = level_storage?;
            let dir = ls.directory().parent()?.join("poi");
            self.storage = Some(Arc::new(mc_anvil::RegionStorage::with_options(dir, ls.options().clone())));
        }
        self.storage.clone()
    }
    fn region_exists(&mut self, cx: i32, cz: i32) -> bool {
        if self.regions.is_none() {
            let mut set = HashSet::new();
            if let Some(s) = &self.storage
                && let Ok(rd) = std::fs::read_dir(s.directory())
            {
                for e in rd.flatten() {
                    if let Some((x, z)) = mc_anvil::parse_region_name(&e.path()) {
                        set.insert((x, z));
                    }
                }
            }
            self.regions = Some(set);
        }
        self.regions.as_ref().is_some_and(|r| r.contains(&(cx >> 5, cz >> 5)))
    }
    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
    fn mark_dirty(&mut self, sx: i32, sy: i32, sz: i32) {
        self.dirty.insert((sx, sz));
        self.centers_dirty.insert(section_key(sx, sy, sz));
    }
    /// Read the stored column if not loaded yet (vanilla getOrLoad → readColumn).
    fn load_column(&mut self, level_storage: Option<&Arc<mc_anvil::RegionStorage>>, cx: i32, cz: i32) {
        if !self.columns.insert((cx, cz)) {
            return;
        }
        let Some(storage) = self.storage(level_storage) else { return };
        // an in-flight write wins over the disk
        let pending = self.pending.lock().get(&(cx, cz)).cloned();
        let nbt = match pending {
            Some(p) => p,
            None => {
                if !self.region_exists(cx, cz) {
                    return;
                }
                match storage.read(cx, cz) {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::error!("Failed to read POI chunk {cx},{cz}: {e}");
                        None
                    }
                }
            }
        };
        let Some(nbt) = nbt else { return };
        let chunk = match mc_anvil::PoiChunk::from_nbt(&nbt) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("Unreadable POI chunk {cx},{cz}: {e}");
                return;
            }
        };
        for (sy, sec) in &chunk.sections {
            let mut s = Section::new(sec.valid);
            for r in &sec.records {
                let Some(ty) = type_by_name(&r.poi_type) else {
                    tracing::warn!("unknown POI type {} at {:?}", r.poi_type, r.pos);
                    continue;
                };
                let p = BlockPos::new(r.pos[0], r.pos[1], r.pos[2]);
                if (p.x >> 4, p.y >> 4, p.z >> 4) != (cx, *sy, cz) {
                    continue;
                }
                let free = r.free_tickets.clamp(0, max_tickets(ty).max(0));
                let seq = self.next_seq();
                s.add(Poi { pos: p, ty, free }, seq);
            }
            self.sections.insert(section_key(cx, *sy, cz), Some(s));
            self.centers_dirty.insert(section_key(cx, *sy, cz));
        }
    }
    fn section_mut(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, x: i32, y: i32, z: i32) -> Option<&mut Section> {
        self.load_column(ls, x, z);
        self.sections.get_mut(&section_key(x, y, z)).and_then(|s| s.as_mut())
    }
    fn section(&self, x: i32, y: i32, z: i32) -> Option<&Section> {
        self.sections.get(&section_key(x, y, z)).and_then(|s| s.as_ref())
    }
    /// vanilla getOrCreate
    fn section_or_create(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, x: i32, y: i32, z: i32) -> &mut Section {
        self.load_column(ls, x, z);
        let e = self.sections.entry(section_key(x, y, z)).or_insert(None);
        e.get_or_insert_with(|| Section::new(true))
    }

    /// vanilla PoiManager.add(pos, type)
    pub fn add(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos, ty: u8) -> bool {
        let seq = self.next_seq();
        let (sx, sy, sz) = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
        let added = self.section_or_create(ls, sx, sy, sz).add(Poi { pos, ty, free: max_tickets(ty) }, seq);
        if added {
            tracing::debug!("Added POI of type {} @ {:?}", type_name(ty), pos);
            self.mark_dirty(sx, sy, sz);
        }
        added
    }
    /// vanilla PoiManager.remove(pos)
    pub fn remove(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos) {
        let (sx, sy, sz) = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
        if let Some(s) = self.section_mut(ls, sx, sy, sz) {
            if s.remove(pos).is_none() {
                tracing::error!("POI data mismatch: never registered at {pos:?}");
                return;
            }
            self.mark_dirty(sx, sy, sz);
        }
    }
    fn with_record<R>(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos, f: impl FnOnce(&mut Poi) -> R) -> Option<R> {
        let (sx, sy, sz) = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
        let s = self.section_mut(ls, sx, sy, sz)?;
        let i = s.find(pos)?;
        let r = f(&mut s.recs[i].poi);
        self.mark_dirty(sx, sy, sz);
        Some(r)
    }
    /// vanilla release(pos): returns a ticket (vanilla throws for unknown positions; mcrs logs)
    pub fn release(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos) -> bool {
        match self.with_record(ls, pos, |p| {
            if p.free >= max_tickets(p.ty) {
                false
            } else {
                p.free += 1;
                true
            }
        }) {
            Some(r) => r,
            None => {
                tracing::error!("POI never registered at {pos:?}");
                false
            }
        }
    }
    fn acquire(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos) -> bool {
        self.with_record(ls, pos, |p| {
            if p.free <= 0 {
                false
            } else {
                p.free -= 1;
                true
            }
        })
        .unwrap_or(false)
    }
    /// vanilla getType(pos)
    pub fn get_type(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos) -> Option<u8> {
        let (sx, sy, sz) = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
        let s = self.section_mut(ls, sx, sy, sz)?;
        s.find(pos).map(|i| s.recs[i].poi.ty)
    }
    /// vanilla getFreeTickets (debug)
    pub fn free_tickets(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, pos: BlockPos) -> i32 {
        let (sx, sy, sz) = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
        self.section_mut(ls, sx, sy, sz).and_then(|s| s.find(pos).map(|i| s.recs[i].poi.free)).unwrap_or(0)
    }
    /// vanilla getInRange(predicate, center, radius, occupancy) in vanilla order
    #[allow(clippy::too_many_arguments)]
    pub fn in_range(
        &mut self,
        ls: Option<&Arc<mc_anvil::RegionStorage>>,
        min_sy: i32,
        max_sy: i32,
        pred: &mut dyn FnMut(u8) -> bool,
        center: BlockPos,
        radius: i32,
        occ: Occupancy,
    ) -> Vec<Poi> {
        let cr = radius.div_euclid(16) + 1;
        let (ccx, ccz) = (center.x >> 4, center.z >> 4);
        let mut out = Vec::new();
        let r2 = (radius as i64 * radius as i64) as f64;
        for cz in (ccz - cr)..=(ccz + cr) {
            for cx in (ccx - cr)..=(ccx + cr) {
                self.load_column(ls, cx, cz);
                for sy in min_sy..=max_sy {
                    let Some(s) = self.section(cx, sy, cz) else { continue };
                    let mut v = Vec::new();
                    s.records(pred, occ, &mut v);
                    for p in v {
                        let (dx, dz) = ((p.pos.x - center.x).abs(), (p.pos.z - center.z).abs());
                        if dx <= radius && dz <= radius && super::ai::brain::memory::dist_sqr(p.pos, center) <= r2 {
                            out.push(p);
                        }
                    }
                }
            }
        }
        out
    }

    /// vanilla getInSquare (chunks z-outer / x-inner like `ChunkPos.rangeClosed`, sections bottom
    /// to top, then the square filter).
    #[allow(clippy::too_many_arguments)]
    pub fn in_square(
        &mut self,
        ls: Option<&Arc<mc_anvil::RegionStorage>>,
        min_sy: i32,
        max_sy: i32,
        pred: &mut dyn FnMut(u8) -> bool,
        center: BlockPos,
        radius: i32,
        occ: Occupancy,
    ) -> Vec<Poi> {
        let cr = radius.div_euclid(16) + 1;
        let (ccx, ccz) = (center.x >> 4, center.z >> 4);
        let mut out = Vec::new();
        for cz in (ccz - cr)..=(ccz + cr) {
            for cx in (ccx - cr)..=(ccx + cr) {
                self.load_column(ls, cx, cz);
                for sy in min_sy..=max_sy {
                    let Some(s) = self.section(cx, sy, cz) else { continue };
                    let mut v = Vec::new();
                    s.records(pred, occ, &mut v);
                    out.extend(v.into_iter().filter(|p| (p.pos.x - center.x).abs() <= radius && (p.pos.z - center.z).abs() <= radius));
                }
            }
        }
        out
    }

    /// vanilla checkConsistencyWithBlocks for every section of a chunk that became full.
    pub fn check_chunk(&mut self, ls: Option<&Arc<mc_anvil::RegionStorage>>, chunk: &mc_world::Chunk) {
        let (cx, cz) = (chunk.pos.x, chunk.pos.z);
        self.load_column(ls, cx, cz);
        let min_sy = chunk.min_section_y();
        for (i, sec) in chunk.sections.iter().enumerate() {
            let sy = min_sy + i as i32;
            let may = may_have_poi(sec);
            let key = section_key(cx, sy, cz);
            match self.sections.get(&key).and_then(|s| s.as_ref()).map(|s| s.valid) {
                Some(true) => {}
                Some(false) => {
                    // vanilla PoiSection.refresh: rebuild, keeping existing records (tickets)
                    let old = self.sections.get_mut(&key).and_then(|s| s.take()).unwrap_or_else(|| Section::new(false));
                    let mut s = Section::new(true);
                    if may {
                        for (pos, ty) in scan_section(sec, cx, sy, cz) {
                            let poi =
                                old.recs.iter().find(|r| r.poi.pos == pos).map(|r| r.poi).unwrap_or(Poi { pos, ty, free: max_tickets(ty) });
                            let seq = self.next_seq();
                            s.add(poi, seq);
                        }
                    }
                    self.sections.insert(key, Some(s));
                    self.mark_dirty(cx, sy, cz);
                }
                None => {
                    if may {
                        let found = scan_section(sec, cx, sy, cz);
                        let mut s = Section::new(true);
                        for (pos, ty) in found {
                            let seq = self.next_seq();
                            s.add(Poi { pos, ty, free: max_tickets(ty) }, seq);
                        }
                        self.sections.insert(key, Some(s));
                        self.mark_dirty(cx, sy, cz);
                    }
                }
            }
        }
    }

    /// Encode a column for saving (vanilla SectionStorage.writeChunk).
    fn encode_column(&self, cx: i32, cz: i32, min_sy: i32, max_sy: i32) -> Option<mc_nbt::Compound> {
        let mut chunk = mc_anvil::PoiChunk::new();
        let mut any = false;
        for sy in min_sy..=max_sy {
            let Some(s) = self.section(cx, sy, cz) else { continue };
            any = true;
            let mut recs: Vec<&Rec> = s.recs.iter().collect();
            recs.sort_by_key(|r| r.seq);
            chunk.sections.insert(
                sy,
                mc_anvil::PoiSection {
                    valid: s.valid,
                    records: recs
                        .into_iter()
                        .map(|r| mc_anvil::PoiRecord {
                            pos: [r.poi.pos.x, r.poi.pos.y, r.poi.pos.z],
                            poi_type: type_name(r.poi.ty).to_owned(),
                            free_tickets: r.poi.free,
                        })
                        .collect(),
                },
            );
        }
        any.then(|| chunk.to_nbt())
    }

    /// Write dirty columns (all, or only `only`) through the background writer; `forget` drops
    /// the columns from memory afterwards (chunk unload).
    pub fn save(
        &mut self,
        ls: Option<&Arc<mc_anvil::RegionStorage>>,
        min_sy: i32,
        max_sy: i32,
        only: Option<&[mc_world::ChunkPos]>,
        forget: bool,
    ) {
        let Some(storage) = self.storage(ls) else { return };
        let cols: Vec<(i32, i32)> = match only {
            Some(v) => v.iter().map(|p| (p.x, p.z)).collect(),
            None => self.dirty.iter().copied().collect(),
        };
        for (cx, cz) in cols {
            if self.dirty.remove(&(cx, cz)) {
                let nbt = self.encode_column(cx, cz, min_sy, max_sy);
                if nbt.is_some()
                    && let Some(r) = &mut self.regions
                {
                    r.insert((cx >> 5, cz >> 5));
                }
                self.pending.lock().insert((cx, cz), nbt);
                self.send(&storage, WriterJob::Write((cx, cz)));
            }
            if forget {
                self.columns.remove(&(cx, cz));
                for sy in min_sy..=max_sy {
                    self.sections.remove(&section_key(cx, sy, cz));
                    self.centers.remove(&section_key(cx, sy, cz));
                    self.centers_dirty.remove(&section_key(cx, sy, cz));
                }
            }
        }
    }

    fn send(&mut self, storage: &Arc<mc_anvil::RegionStorage>, job: WriterJob) {
        if self.writer.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<WriterJob>();
            let st = storage.clone();
            let pending = self.pending.clone();
            let spawned = std::thread::Builder::new().name("mcrs-poi-io".into()).spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        WriterJob::Write(col) => {
                            let data = pending.lock().get(&col).cloned();
                            if let Some(data) = data {
                                let r = match &data {
                                    Some(c) => st.write(col.0, col.1, c),
                                    None => st.clear(col.0, col.1),
                                };
                                if let Err(e) = r {
                                    tracing::error!("Failed to save POI chunk {},{}: {e}", col.0, col.1);
                                }
                                let mut p = pending.lock();
                                if p.get(&col) == Some(&data) {
                                    p.remove(&col);
                                }
                            }
                        }
                        WriterJob::Flush(done) => {
                            let _ = st.flush_all();
                            let _ = done.send(());
                        }
                    }
                }
            });
            match spawned {
                Ok(_) => self.writer = Some(tx),
                Err(e) => {
                    tracing::error!("cannot start the POI writer: {e}");
                    return;
                }
            }
        }
        if let Some(w) = &self.writer {
            let _ = w.send(job);
        }
    }

    /// Wait until every queued write is on disk (save-all flush / stop).
    pub fn flush(&mut self) {
        let Some(storage) = self.storage.clone() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        self.send(&storage, WriterJob::Flush(tx));
        let _ = rx.recv_timeout(std::time::Duration::from_secs(30));
    }

    fn tag_masks(&mut self, ctx_tags: Option<&mc_registry::TagPayload>) -> (u32, u32) {
        if let Some(t) = self.tags {
            return t;
        }
        let mut village = 0u32;
        let mut jobs = 0u32;
        if let Some(m) = ctx_tags.and_then(|t| t.get("minecraft:point_of_interest_type")) {
            let get = |k: &str| m.get(k).or_else(|| m.get(&format!("#{k}"))).cloned().unwrap_or_default();
            for id in get("minecraft:village") {
                village |= 1 << id;
            }
            for id in get("minecraft:acquirable_job_site") {
                jobs |= 1 << id;
            }
        }
        if village == 0 {
            // vanilla data pack values
            jobs = (1 << 13) - 1;
            village = jobs | (1 << types::HOME) | (1 << types::MEETING);
        }
        self.tags = Some((village, jobs));
        (village, jobs)
    }

    /// Recompute village centers of changed sections (vanilla DistanceTracker sources).
    fn update_centers(&mut self, village: u32) {
        for k in std::mem::take(&mut self.centers_dirty) {
            let is_center = self
                .sections
                .get(&k)
                .and_then(|s| s.as_ref())
                .is_some_and(|s| s.recs.iter().any(|r| village & (1 << r.poi.ty) != 0 && r.poi.is_occupied()));
            if is_center {
                self.centers.insert(k);
            } else {
                self.centers.remove(&k);
            }
        }
    }

    /// vanilla sectionsToVillage(sectionPos): Chebyshev distance in sections to the nearest
    /// loaded village-center section, capped at 7 (DistanceTracker levels > 6 are dropped).
    pub fn sections_to_village(&mut self, tags: Option<&mc_registry::TagPayload>, sx: i32, sy: i32, sz: i32) -> i32 {
        let (village, _) = self.tag_masks(tags);
        self.update_centers(village);
        let mut best = 7;
        for &(x, y, z) in &self.centers {
            let d = (x - sx).abs().max((y - sy).abs()).max((z - sz).abs());
            if d < best {
                best = d;
            }
        }
        best
    }

    /// `#acquirable_job_site` / `#village` membership
    pub fn is_acquirable_job(&mut self, tags: Option<&mc_registry::TagPayload>, t: u8) -> bool {
        self.tag_masks(tags).1 & (1 << t) != 0
    }
}

/// vanilla `LevelChunkSection.maybeHas(PoiTypes::hasPoi)`: palette entries (global palette: true)
fn may_have_poi(sec: &mc_world::ChunkSection) -> bool {
    match sec.blocks.storage() {
        mc_world::palette::Storage::Single(v) => type_for_state(BlockState(*v)).is_some(),
        mc_world::palette::Storage::Indirect { palette, .. } => palette.iter().any(|v| type_for_state(BlockState(*v)).is_some()),
        mc_world::palette::Storage::Direct { .. } => true,
    }
}

/// vanilla updateFromSection: every POI block of the section in `SectionPos.blocksInside`
/// (`BlockPos.betweenClosed`) order: x fastest, then y, then z.
fn scan_section(sec: &mc_world::ChunkSection, cx: i32, sy: i32, cz: i32) -> Vec<(BlockPos, u8)> {
    let mut out = Vec::new();
    for z in 0..16u32 {
        for y in 0..16u32 {
            for x in 0..16u32 {
                if let Some(t) = type_for_state(sec.get_block(x, y, z)) {
                    out.push((BlockPos::new(cx * 16 + x as i32, sy * 16 + y as i32, cz * 16 + z as i32), t));
                }
            }
        }
    }
    out
}

// ---- level-level entry points (hooks) -------------------------------------------------------------

/// vanilla `ServerLevel.updatePOIOnBlockStateChange` (called from `Level.setBlock`).
pub fn on_block_state_change(level: &mut Level, pos: BlockPos, old: BlockState, new: BlockState) {
    let (a, b) = (type_for_state(old), type_for_state(new));
    if a == b {
        return;
    }
    let ls = level.storage.clone();
    if a.is_some() {
        level.poi.remove(ls.as_ref(), pos);
    }
    if let Some(t) = b {
        level.poi.add(ls.as_ref(), pos, t);
    }
}

/// A chunk became full (loaded or generated): load its stored POI column and run
/// `checkConsistencyWithBlocks` on its sections.
pub fn on_chunk_loaded(level: &mut Level, pos: mc_world::ChunkPos) {
    let ls = level.storage.clone();
    let Some(c) = level.chunks.get(&pos) else { return };
    let chunk = &c.data.chunk;
    // borrow split: the manager is a separate field
    let poi = &mut level.poi;
    poi.check_chunk(ls.as_ref(), chunk);
}

/// Autosave / save-all / stop: write the dirty columns.
pub fn save_all(level: &mut Level, flush: bool) {
    let ls = level.storage.clone();
    let (min, max) = section_range(level);
    level.poi.save(ls.as_ref(), min, max, None, false);
    if flush {
        level.poi.flush();
    }
}

/// Chunks leave memory: save and forget their columns.
pub fn on_chunks_unloaded(level: &mut Level, chunks: &[mc_world::ChunkPos]) {
    let ls = level.storage.clone();
    let (min, max) = section_range(level);
    for c in chunks {
        level.poi.dirty.insert((c.x, c.z));
    }
    level.poi.save(ls.as_ref(), min, max, Some(chunks), true);
}

pub fn section_range(level: &Level) -> (i32, i32) {
    let min = level.dim.min_y >> 4;
    let max = ((level.dim.min_y + level.dim.height as i32) >> 4) - 1;
    (min, max)
}

// ---- Ctx-level queries (vanilla PoiManager methods used by behaviours) -----------------------------

fn ctx_parts<'a>(ctx: &'a mut Ctx) -> (&'a mut PoiManager, Option<Arc<mc_anvil::RegionStorage>>, i32, i32) {
    let (min, max) = section_range(ctx.level);
    let ls = ctx.level.storage.clone();
    (&mut ctx.level.poi, ls, min, max)
}

/// vanilla getInRange
pub fn in_range(ctx: &mut Ctx, mut pred: impl FnMut(u8) -> bool, center: BlockPos, radius: i32, occ: Occupancy) -> Vec<Poi> {
    let (poi, ls, min, max) = ctx_parts(ctx);
    poi.in_range(ls.as_ref(), min, max, &mut pred, center, radius, occ)
}

/// vanilla findAllWithType(predicate, filter, center, radius, occupancy): (type, pos) in order
pub fn find_all_with_type(
    ctx: &mut Ctx,
    pred: impl FnMut(u8) -> bool,
    center: BlockPos,
    radius: i32,
    occ: Occupancy,
    mut filter: impl FnMut(BlockPos) -> bool,
) -> Vec<(u8, BlockPos)> {
    in_range(ctx, pred, center, radius, occ).into_iter().filter(|p| filter(p.pos)).map(|p| (p.ty, p.pos)).collect()
}

/// vanilla findAllClosestFirstWithType (stable sort by distSqr to `center`)
pub fn find_all_closest_first_with_type(
    ctx: &mut Ctx,
    pred: impl FnMut(u8) -> bool,
    center: BlockPos,
    radius: i32,
    occ: Occupancy,
    filter: impl FnMut(BlockPos) -> bool,
) -> Vec<(u8, BlockPos)> {
    let mut v = find_all_with_type(ctx, pred, center, radius, occ, filter);
    v.sort_by(|a, b| {
        let (da, db) = (super::ai::brain::memory::dist_sqr(a.1, center), super::ai::brain::memory::dist_sqr(b.1, center));
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });
    v
}

/// vanilla findClosest(predicate, center, radius, occupancy) (first minimum)
pub fn find_closest(ctx: &mut Ctx, pred: impl FnMut(u8) -> bool, center: BlockPos, radius: i32, occ: Occupancy) -> Option<BlockPos> {
    let mut best: Option<(f64, BlockPos)> = None;
    for p in in_range(ctx, pred, center, radius, occ) {
        let d = super::ai::brain::memory::dist_sqr(p.pos, center);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, p.pos));
        }
    }
    best.map(|(_, p)| p)
}

/// vanilla find(predicate, filter, center, radius, occupancy): the first match in order
pub fn find(
    ctx: &mut Ctx,
    pred: impl FnMut(u8) -> bool,
    mut filter: impl FnMut(BlockPos) -> bool,
    center: BlockPos,
    radius: i32,
    occ: Occupancy,
) -> Option<BlockPos> {
    in_range(ctx, pred, center, radius, occ).into_iter().map(|p| p.pos).find(|p| filter(*p))
}

/// vanilla take(predicate, filter(type, pos), center, radius): acquire a ticket of the first
/// matching POI with space.
pub fn take(
    ctx: &mut Ctx,
    pred: impl FnMut(u8) -> bool,
    mut filter: impl FnMut(&mut Ctx, u8, BlockPos) -> bool,
    center: BlockPos,
    radius: i32,
) -> Option<BlockPos> {
    let list = in_range(ctx, pred, center, radius, Occupancy::HasSpace);
    for p in list {
        if filter(ctx, p.ty, p.pos) {
            let (poi, ls, _, _) = ctx_parts(ctx);
            poi.acquire(ls.as_ref(), p.pos);
            return Some(p.pos);
        }
    }
    None
}

/// vanilla getRandom(predicate, filter, occupancy, center, radius, random): `Util.toShuffledList`
/// with the given random, then the first match.
pub fn get_random(
    ctx: &mut Ctx,
    pred: impl FnMut(u8) -> bool,
    mut filter: impl FnMut(BlockPos) -> bool,
    occ: Occupancy,
    center: BlockPos,
    radius: i32,
    random: &mut mc_worldgen::random::LegacyRandom,
) -> Option<BlockPos> {
    let mut list = in_range(ctx, pred, center, radius, occ);
    let n = list.len();
    for i in (2..=n).rev() {
        let j = random.next_int_bound(i as i32) as usize;
        list.swap(i - 1, j);
    }
    list.into_iter().map(|p| p.pos).find(|p| filter(*p))
}

/// vanilla getType(pos)
pub fn get_type(ctx: &mut Ctx, pos: BlockPos) -> Option<u8> {
    let (poi, ls, _, _) = ctx_parts(ctx);
    poi.get_type(ls.as_ref(), pos)
}

/// vanilla exists(pos, predicate)
pub fn exists(ctx: &mut Ctx, pos: BlockPos, pred: impl FnOnce(u8) -> bool) -> bool {
    get_type(ctx, pos).is_some_and(pred)
}

/// vanilla release(pos)
pub fn release(ctx: &mut Ctx, pos: BlockPos) -> bool {
    let (poi, ls, _, _) = ctx_parts(ctx);
    poi.release(ls.as_ref(), pos)
}

/// vanilla take with an exact position (AcquirePoi: `take(type, (t, p) -> p == target, target, 1)`)
pub fn take_at(ctx: &mut Ctx, pred: impl FnMut(u8) -> bool, target: BlockPos) -> bool {
    take(ctx, pred, |_, _, p| p == target, target, 1).is_some()
}

/// vanilla ServerLevel.sectionsToVillage
pub fn sections_to_village(ctx: &mut Ctx, sx: i32, sy: i32, sz: i32) -> i32 {
    let shared = ctx.shared.clone();
    let tags = shared.data.registries.all_tags();
    ctx.level.poi.sections_to_village(Some(tags), sx, sy, sz)
}

/// vanilla ServerLevel.isCloseToVillage(pos, sections)
pub fn is_close_to_village(ctx: &mut Ctx, pos: BlockPos, sections: i32) -> bool {
    if sections > 6 {
        return false;
    }
    sections_to_village(ctx, pos.x >> 4, pos.y >> 4, pos.z >> 4) <= sections
}

/// vanilla ServerLevel.isVillage(pos) = isCloseToVillage(pos, 1)
pub fn is_village(ctx: &mut Ctx, pos: BlockPos) -> bool {
    is_close_to_village(ctx, pos, 1)
}

/// `#acquirable_job_site` (vanilla `VillagerProfession.ALL_ACQUIRABLE_JOBS`)
pub fn is_acquirable_job(ctx: &mut Ctx, t: u8) -> bool {
    let shared = ctx.shared.clone();
    let tags = shared.data.registries.all_tags();
    ctx.level.poi.is_acquirable_job(Some(tags), t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashset_order_follows_java_buckets() {
        let mut s = Section::new(true);
        let ps = [BlockPos::new(0, 64, 0), BlockPos::new(5, 64, 1), BlockPos::new(-3, 70, 8), BlockPos::new(1, 64, 0)];
        for (i, p) in ps.iter().enumerate() {
            assert!(s.add(Poi { pos: *p, ty: types::HOME, free: 1 }, i as u64));
        }
        assert!(!s.add(Poi { pos: ps[0], ty: types::HOME, free: 1 }, 9), "same type twice");
        let mut out = Vec::new();
        s.records(&mut |t| t == types::HOME, Occupancy::Any, &mut out);
        let mut expect: Vec<(u32, usize)> = ps.iter().enumerate().map(|(i, p)| (java_bucket(*p, 16), i)).collect();
        expect.sort();
        assert_eq!(out.iter().map(|p| p.pos).collect::<Vec<_>>(), expect.iter().map(|(_, i)| ps[*i]).collect::<Vec<_>>());
        // Vec3i.hashCode((1,64,0)) = (64 + 0*31)*31 + 1 = 1985 (hash ^ hash >>> 16 = 1985)
        assert_eq!(java_bucket(BlockPos::new(1, 64, 0), 16), 1985u32 & 15);
    }

    #[test]
    fn hashset_capacity_grows_past_threshold() {
        let mut s = Section::new(true);
        for i in 0..13 {
            s.add(Poi { pos: BlockPos::new(i, 0, 0), ty: types::HOME, free: 1 }, i as u64);
        }
        assert_eq!(s.sets[types::HOME as usize], Some((32, 13)));
    }

    #[test]
    fn state_table() {
        let st = |n: &str| BlockState::parse(n).unwrap();
        assert_eq!(type_for_state(st("minecraft:lectern[facing=north,has_book=false,powered=false]")), Some(types::LIBRARIAN));
        assert_eq!(type_for_state(st("minecraft:white_bed[facing=north,occupied=false,part=head]")), Some(types::HOME));
        assert_eq!(type_for_state(st("minecraft:white_bed[facing=north,occupied=false,part=foot]")), None);
        assert_eq!(type_for_state(st("minecraft:stone")), None);
        assert_eq!(max_tickets(types::MEETING), 32);
        assert_eq!(valid_range(types::MEETING), 6);
    }
}
