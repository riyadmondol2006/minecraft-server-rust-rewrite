//! Integration with the generator pipeline: `crate::hooks::StructureHooks` implemented over the
//! structure module (README "Structures ⇄ features seam"), and [`StructureLevel`] implemented over
//! the features stage's `WorldGenRegion`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_world::ChunkPos;

use super::beardifier::Beardifier;
use super::geom::{BlockPos, BoundingBox, Direction};
use super::level::{ScheduledTick, StructureLevel, block_entity_type, new_block_entity};
use super::rand::Rng;
use super::start::{ChunkReferences, StructureStart, create_references, group_references, pack_chunk};
use super::{Heightmap, StructureGenerator};
use crate::feature::PlacedFeature;
use crate::hooks::StructureHooks;
use crate::proto::{GenEntity, Hm, ProtoChunk};
use crate::random::WorldgenRandom;
use crate::region::WorldGenRegion;

type Starts = Arc<Vec<Mutex<StructureStart>>>;

/// Entity ids as `&'static str` (each distinct id is leaked once).
fn intern(s: &str) -> &'static str {
    static IDS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = ids.iter().find(|i| **i == s) {
        return i;
    }
    let leaked: &'static str = Box::leak(s.to_string().into_boxed_str());
    ids.push(leaked);
    leaked
}

/// vanilla: the structure side of `ChunkGenerator` + `StructureManager`. Starts and references
/// are kept per chunk (vanilla stores them in the chunk; a server persists them with
/// [`StructureManager::chunk_structures_nbt`] and may [`StructureManager::forget`] them).
pub struct StructureManager {
    pub g: StructureGenerator,
    starts: RwLock<HashMap<(i32, i32), Starts>>,
    refs: RwLock<HashMap<(i32, i32), Arc<ChunkReferences>>>,
    features: Mutex<HashMap<String, Option<Arc<PlacedFeature>>>>,
}

impl StructureManager {
    pub fn new(g: StructureGenerator) -> StructureManager {
        StructureManager { g, starts: RwLock::default(), refs: RwLock::default(), features: Mutex::default() }
    }

    /// vanilla `createStructures` for `pos` (memoized: chunks keep their starts).
    pub fn starts_at(&self, pos: ChunkPos) -> Starts {
        if let Some(s) = self.starts.read().unwrap_or_else(|e| e.into_inner()).get(&(pos.x, pos.z)) {
            return s.clone();
        }
        let made: Starts = Arc::new(self.g.create_starts(pos).into_iter().map(Mutex::new).collect());
        self.starts.write().unwrap_or_else(|e| e.into_inner()).entry((pos.x, pos.z)).or_insert(made).clone()
    }

    /// vanilla `createReferences` for `pos` (memoized).
    pub fn references_at(&self, pos: ChunkPos) -> Arc<ChunkReferences> {
        if let Some(r) = self.refs.read().unwrap_or_else(|e| e.into_inner()).get(&(pos.x, pos.z)) {
            return r.clone();
        }
        let mut holders: Vec<Starts> = Vec::new();
        for sx in pos.x - 8..=pos.x + 8 {
            for sz in pos.z - 8..=pos.z + 8 {
                holders.push(self.starts_at(ChunkPos::new(sx, sz)));
            }
        }
        let guards: Vec<Vec<std::sync::MutexGuard<'_, StructureStart>>> =
            holders.iter().map(|h| h.iter().map(|m| m.lock().unwrap_or_else(|e| e.into_inner())).collect()).collect();
        let refs = create_references(&self.g, pos, |p| {
            let i = ((p.x - (pos.x - 8)) * 17 + (p.z - (pos.z - 8))) as usize;
            guards[i].iter().map(|g| &**g).collect()
        });
        let made = Arc::new(group_references(&refs));
        drop(guards);
        self.refs.write().unwrap_or_else(|e| e.into_inner()).entry((pos.x, pos.z)).or_insert(made).clone()
    }

    /// Drop the memoized data of a chunk (after it was saved).
    pub fn forget(&self, pos: ChunkPos) {
        self.starts.write().unwrap_or_else(|e| e.into_inner()).remove(&(pos.x, pos.z));
        self.refs.write().unwrap_or_else(|e| e.into_inner()).remove(&(pos.x, pos.z));
    }

    /// The chunk's `structures` compound as vanilla saves it (`starts` + `References`).
    pub fn chunk_structures_nbt(&self, pos: ChunkPos) -> Compound {
        let mut starts = Compound::new();
        for s in self.starts_at(pos).iter() {
            let s = s.lock().unwrap_or_else(|e| e.into_inner());
            if s.is_valid() {
                starts.insert(self.g.reg.structures[s.structure].name.clone(), Tag::Compound(super::nbt::start_to_nbt(&self.g, &s)));
            }
        }
        let mut refs = Compound::new();
        for (structure, chunks) in self.references_at(pos).iter() {
            refs.insert(self.g.reg.structures[*structure].name.clone(), Tag::LongArray(chunks.iter().map(|c| pack_chunk(*c)).collect()));
        }
        let mut c = Compound::new();
        c.insert("starts".into(), Tag::Compound(starts));
        c.insert("References".into(), Tag::Compound(refs));
        c
    }

    /// Restore a chunk's starts and references from its saved `structures` compound (vanilla
    /// `SerializableChunkData.unpackStructureStart` / `unpackStructureReferences`). Unknown
    /// structures are skipped like vanilla.
    pub fn load_chunk_structures(&self, pos: ChunkPos, c: &Compound) {
        self.restore_chunk_structures(pos, c, true);
    }

    /// [`Self::load_chunk_structures`] that keeps what is already in memory: a start that is
    /// memoized may have been changed by placement since the record was written (piece heights,
    /// a mineshaft corridor's placed-spawner flag), so the record must not replace it.
    pub fn load_chunk_structures_keep_live(&self, pos: ChunkPos, c: &Compound) {
        self.restore_chunk_structures(pos, c, false);
    }

    fn restore_chunk_structures(&self, pos: ChunkPos, c: &Compound, replace: bool) {
        let mut starts = Vec::new();
        if let Some(sc) = c.get("starts").and_then(|t| t.as_compound()) {
            for (_, t) in sc.iter() {
                if let Some(st) = t.as_compound().and_then(|t| super::nbt::start_from_nbt(&self.g, t)) {
                    starts.push(Mutex::new(st));
                }
            }
        }
        let mut refs: ChunkReferences = Vec::new();
        if let Some(rc) = c.get("References").and_then(|t| t.as_compound()) {
            for (name, t) in rc.iter() {
                let (Some(&s), Some(a)) = (self.g.reg.by_name.get(name), t.as_long_array()) else { continue };
                // vanilla drops references farther than 8 chunks
                let keys: Vec<i64> = a
                    .iter()
                    .copied()
                    .filter(|k| {
                        let p = super::start::unpack_chunk(*k);
                        (p.x - pos.x).abs() <= 8 && (p.z - pos.z).abs() <= 8
                    })
                    .collect();
                let order = super::start::long_open_hash_set_order_sized(&keys, keys.len());
                refs.push((s, order.into_iter().map(super::start::unpack_chunk).collect()));
            }
        }
        refs.sort_by_key(|(s, _)| *s);
        if replace {
            self.starts.write().unwrap_or_else(|e| e.into_inner()).insert((pos.x, pos.z), Arc::new(starts));
            self.refs.write().unwrap_or_else(|e| e.into_inner()).insert((pos.x, pos.z), Arc::new(refs));
        } else {
            self.starts.write().unwrap_or_else(|e| e.into_inner()).entry((pos.x, pos.z)).or_insert_with(|| Arc::new(starts));
            self.refs.write().unwrap_or_else(|e| e.into_inner()).entry((pos.x, pos.z)).or_insert_with(|| Arc::new(refs));
        }
    }

    /// The beardifier of `pos` (vanilla `Beardifier.forStructuresInChunk`).
    pub fn beardifier_for(&self, pos: ChunkPos) -> Option<Beardifier> {
        let refs = self.references_at(pos);
        // One chunk can hold the starts of several referenced structures (a mineshaft and a
        // ruined portal, ...): lock each source chunk's starts once — re-locking a start this
        // thread already holds deadlocked the whole server — then take, per reference and in
        // reference order, the first valid start of that structure (unchanged selection).
        let mut chunks_in_order: Vec<ChunkPos> = Vec::new();
        let mut holders = Vec::new();
        for (_, chunks) in refs.iter() {
            for c in chunks {
                if !chunks_in_order.contains(c) {
                    chunks_in_order.push(*c);
                    holders.push(self.starts_at(*c));
                }
            }
        }
        let locked: Vec<Vec<std::sync::MutexGuard<'_, StructureStart>>> =
            holders.iter().map(|h| h.iter().map(|m| m.lock().unwrap_or_else(|e| e.into_inner())).collect()).collect();
        let starts = refs.iter().flat_map(|(structure, chunks)| {
            let locked = &locked;
            let chunks_in_order = &chunks_in_order;
            chunks.iter().filter_map(move |c| {
                let i = chunks_in_order.iter().position(|x| x == c)?;
                locked[i].iter().map(|g| &**g).find(|s| s.structure == *structure && s.is_valid())
            })
        });
        Beardifier::for_structures_in_chunk(&self.g, starts, pos.x, pos.z)
    }

    fn placed_feature(&self, name: &str) -> Option<Arc<PlacedFeature>> {
        let mut cache = self.features.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = cache.get(name) {
            return f.clone();
        }
        let loader = self.g.reg.loader();
        let fl = crate::feature::FeatureLoader::new(&loader, &self.g.noise.core.biomes);
        let f = match fl.placed_feature(&serde_json::Value::String(name.to_string())) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("mc-worldgen: feature pool element {name}: {}", e.0);
                None
            }
        };
        cache.insert(name.to_string(), f.clone());
        f
    }
}

impl StructureHooks for StructureManager {
    fn create_starts(&self, chunk: &mut ProtoChunk) {
        self.starts_at(chunk.pos);
    }
    fn create_references(&self, chunk: &mut ProtoChunk) {
        self.references_at(chunk.pos);
    }
    fn beardifier(&self, pos: ChunkPos) -> Option<Arc<dyn crate::hooks::ContextSampler>> {
        self.beardifier_for(pos).map(|b| Arc::new(b) as Arc<dyn crate::hooks::ContextSampler>)
    }
    fn referenced_starts(&self, chunk: ChunkPos) -> Vec<(usize, i32, i32, i32)> {
        let refs = self.references_at(chunk);
        let (x0, z0) = (chunk.x * 16, chunk.z * 16);
        let mut out = Vec::new();
        for (structure, sources) in refs.iter() {
            // after-place steps that walk every piece of the start
            let whole =
                matches!(self.g.reg.structures[*structure].kind, super::StructureKind::Mansion | super::StructureKind::DesertPyramid);
            for c in sources {
                for m in self.starts_at(*c).iter() {
                    let st = m.lock().unwrap_or_else(|e| e.into_inner());
                    if st.structure != *structure || !st.is_valid() {
                        continue;
                    }
                    for (i, p) in st.pieces.iter().enumerate() {
                        if p.frame.bb.intersects_xz(x0, z0, x0 + 15, z0 + 15) {
                            out.push((*structure, c.x, c.z, if whole { -1 } else { i as i32 }));
                            if whole {
                                break;
                            }
                        }
                    }
                }
            }
        }
        out
    }
    fn step_structure_count(&self, step: usize) -> usize {
        self.g.reg.by_step.get(step).map_or(0, |v| v.len())
    }
    fn place_structure(
        &self,
        step: usize,
        index: usize,
        region: &mut WorldGenRegion,
        random: &mut WorldgenRandom,
        writable: crate::bbox::BoundingBox,
    ) {
        let Some(&structure) = self.g.reg.by_step.get(step).and_then(|v| v.get(index)) else { return };
        if !self.g.generate_structures {
            return;
        }
        let center = region.center();
        let chunk_bb = BoundingBox::new(writable.min_x, writable.min_y, writable.min_z, writable.max_x, writable.max_y, writable.max_z);
        let refs = self.references_at(center);
        let Some((_, sources)) = refs.iter().find(|(s, _)| *s == structure) else { return };
        for source in sources {
            let holder = self.starts_at(*source);
            for m in holder.iter() {
                let mut start = m.lock().unwrap_or_else(|e| e.into_inner());
                if start.structure != structure || !start.is_valid() {
                    continue;
                }
                let mut level = RegionLevel::new(region, self);
                super::place::place_in_chunk(&mut start, &self.g, &mut level, random, chunk_bb, center);
                level.flush();
            }
        }
    }
}

/// [`StructureLevel`] over the features stage's `WorldGenRegion`. Block entities are edited as
/// NBT and written back on [`RegionLevel::flush`]: `LootTable`, `LootTableSeed` and the spawner
/// entity map to `proto::BlockEntity` fields, every other key goes to `extra` as SNBT.
pub struct RegionLevel<'r, 'a> {
    pub r: &'r mut WorldGenRegion<'a>,
    /// `None` for template features (`FossilFeature`, `TemplateFeature`), which never place
    /// feature pool elements.
    m: Option<&'r StructureManager>,
    nbt: HashMap<BlockPos, Compound>,
}

fn hm(h: Heightmap) -> Hm {
    match h {
        Heightmap::WorldSurfaceWg => Hm::WorldSurfaceWg,
        Heightmap::WorldSurface => Hm::WorldSurface,
        Heightmap::OceanFloorWg => Hm::OceanFloorWg,
        Heightmap::OceanFloor => Hm::OceanFloor,
        Heightmap::MotionBlocking => Hm::MotionBlocking,
        Heightmap::MotionBlockingNoLeaves => Hm::MotionBlockingNoLeaves,
    }
}

fn dir(d: Direction) -> crate::feature::blocks::Dir {
    use crate::feature::blocks::Dir;
    match d {
        Direction::Down => Dir::Down,
        Direction::Up => Dir::Up,
        Direction::North => Dir::North,
        Direction::South => Dir::South,
        Direction::West => Dir::West,
        Direction::East => Dir::East,
    }
}

impl<'r, 'a> RegionLevel<'r, 'a> {
    pub fn new(r: &'r mut WorldGenRegion<'a>, m: &'r StructureManager) -> Self {
        RegionLevel { r, m: Some(m), nbt: HashMap::new() }
    }

    /// Adapter for template features run by the features stage (no structure manager).
    pub fn for_features(r: &'r mut WorldGenRegion<'a>) -> Self {
        RegionLevel { r, m: None, nbt: HashMap::new() }
    }

    /// Write edited block entity NBT back into the region's chunks.
    pub fn flush(&mut self) {
        for (p, c) in std::mem::take(&mut self.nbt) {
            let Some(be) = self.r.block_entity_mut(p.x, p.y, p.z) else { continue };
            be.loot_table = c.get("LootTable").and_then(|t| t.as_str()).map(str::to_string);
            be.loot_table_seed = c.get("LootTableSeed").and_then(|t| t.as_i64()).unwrap_or(0);
            be.spawner_entity = c
                .get("SpawnData")
                .and_then(|t| t.as_compound())
                .and_then(|s| s.get("entity"))
                .and_then(|t| t.as_compound())
                .and_then(|e| e.get("id"))
                .and_then(|t| t.as_str())
                .map(str::to_string);
            be.extra.retain(|(k, _)| !c.contains_key(k.as_str()));
            for (k, v) in c.iter() {
                if matches!(k.as_str(), "id" | "x" | "y" | "z" | "LootTable" | "LootTableSeed" | "SpawnData") {
                    continue;
                }
                be.extra.push((k.clone(), mc_nbt::to_snbt(v)));
            }
        }
    }
}

impl StructureLevel for RegionLevel<'_, '_> {
    fn min_y(&self) -> i32 {
        self.r.min_y()
    }
    fn height(&self) -> i32 {
        self.r.height_total()
    }
    fn seed(&self) -> i64 {
        self.r.seed()
    }
    fn sea_level(&self) -> i32 {
        self.r.sea_level()
    }
    fn block_state(&self, p: BlockPos) -> BlockState {
        self.r.block(p.x, p.y, p.z)
    }
    fn set_block(&mut self, p: BlockPos, s: BlockState, flags: i32) -> bool {
        if block_entity_type(s).is_none() {
            self.nbt.remove(&p);
        }
        self.r.set_block(p.x, p.y, p.z, s, flags)
    }
    fn height_at(&mut self, h: Heightmap, x: i32, z: i32) -> i32 {
        self.r.height(hm(h), x, z)
    }
    fn block_entity(&mut self, p: BlockPos) -> Option<&mut Compound> {
        if !self.nbt.contains_key(&p) {
            let be = self.r.block_entity_mut(p.x, p.y, p.z)?;
            let mut c = new_block_entity(be.id.unwrap_or(""), p);
            if let Some(l) = &be.loot_table {
                c.insert("LootTable".into(), Tag::String(l.clone()));
                if be.loot_table_seed != 0 {
                    c.insert("LootTableSeed".into(), Tag::Long(be.loot_table_seed));
                }
            }
            for (k, v) in &be.extra {
                if let Ok(t) = mc_nbt::parse_snbt(v) {
                    c.insert(k.clone(), t);
                }
            }
            self.nbt.insert(p, c);
        }
        self.nbt.get_mut(&p)
    }
    fn add_entity(&mut self, nbt: Compound) {
        let Some(id) = nbt.get("id").and_then(|t| t.as_str()).map(intern) else { return };
        let pos = nbt.get("Pos").and_then(|t| t.as_list()).map(|l| {
            let g = |i| l.get(i).and_then(|t| t.as_f64()).unwrap_or(0.0);
            (g(0), g(1), g(2))
        });
        let Some(pos) = pos else { return };
        let extra = nbt.iter().filter(|(k, _)| !matches!(k.as_str(), "id" | "Pos")).map(|(k, v)| (k.clone(), mc_nbt::to_snbt(v))).collect();
        self.r.add_entity(GenEntity { id, pos, extra });
    }
    fn schedule_tick(&mut self, tick: ScheduledTick) {
        let p = tick.pos;
        match tick.kind.as_str() {
            "minecraft:water" => self.r.schedule_fluid_tick(p.x, p.y, p.z, "minecraft:water"),
            "minecraft:lava" => self.r.schedule_fluid_tick(p.x, p.y, p.z, "minecraft:lava"),
            other => {
                if let Some(b) = mc_data::Block::from_name(other) {
                    self.r.schedule_block_tick(p.x, p.y, p.z, b);
                }
            }
        }
    }
    fn mark_pos_for_postprocessing(&mut self, p: BlockPos) {
        self.r.mark_post_processing(p.x, p.y, p.z);
    }
    fn place_feature(&mut self, feature: &str, rng: &mut dyn Rng, origin: BlockPos) -> Result<bool, String> {
        let m = self.m.ok_or_else(|| format!("feature pool element {feature} outside structure placement"))?;
        let f = m.placed_feature(feature).ok_or_else(|| format!("unknown placed feature {feature}"))?;
        Ok(f.place(self.r, rng, (origin.x, origin.y, origin.z)))
    }
    fn biome(&mut self, p: BlockPos) -> String {
        let b = self.r.biome(p.x, p.y, p.z);
        self.r.core.biomes.name(b).to_string()
    }
    fn is_empty_block(&self, p: BlockPos) -> bool {
        self.r.is_empty_block(p.x, p.y, p.z)
    }
    fn level_random(&mut self) -> &mut dyn Rng {
        self.r.level_random_dyn()
    }
    fn update_shape(&mut self, s: BlockState, pos: BlockPos, d: Direction, npos: BlockPos, ns: BlockState) -> BlockState {
        // `feature::shape` dispatches every class (incl. `structure::shape`'s)
        crate::feature::shape::update_shape(self.r, s, (pos.x, pos.y, pos.z), dir(d), (npos.x, npos.y, npos.z), ns)
    }
}
