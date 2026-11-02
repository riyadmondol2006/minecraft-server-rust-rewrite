//! Features differential harness: the Rust pipeline in the oracle's fixed order (terrain for the
//! region plus a 2-chunk margin, decoration of the region plus a 1-chunk margin one chunk at a time
//! in z-then-x order) compared with `oracle.sh pipeline` dumps (`<region>/features`).
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use std::sync::Arc;

use mc_nbt::{CompoundExt, ReadLimits, Tag, read_named};
use mc_registry::{DirSource, JarSource, ResourceSource};
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::proto::{Hm, ProtoChunk};

/// The extracted vanilla data (`reference/generated`, worldgen JSON and tags) with everything it
/// lacks — structure templates (`data/*/structure/*.nbt`) — read from the user's `server.jar`.
pub struct DataWithJar {
    dir: DirSource,
    jar: Option<JarSource>,
}

impl ResourceSource for DataWithJar {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.dir.read(path).or_else(|| self.jar.as_ref()?.read(path))
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut v = self.dir.list(prefix);
        if v.is_empty()
            && let Some(j) = &self.jar
        {
            v = j.list(prefix);
        }
        v
    }
}

/// `generated` plus `<repo>/server.jar` next to it (`generated/../../server.jar`), if present.
pub fn data_source(generated: &Path) -> Arc<dyn ResourceSource> {
    let jar = generated.join("../../server.jar");
    let jar = if jar.exists() { JarSource::new(&jar).ok() } else { None };
    Arc::new(DataWithJar { dir: DirSource::new(generated), jar })
}

/// `true` when the dump directory was produced with structures enabled (`structures.txt`).
pub fn dump_has_structures(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("structures.txt")).map(|s| s.trim() == "true").unwrap_or(false)
}

/// The generator of `dim`, with the structure module installed when `structures` is set
/// (vanilla `generate-structures`).
pub fn pipeline_generator(src: &Arc<dyn ResourceSource>, dim: &str, seed: i64, structures: bool) -> NoiseChunkGenerator {
    let make = || NoiseChunkGenerator::new(&**src, dim, seed, |_| Some(0)).unwrap_or_else(|e| panic!("generator {dim}: {}", e.0));
    if !structures {
        return make();
    }
    let reg = mc_worldgen::structure::StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("structures: {}", e.0));
    let sg = mc_worldgen::structure::StructureGenerator::new(reg, make()).unwrap_or_else(|e| panic!("structures {dim}: {}", e.0));
    let hooks = Arc::new(mc_worldgen::structure::integration::StructureManager::new(sg));
    make().with_structure_hooks(hooks).unwrap_or_else(|_| panic!("generator shared"))
}

pub struct JavaChunk {
    pub x: i32,
    pub z: i32,
    pub min_section: i32,
    pub blocks: Vec<Vec<i32>>,
    pub biomes: Vec<Vec<String>>,
    pub heightmaps: BTreeMap<String, Vec<i32>>,
    /// Canonical block entity strings (position, id, loot table + seed, spawner entity, bees,
    /// gateway exit), sorted — `DUMMY` for placeholders.
    pub block_entities: Vec<String>,
    /// Canonical entity strings (id, position, yaw), sorted (UUIDs are random in vanilla).
    pub entities: Vec<String>,
    /// Scheduled block / fluid ticks `type x,y,z p=priority`, sorted.
    pub block_ticks: Vec<String>,
    pub fluid_ticks: Vec<String>,
    /// Post-processing marks (multiset), sorted.
    pub post_processing: Vec<(i32, i32, i32)>,
}

fn java_be(c: &mc_nbt::Compound) -> String {
    let mut out = format!(
        "{},{},{} {}",
        c.get_i32("x").unwrap_or(0),
        c.get_i32("y").unwrap_or(0),
        c.get_i32("z").unwrap_or(0),
        c.get_str("id").unwrap_or("?")
    );
    if let Some(t) = c.get_str("LootTable") {
        let seed = match c.get("LootTableSeed") {
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        out.push_str(&format!(" loot={t} seed={seed}"));
    }
    if let Some(sd) = c.get_compound("SpawnData").and_then(|d| d.get_compound("entity")) {
        out.push_str(&format!(" spawn={}", sd.get_str("id").unwrap_or("?")));
    }
    if let Some(bees) = c.get_list("bees") {
        let t: Vec<String> = bees.as_compounds().iter().map(|b| b.get_i32("ticks_in_hive").unwrap_or(-1).to_string()).collect();
        out.push_str(&format!(" bees=[{}]", t.join(",")));
    }
    if let Some(e) = c.get("exit_portal").and_then(|t| t.as_int_array()) {
        let exact = matches!(c.get("ExactTeleport"), Some(Tag::Byte(1)));
        out.push_str(&format!(" exit={},{},{} exact={exact}", e[0], e[1], e[2]));
    }
    out
}

pub fn rust_be(p: (i32, i32, i32), be: &mc_worldgen::proto::BlockEntity) -> String {
    let mut out = format!("{},{},{} {}", p.0, p.1, p.2, be.id.unwrap_or("DUMMY"));
    if let Some(t) = &be.loot_table {
        out.push_str(&format!(" loot={t} seed={}", be.loot_table_seed));
    }
    if let Some(e) = &be.spawner_entity {
        out.push_str(&format!(" spawn={e}"));
    }
    let bees: Vec<&str> = be.extra.iter().filter(|(k, _)| k == "bee_ticks_in_hive").map(|(_, v)| v.as_str()).collect();
    if !bees.is_empty() {
        out.push_str(&format!(" bees=[{}]", bees.join(",")));
    }
    if let Some((_, e)) = be.extra.iter().find(|(k, _)| k == "exit_portal") {
        let exact = be.extra.iter().find(|(k, _)| k == "exact_teleport").map(|(_, v)| v.as_str()).unwrap_or("false");
        out.push_str(&format!(" exit={e} exact={exact}"));
    }
    out
}

/// Canonical entity string. End city sentry shulkers get their yaw from the `LivingEntity`
/// constructor's unseeded per-entity random in vanilla (not reproducible), so it is not compared.
fn entity_key(id: &str, pos: &[f64], yaw: f32) -> String {
    if id == "minecraft:shulker" { format!("{id} {pos:?} yaw=*") } else { format!("{id} {pos:?} yaw={yaw}") }
}

fn java_ticks(root: &mc_nbt::Compound, key: &str) -> Vec<String> {
    let mut v: Vec<String> = root
        .get_list(key)
        .map(|l| {
            l.as_compounds()
                .iter()
                .map(|t| {
                    format!(
                        "{} {},{},{} p={}",
                        t.get_str("i").unwrap_or("?"),
                        t.get_i32("x").unwrap_or(0),
                        t.get_i32("y").unwrap_or(0),
                        t.get_i32("z").unwrap_or(0),
                        t.get_i32("p").unwrap_or(0)
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// A dump chunk file `c.X.Z.nbt`, or its gzip-compressed form `c.X.Z.nbt.gz` (either may exist).
pub fn read_dump_bytes(path: &Path) -> Vec<u8> {
    use std::io::Read;
    if let Ok(b) = std::fs::read(path) {
        return b;
    }
    let gz = path.with_extension("nbt.gz");
    let raw = std::fs::read(&gz).unwrap_or_else(|e| panic!("read {} / {}: {e}", path.display(), gz.display()));
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&raw[..]).take(256 << 20).read_to_end(&mut out).expect("gzip dump");
    out
}

/// Whether the dump chunk `c.X.Z.nbt` exists (raw or gzip-compressed).
pub fn dump_exists(path: &Path) -> bool {
    path.exists() || path.with_extension("nbt.gz").exists()
}

pub fn read_chunk(path: &Path) -> JavaChunk {
    let bytes = read_dump_bytes(path);
    let (_, root, _) = read_named(&bytes, ReadLimits::UNLIMITED).unwrap();
    let Tag::Compound(root) = root else { panic!("root not a compound") };
    let names: Vec<String> =
        root.get_list("biome_names").map(|l| l.iter().map(|t| t.as_str().unwrap().to_string()).collect()).unwrap_or_default();
    let mut blocks = Vec::new();
    let mut biomes = Vec::new();
    let mut min_section = i32::MAX;
    for s in root.get_list("sections").unwrap().as_compounds() {
        let y = match s.get("Y") {
            Some(Tag::Byte(b)) => *b as i32,
            other => panic!("bad Y {other:?}"),
        };
        min_section = min_section.min(y);
        blocks.push(s.get("block_states").unwrap().as_int_array().unwrap().to_vec());
        biomes.push(s.get("biomes").unwrap().as_int_array().unwrap().iter().map(|&i| names[i as usize].clone()).collect());
    }
    let mut heightmaps = BTreeMap::new();
    if let Some(h) = root.get_compound("heightmaps") {
        for (k, v) in h {
            heightmaps.insert(k.clone(), v.as_int_array().unwrap().to_vec());
        }
    }
    let mut block_entities: Vec<String> =
        root.get_list("block_entities").map(|l| l.as_compounds().iter().map(java_be).collect()).unwrap_or_default();
    block_entities.sort();
    let mut entities: Vec<String> = root
        .get_list("entities")
        .map(|l| {
            l.as_compounds()
                .iter()
                .map(|e| {
                    let pos: Vec<f64> = e
                        .get_list("Pos")
                        .map(|p| p.iter().filter_map(|t| if let Tag::Double(d) = t { Some(d) } else { None }).collect())
                        .unwrap_or_default();
                    let yaw = e
                        .get_list("Rotation")
                        .and_then(|r| r.iter().next().and_then(|t| if let Tag::Float(f) = t { Some(f) } else { None }))
                        .unwrap_or(0.0);
                    entity_key(e.get_str("id").unwrap_or("?"), &pos, yaw)
                })
                .collect()
        })
        .unwrap_or_default();
    entities.sort();
    let mut post_processing: Vec<(i32, i32, i32)> = root
        .get_list("post_processing")
        .map(|l| l.iter().filter_map(|t| t.as_int_array().map(|a| (a[0], a[1], a[2]))).collect())
        .unwrap_or_default();
    post_processing.sort();
    JavaChunk {
        x: root.get_i32("xPos").unwrap(),
        z: root.get_i32("zPos").unwrap(),
        min_section,
        blocks,
        biomes,
        heightmaps,
        block_entities,
        entities,
        block_ticks: java_ticks(&root, "block_ticks"),
        fluid_ticks: java_ticks(&root, "fluid_ticks"),
        post_processing,
    }
}

#[derive(Default, Debug, Clone)]
pub struct FStats {
    pub chunks: usize,
    pub exact_chunks: usize,
    pub blocks: u64,
    pub block_diff: u64,
    pub heights: u64,
    pub height_diff: u64,
    pub biome_diff: u64,
    pub be: u64,
    pub be_diff: u64,
    /// Entities, block ticks, fluid ticks, post-processing marks (multiset comparison).
    pub extra: u64,
    pub extra_diff: u64,
    pub far_reads: u64,
    pub far_writes: u64,
    /// Successful fossil / template feature placements while decorating.
    pub template_features: u64,
    /// Chunks whose 3x3 decoration neighbourhood ran an unimplemented feature type, and how many
    /// of those differ (known gaps, reported separately).
    pub tainted_chunks: usize,
    pub tainted_diff_chunks: usize,
    /// Block-pair histogram of mismatches: (rust, java) -> count.
    pub pairs: BTreeMap<(String, String), u64>,
    pub first: Vec<String>,
}

impl FStats {
    pub fn add(&mut self, o: &FStats) {
        self.chunks += o.chunks;
        self.exact_chunks += o.exact_chunks;
        self.blocks += o.blocks;
        self.block_diff += o.block_diff;
        self.heights += o.heights;
        self.height_diff += o.height_diff;
        self.biome_diff += o.biome_diff;
        self.be += o.be;
        self.be_diff += o.be_diff;
        self.extra += o.extra;
        self.extra_diff += o.extra_diff;
        self.far_reads += o.far_reads;
        self.far_writes += o.far_writes;
        self.template_features += o.template_features;
        self.tainted_chunks += o.tainted_chunks;
        self.tainted_diff_chunks += o.tainted_diff_chunks;
        for (k, v) in &o.pairs {
            *self.pairs.entry(k.clone()).or_default() += v;
        }
        for f in &o.first {
            if self.first.len() < 30 {
                self.first.push(f.clone());
            }
        }
    }
    pub fn rate(n: u64, d: u64) -> f64 {
        if n == 0 { 100.0 } else { 100.0 * (n - d) as f64 / n as f64 }
    }
    pub fn report(&self, label: &str) -> String {
        format!(
            "{label}: {} chunks ({} exact) | blocks {:.5}% ({} / {} differ) | heightmaps {:.5}% ({} differ) | biomes {} differ | block entities {} / {} differ | entities+ticks+post-processing {} / {} differ | far reads {} writes {} | template features {} | known-gap chunks {} ({} differ)",
            self.chunks,
            self.exact_chunks,
            Self::rate(self.blocks, self.block_diff),
            self.block_diff,
            self.blocks,
            Self::rate(self.heights, self.height_diff),
            self.height_diff,
            self.biome_diff,
            self.be_diff,
            self.be,
            self.extra_diff,
            self.extra,
            self.far_reads,
            self.far_writes,
            self.template_features,
            self.tainted_chunks,
            self.tainted_diff_chunks
        )
    }
}

/// Size and symmetric difference of two sorted multisets.
pub fn multiset_diff(a: &[String], b: &[String]) -> (u64, u64) {
    let (mut i, mut j, mut d) = (0, 0, 0u64);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => {
                d += 1;
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                d += 1;
                j += 1;
            }
        }
    }
    d += (a.len() - i + b.len() - j) as u64;
    (a.len().max(b.len()) as u64, d)
}

/// Region bounds from `region.txt` (`dim x0 z0 x1 z1`).
pub fn read_region(dir: &Path) -> Option<(String, i32, i32, i32, i32)> {
    let s = std::fs::read_to_string(dir.join("region.txt")).ok()?;
    let f: Vec<&str> = s.split_whitespace().collect();
    Some((f[0].to_string(), f[1].parse().ok()?, f[2].parse().ok()?, f[3].parse().ok()?, f[4].parse().ok()?))
}

/// Terrain for every chunk of the box, using a few threads (each chunk is independent).
///
/// Chunk biomes (box + 1) are computed first, on this thread in z-then-x order: the biome R-tree
/// resolves exact distance ties with the calling thread's previous result (vanilla `ThreadLocal`),
/// so letting racing worker threads compute them would make ties timing-dependent.
pub fn terrain_box(g: &NoiseChunkGenerator, x0: i32, z0: i32, x1: i32, z1: i32) -> HashMap<(i32, i32), ProtoChunk> {
    for z in z0 - 1..=z1 + 1 {
        for x in x0 - 1..=x1 + 1 {
            g.chunk_biomes(ChunkPos::new(x, z));
        }
    }
    let positions: Vec<(i32, i32)> = (z0..=z1).flat_map(|z| (x0..=x1).map(move |x| (x, z))).collect();
    let threads = 4usize;
    let chunk_size = positions.len().div_ceil(threads).max(1);
    let mut out = HashMap::new();
    std::thread::scope(|s| {
        let handles: Vec<_> = positions
            .chunks(chunk_size)
            .map(|part| s.spawn(move || part.iter().map(|&(x, z)| ((x, z), g.generate_proto(ChunkPos::new(x, z)))).collect::<Vec<_>>()))
            .collect();
        for h in handles {
            out.extend(h.join().unwrap());
        }
    });
    out
}

/// Decorate `(x, z)` with its 3x3 neighbourhood taken out of `map`.
pub fn decorate_at(g: &NoiseChunkGenerator, map: &mut HashMap<(i32, i32), ProtoChunk>, x: i32, z: i32) -> mc_worldgen::region::RegionStats {
    let mut taken: Vec<ProtoChunk> = Vec::with_capacity(9);
    for dz in -1..=1 {
        for dx in -1..=1 {
            taken.push(map.remove(&(x + dx, z + dz)).unwrap_or_else(|| panic!("chunk {},{} not generated", x + dx, z + dz)));
        }
    }
    let stats = {
        let mut it = taken.iter_mut();
        let refs: [&mut ProtoChunk; 9] = std::array::from_fn(|_| it.next().unwrap());
        g.decorate(refs)
    };
    for (i, c) in taken.into_iter().enumerate() {
        let (dx, dz) = (i as i32 % 3 - 1, i as i32 / 3 - 1);
        map.insert((x + dx, z + dz), c);
    }
    stats
}

pub fn compare_features(generated: &Path, dir: &Path, seed: i64) -> FStats {
    let (dim, x0, z0, x1, z1) = read_region(dir).expect("region.txt");
    let src = data_source(generated);
    let g = pipeline_generator(&src, &dim, seed, dump_has_structures(dir));
    mc_worldgen::climate::ParameterList::reset_thread_state();
    let mut map = terrain_box(&g, x0 - 2, z0 - 2, x1 + 2, z1 + 2);
    let mut total = FStats::default();
    let mut tainted: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    for z in z0 - 1..=z1 + 1 {
        for x in x0 - 1..=x1 + 1 {
            let st = decorate_at(&g, &mut map, x, z);
            total.far_reads += st.far_reads as u64;
            total.far_writes += st.far_writes as u64;
            total.template_features += st.template_features as u64;
            if st.unimplemented_attempts > 0 {
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        tainted.insert((x + dx, z + dz));
                    }
                }
            }
        }
    }
    let biome_name = |i: u16| g.core.biomes.name(i).to_string();
    for z in z0..=z1 {
        for x in x0..=x1 {
            let path = dir.join("features").join(format!("c.{x}.{z}.nbt"));
            if !dump_exists(&path) {
                continue;
            }
            let jc = read_chunk(&path);
            let chunk = &map[&(x, z)];
            let mut s = FStats { chunks: 1, ..Default::default() };
            let min_y = jc.min_section * 16;
            for (si, sec) in jc.blocks.iter().enumerate() {
                for (i, &jv) in sec.iter().enumerate() {
                    let (ly, lz, lx) = (i >> 8, (i >> 4) & 15, i & 15);
                    let y = min_y + (si * 16 + ly) as i32;
                    let rv = chunk.get(lx as i32, y, lz as i32).0 as i32;
                    s.blocks += 1;
                    if rv != jv {
                        s.block_diff += 1;
                        let rk = mc_data::BlockState(rv as u16).to_string();
                        let jk = mc_data::BlockState(jv as u16).to_string();
                        if s.first.len() < 4 {
                            s.first.push(format!("block ({}, {y}, {}): rust {rk} java {jk}", x * 16 + lx as i32, z * 16 + lz as i32));
                        }
                        *s.pairs.entry((rk, jk)).or_default() += 1;
                    }
                }
                for (i, jb) in jc.biomes[si].iter().enumerate() {
                    let (qy, qz, qx) = (i >> 4, (i >> 2) & 3, i & 3);
                    if &biome_name(chunk.biomes[((si * 4 + qy) * 4 + qz) * 4 + qx]) != jb {
                        s.biome_diff += 1;
                    }
                }
            }
            for hm in Hm::ALL {
                let key = hm.serialization_key();
                if let (Some(jh), Some(rh)) = (jc.heightmaps.get(key), chunk.heightmap_values(hm)) {
                    for i in 0..256 {
                        s.heights += 1;
                        if jh[i] != rh[i] {
                            s.height_diff += 1;
                            if s.first.len() < 6 {
                                s.first.push(format!("heightmap {key} chunk ({x},{z}) col {i}: rust {} java {}", rh[i], jh[i]));
                            }
                        }
                    }
                } else if jc.heightmaps.contains_key(key) != chunk.heightmap_values(hm).is_some() {
                    s.height_diff += 256;
                    s.heights += 256;
                }
            }
            debug_assert_eq!((jc.x, jc.z), (x, z));
            let mut rbe: Vec<String> = chunk.block_entities.iter().map(|(p, be)| rust_be(*p, be)).collect();
            rbe.sort();
            let (n, d) = multiset_diff(&rbe, &jc.block_entities);
            s.be = n;
            s.be_diff = d;
            if d > 0 && s.first.len() < 8 {
                s.first.push(format!("block entities chunk ({x},{z}): rust {rbe:?} java {:?}", jc.block_entities));
            }
            let mut rent: Vec<String> = chunk
                .entities
                .iter()
                .map(|e| {
                    // features store `yaw`; structure entities carry their NBT `Rotation` as SNBT
                    let rotation = e.extra.iter().find(|(k, _)| k == "Rotation").and_then(|(_, v)| match mc_nbt::parse_snbt(v) {
                        Ok(Tag::List(mc_nbt::List::Float(r))) => r.first().copied(),
                        _ => None,
                    });
                    let yaw = rotation
                        .or_else(|| e.extra.iter().find(|(k, _)| k == "yaw").and_then(|(_, v)| v.parse::<f32>().ok()))
                        .unwrap_or(0.0);
                    entity_key(e.id, &[e.pos.0, e.pos.1, e.pos.2], yaw)
                })
                .collect();
            rent.sort();
            let tick_str =
                |t: &mc_worldgen::proto::ScheduledTick| format!("{} {},{},{} p={}", t.kind, t.pos.0, t.pos.1, t.pos.2, t.priority);
            let mut rbt: Vec<String> = chunk.block_ticks.iter().map(tick_str).collect();
            rbt.sort();
            let mut rft: Vec<String> = chunk.fluid_ticks.iter().map(tick_str).collect();
            rft.sort();
            let mut rpp: Vec<(i32, i32, i32)> = chunk.post_processing_positions();
            rpp.sort();
            let rpp_s: Vec<String> = rpp.iter().map(|p| format!("{p:?}")).collect();
            let jpp_s: Vec<String> = jc.post_processing.iter().map(|p| format!("{p:?}")).collect();
            for (label, r, j) in [
                ("entities", &rent, &jc.entities),
                ("block ticks", &rbt, &jc.block_ticks),
                ("fluid ticks", &rft, &jc.fluid_ticks),
                ("post-processing", &rpp_s, &jpp_s),
            ] {
                let (n, d) = multiset_diff(r, j);
                s.extra += n;
                s.extra_diff += d;
                if d > 0 && s.first.len() < 10 {
                    let ro: Vec<&String> = r.iter().filter(|e| !j.contains(e)).take(3).collect();
                    let jo: Vec<&String> = j.iter().filter(|e| !r.contains(e)).take(3).collect();
                    s.first.push(format!("{label} chunk ({x},{z}): {d} differ; rust-only {ro:?} java-only {jo:?}"));
                }
            }
            if s.block_diff == 0 && s.height_diff == 0 && s.biome_diff == 0 && s.be_diff == 0 && s.extra_diff == 0 {
                s.exact_chunks = 1;
            }
            if tainted.contains(&(x, z)) {
                s.tainted_chunks = 1;
                s.tainted_diff_chunks = 1 - s.exact_chunks;
            }
            total.add(&s);
        }
    }
    total
}

/// Bonus chest check of a pipeline region with `bonus.txt` (`WgPipeline` `bonus=<seed>`):
/// decorate like [`compare_features`], place `BonusChestFeature` at the same origin with
/// `RandomSource.create(seed)`, and compare the chest/torch positions and the chest's loot table +
/// seed with vanilla's FULL dump (`bonus/`). Returns a description of the placement.
pub fn compare_bonus(generated: &Path, dir: &Path, seed: i64) -> Result<String, String> {
    let line = std::fs::read_to_string(dir.join("bonus.txt")).map_err(|e| format!("bonus.txt: {e}"))?;
    let f: Vec<&str> = line.split_whitespace().collect();
    let bseed: i64 = f[0].parse().map_err(|_| "bad bonus seed")?;
    let origin = (f[1].parse::<i32>().unwrap(), f[2].parse::<i32>().unwrap(), f[3].parse::<i32>().unwrap());
    let java_placed = f[4] == "true";
    let (dim, x0, z0, x1, z1) = read_region(dir).expect("region.txt");
    let src = data_source(generated);
    let g = pipeline_generator(&src, &dim, seed, dump_has_structures(dir));
    let mut map = terrain_box(&g, x0 - 2, z0 - 2, x1 + 2, z1 + 2);
    for z in z0 - 1..=z1 + 1 {
        for x in x0 - 1..=x1 + 1 {
            decorate_at(&g, &mut map, x, z);
        }
    }
    let (cx, cz) = (origin.0 >> 4, origin.2 >> 4);
    let mut taken: Vec<ProtoChunk> =
        (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| (dx, dz))).map(|(dx, dz)| map.remove(&(cx + dx, cz + dz)).unwrap()).collect();
    let placed = {
        let mut it = taken.iter_mut();
        let refs: [&mut ProtoChunk; 9] = std::array::from_fn(|_| it.next().unwrap());
        let mut region = mc_worldgen::region::WorldGenRegion::new(&g.core, refs);
        let mut rnd = mc_worldgen::structure::rand::legacy(bseed);
        mc_worldgen::feature::f_bonus::place_bonus_chest(&mut region, &mut rnd, origin)
    };
    for (i, c) in taken.into_iter().enumerate() {
        map.insert((cx + i as i32 % 3 - 1, cz + i as i32 / 3 - 1), c);
    }
    if placed != java_placed {
        return Err(format!("placed: rust {placed} java {java_placed}"));
    }
    let is_bonus_block = |s: &str| s.starts_with("minecraft:chest") || s.starts_with("minecraft:torch");
    let (mut rust_set, mut java_set) = (Vec::new(), Vec::new());
    let (mut rust_bes, mut java_bes) = (Vec::new(), Vec::new());
    for z in z0..=z1 {
        for x in x0..=x1 {
            let before = read_chunk(&dir.join("features").join(format!("c.{x}.{z}.nbt")));
            let after = read_chunk(&dir.join("bonus").join(format!("c.{x}.{z}.nbt")));
            let chunk = &map[&(x, z)];
            let min_y = before.min_section * 16;
            for (si, sec) in before.blocks.iter().enumerate() {
                for (i, &bv) in sec.iter().enumerate() {
                    let (ly, lz, lx) = (i >> 8, (i >> 4) & 15, i & 15);
                    let y = min_y + (si * 16 + ly) as i32;
                    let p = (x * 16 + lx as i32, y, z * 16 + lz as i32);
                    let b = mc_data::BlockState(bv as u16).to_string();
                    let a = mc_data::BlockState(after.blocks[si][i] as u16).to_string();
                    let rv = chunk.get(lx as i32, y, lz as i32).to_string();
                    if a != b && is_bonus_block(&a) {
                        java_set.push(format!("{p:?} {a}"));
                    }
                    if rv != b && is_bonus_block(&rv) {
                        rust_set.push(format!("{p:?} {rv}"));
                    }
                }
            }
            java_bes.extend(after.block_entities.iter().filter(|e| e.contains("spawn_bonus_chest")).cloned());
            rust_bes.extend(chunk.block_entities.iter().map(|(p, be)| rust_be(*p, be)).filter(|e| e.contains("spawn_bonus_chest")));
        }
    }
    rust_set.sort();
    java_set.sort();
    if rust_set != java_set || rust_bes != java_bes {
        return Err(format!("rust {rust_set:?} {rust_bes:?}\n    java {java_set:?} {java_bes:?}"));
    }
    Ok(format!("{} blocks {:?}, {:?}", rust_set.len(), rust_set, rust_bes))
}
