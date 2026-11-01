//! Shared helpers for the structure differential tools and tests (not an example by itself).
#![allow(dead_code)]

pub mod place;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mc_nbt::{Compound, Tag};
use mc_registry::{JarSource, ResourceSource};
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::structure::{StructureGenerator, StructureRegistry, nbt};

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The user's `server.jar` read without a JVM (worldgen JSON + structure templates).
pub fn source() -> Arc<dyn ResourceSource> {
    let jar = root().join("server.jar");
    Arc::new(JarSource::new(&jar).unwrap_or_else(|e| panic!("open {}: {e}", jar.display())))
}

pub fn generator(src: &Arc<dyn ResourceSource>, reg: &Arc<StructureRegistry>, dim: &str, seed: i64) -> StructureGenerator {
    let mut names: Vec<String> = src
        .list("data/minecraft/worldgen/biome/")
        .iter()
        .filter_map(|p| p.strip_prefix("data/minecraft/worldgen/biome/")?.strip_suffix(".json").map(|s| format!("minecraft:{s}")))
        .collect();
    names.sort();
    let noise = NoiseChunkGenerator::new(&**src, dim, seed, |n| names.iter().position(|x| x == n).map(|i| i as u16))
        .unwrap_or_else(|e| panic!("generator {dim}: {}", e.0));
    StructureGenerator::new(reg.clone(), noise).unwrap_or_else(|e| panic!("structures {dim}: {}", e.0))
}

pub fn read_gz_nbt(path: &Path) -> Compound {
    let raw = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut data).expect("gzip");
    let (_, tag, _) = mc_nbt::read_named(&data, mc_nbt::ReadLimits::UNLIMITED).expect("nbt");
    match tag {
        Tag::Compound(c) => c,
        _ => panic!("root not a compound"),
    }
}

#[derive(Default, Debug)]
pub struct StartStats {
    pub per_type: BTreeMap<String, [usize; 4]>, // matched, mismatched, missing_in_rust, extra_in_rust
    pub pieces_matched: usize,
    pub pieces_total: usize,
    pub first_diffs: Vec<String>,
}

impl StartStats {
    pub fn total(&self) -> [usize; 4] {
        let mut t = [0; 4];
        for v in self.per_type.values() {
            for i in 0..4 {
                t[i] += v[i];
            }
        }
        t
    }
    pub fn report(&self) -> String {
        let mut s = String::new();
        for (k, v) in &self.per_type {
            s.push_str(&format!("  {k:40} match {:5}  mismatch {:4}  missing {:4}  extra {:4}\n", v[0], v[1], v[2], v[3]));
        }
        let t = self.total();
        let all = t[0] + t[1] + t[2] + t[3];
        s.push_str(&format!(
            "  TOTAL starts: {} exact of {} ({:.4} %), mismatch {}, missing {}, extra {}; pieces exact {}/{}\n",
            t[0],
            all,
            if all == 0 { 0.0 } else { 100.0 * t[0] as f64 / all as f64 },
            t[1],
            t[2],
            t[3],
            self.pieces_matched,
            self.pieces_total
        ));
        s
    }
}

fn first_diff(path: &str, a: &Tag, b: &Tag) -> Option<String> {
    match (a, b) {
        (Tag::Compound(x), Tag::Compound(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                match (x.get(k), y.get(k)) {
                    (Some(p), Some(q)) => {
                        if let Some(d) = first_diff(&format!("{path}.{k}"), p, q) {
                            return Some(d);
                        }
                    }
                    (p, q) => return Some(format!("{path}.{k}: rust {:?} java {:?}", p.map(nbt::canonical), q.map(nbt::canonical))),
                }
            }
            None
        }
        (Tag::List(x), Tag::List(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path}: list len rust {} java {}", x.len(), y.len()));
            }
            for i in 0..x.len() {
                if let Some(d) = first_diff(&format!("{path}[{i}]"), &x.get(i).unwrap(), &y.get(i).unwrap()) {
                    return Some(d);
                }
            }
            None
        }
        _ => {
            let (ca, cb) = (nbt::canonical(a), nbt::canonical(b));
            if ca != cb { Some(format!("{path}: rust {ca} java {cb}")) } else { None }
        }
    }
}

/// Generate Rust starts for every chunk of the range (in parallel) and compare them with the
/// vanilla dump (`struct_oracle.sh starts`).
pub fn compare_starts(sg: &StructureGenerator, java: &Compound, x0: i32, z0: i32, x1: i32, z1: i32, threads: usize) -> StartStats {
    let mut want: BTreeMap<(String, i32, i32), Compound> = BTreeMap::new();
    if let Some(Tag::List(l)) = java.get("starts") {
        for c in l.as_compounds() {
            let id = c.get("id").and_then(|t| t.as_str()).unwrap_or("").to_string();
            let x = c.get("ChunkX").and_then(|t| t.as_i32()).unwrap_or(0);
            let z = c.get("ChunkZ").and_then(|t| t.as_i32()).unwrap_or(0);
            want.insert((id, x, z), c.clone());
        }
    }
    let rows: Vec<i32> = (z0..=z1).collect();
    let chunks: Vec<Vec<i32>> = rows.chunks(rows.len().div_ceil(threads.max(1))).map(|c| c.to_vec()).collect();
    let got: Vec<(String, i32, i32, Compound)> = std::thread::scope(|s| {
        let hs: Vec<_> = chunks
            .iter()
            .map(|zs| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    for &z in zs {
                        for x in x0..=x1 {
                            for st in sg.create_starts(ChunkPos::new(x, z)) {
                                let tag = nbt::start_to_nbt(sg, &st);
                                out.push((sg.reg.structures[st.structure].name.clone(), x, z, tag));
                            }
                        }
                    }
                    out
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let mut stats = StartStats::default();
    let mut seen = std::collections::HashSet::new();
    for (id, x, z, tag) in got {
        let key = (id.clone(), x, z);
        seen.insert(key.clone());
        let e = stats.per_type.entry(id.clone()).or_default();
        match want.get(&key) {
            None => {
                e[3] += 1;
                if stats.first_diffs.len() < 30 {
                    stats.first_diffs.push(format!("extra in rust: {id} at {x},{z}"));
                }
            }
            Some(j) => {
                let rt = Tag::Compound(tag.clone());
                let jt = Tag::Compound(j.clone());
                let rp = tag.get("Children").and_then(|t| t.as_list()).map(|l| l.len()).unwrap_or(0);
                let jp = j.get("Children").and_then(|t| t.as_list()).map(|l| l.len()).unwrap_or(0);
                stats.pieces_total += jp;
                if let (Some(Tag::List(a)), Some(Tag::List(b))) = (tag.get("Children"), j.get("Children")) {
                    for i in 0..a.len().min(b.len()) {
                        if nbt::canonical(&a.get(i).unwrap()) == nbt::canonical(&b.get(i).unwrap()) {
                            stats.pieces_matched += 1;
                        }
                    }
                }
                match first_diff(&format!("{id}@{x},{z}"), &rt, &jt) {
                    None => e[0] += 1,
                    Some(d) => {
                        e[1] += 1;
                        if stats.first_diffs.len() < 30 {
                            stats.first_diffs.push(format!("{d} (pieces rust {rp} java {jp})"));
                        }
                    }
                }
            }
        }
    }
    for (key, _) in want {
        if !seen.contains(&key) {
            stats.per_type.entry(key.0.clone()).or_default()[2] += 1;
            if stats.first_diffs.len() < 30 {
                stats.first_diffs.push(format!("missing in rust: {} at {},{}", key.0, key.1, key.2));
            }
        }
    }
    stats
}

/// One `struct_oracle.sh terrain` dump: block state ids per section (y, z, x order).
pub struct TerrainDump {
    pub x: i32,
    pub z: i32,
    pub min_section: i32,
    pub blocks: Vec<Vec<i32>>,
}

pub fn read_terrain_dump(path: &Path) -> TerrainDump {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let (_, root, _) = mc_nbt::read_named(&bytes, mc_nbt::ReadLimits::UNLIMITED).expect("nbt");
    let Tag::Compound(root) = root else { panic!("root not a compound") };
    let mut blocks = Vec::new();
    let mut min_section = i32::MAX;
    for s in root.get("sections").and_then(|t| t.as_list()).expect("sections").as_compounds() {
        let y = match s.get("Y") {
            Some(Tag::Byte(b)) => *b as i32,
            other => panic!("bad Y {other:?}"),
        };
        min_section = min_section.min(y);
        blocks.push(s.get("block_states").and_then(|t| t.as_int_array()).expect("block_states").to_vec());
    }
    let geti = |k: &str| root.get(k).and_then(|t| t.as_i32()).unwrap_or_else(|| panic!("{k}"));
    TerrainDump { x: geti("xPos"), z: geti("zPos"), min_section, blocks }
}

#[derive(Default, Debug)]
pub struct TerrainStats {
    pub chunks: usize,
    pub exact_chunks: usize,
    pub bearded_chunks: usize,
    pub blocks: u64,
    pub block_diff: u64,
    pub first_diffs: Vec<String>,
    pub starts_ms: f64,
    pub beard_build_ms: f64,
    pub terrain_ms: f64,
}

impl TerrainStats {
    pub fn report(&self, label: &str) -> String {
        format!(
            "{label}: {} chunks ({} exact, {} with a beardifier) | blocks {:.6}% ({} / {} differ) | starts {:.0} ms, beardifier build {:.2} ms/chunk, noise+surface {:.2} ms/chunk",
            self.chunks,
            self.exact_chunks,
            self.bearded_chunks,
            if self.blocks == 0 { 0.0 } else { 100.0 * (self.blocks - self.block_diff) as f64 / self.blocks as f64 },
            self.block_diff,
            self.blocks,
            self.starts_ms,
            self.beard_build_ms / self.chunks.max(1) as f64,
            self.terrain_ms / self.chunks.max(1) as f64,
        )
    }
}

/// Terrain (noise + surface, no carvers) with the Beardifier for every dumped chunk of `dir`
/// (`struct_oracle.sh terrain`): starts for the range ± 8 chunks, references, Beardifier per
/// chunk, biomes for the range ± 1, then noise + surface, compared block by block.
pub fn compare_terrain(sg: &StructureGenerator, dir: &Path, threads: usize) -> TerrainStats {
    use mc_worldgen::density::ContextSampler;
    use mc_worldgen::proto::ProtoChunk;
    use mc_worldgen::structure::beardifier::Beardifier;
    use mc_worldgen::structure::start::{StructureStart, create_references, group_references};
    use mc_worldgen::terrain::NoiseChunk;

    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "nbt"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no dumps in {}", dir.display());
    let java: Vec<TerrainDump> = files.iter().map(|p| read_terrain_dump(p)).collect();
    let (x0, x1) = (java.iter().map(|c| c.x).min().unwrap(), java.iter().map(|c| c.x).max().unwrap());
    let (z0, z1) = (java.iter().map(|c| c.z).min().unwrap(), java.iter().map(|c| c.z).max().unwrap());
    let mut stats = TerrainStats::default();

    let t = std::time::Instant::now();
    let rows: Vec<i32> = (z0 - 8..=z1 + 8).collect();
    let parts: Vec<Vec<i32>> = rows.chunks(rows.len().div_ceil(threads.max(1))).map(|c| c.to_vec()).collect();
    let starts: std::collections::HashMap<(i32, i32), Vec<StructureStart>> = std::thread::scope(|s| {
        let hs: Vec<_> = parts
            .iter()
            .map(|zs| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    for &z in zs {
                        for x in x0 - 8..=x1 + 8 {
                            out.push(((x, z), sg.create_starts(ChunkPos::new(x, z))));
                        }
                    }
                    out
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    stats.starts_ms = t.elapsed().as_secs_f64() * 1e3;

    let ng = &sg.noise;
    let core = &*ng.core;
    let mut protos: BTreeMap<(i32, i32), ProtoChunk> = BTreeMap::new();
    for z in z0 - 1..=z1 + 1 {
        for x in x0 - 1..=x1 + 1 {
            let mut p = ng.new_proto(ChunkPos::new(x, z));
            ng.fill_biomes(&mut p);
            protos.insert((x, z), p);
        }
    }
    for z in z0..=z1 {
        for x in x0..=x1 {
            let Some(jc) = java.iter().find(|c| c.x == x && c.z == z) else { continue };
            let pos = ChunkPos::new(x, z);
            let t = std::time::Instant::now();
            let refs = create_references(sg, pos, |p| starts.get(&(p.x, p.z)).map(|v| v.iter().collect()).unwrap_or_default());
            let mut referenced = Vec::new();
            for (structure, sources) in group_references(&refs) {
                for p in sources {
                    if let Some(st) = starts[&(p.x, p.z)].iter().find(|st| st.structure == structure && st.is_valid()) {
                        referenced.push(st);
                    }
                }
            }
            let beard = Beardifier::for_structures_in_chunk(sg, referenced, x, z);
            stats.beard_build_ms += t.elapsed().as_secs_f64() * 1e3;
            stats.bearded_chunks += beard.is_some() as usize;
            let t = std::time::Instant::now();
            let mut chunk = protos.remove(&(x, z)).unwrap();
            let mut nc = NoiseChunk::new(&core.state, &core.terrain, pos);
            nc.ctx.beardifier = beard.map(|b| std::sync::Arc::new(b) as std::sync::Arc<dyn ContextSampler>);
            nc.fill(&core.state, &core.terrain, &mut chunk);
            let center = ProtoChunk::biome_only(chunk.pos, chunk.min_y, chunk.height, chunk.biomes.clone());
            let region =
                |cx: i32, cz: i32| -> Option<&ProtoChunk> { if cx == x && cz == z { Some(&center) } else { protos.get(&(cx, cz)) } };
            ng.build_surface(&mut chunk, &mut nc, &region);
            stats.terrain_ms += t.elapsed().as_secs_f64() * 1e3;
            stats.chunks += 1;
            let mut diff = 0u64;
            let min_y = jc.min_section * 16;
            for (si, sec) in jc.blocks.iter().enumerate() {
                for (i, &javav) in sec.iter().enumerate() {
                    let (ly, lz, lx) = (i >> 8, (i >> 4) & 15, i & 15);
                    let y = min_y + (si * 16 + ly) as i32;
                    let rust = chunk.get(lx as i32, y, lz as i32).0 as i32;
                    stats.blocks += 1;
                    if rust != javav {
                        diff += 1;
                        if stats.first_diffs.len() < 12 {
                            stats.first_diffs.push(format!(
                                "block ({}, {y}, {}): rust {} java {}",
                                x * 16 + lx as i32,
                                z * 16 + lz as i32,
                                mc_data::BlockState(rust as u16),
                                mc_data::BlockState(javav as u16)
                            ));
                        }
                    }
                }
            }
            stats.block_diff += diff;
            stats.exact_chunks += (diff == 0) as usize;
            protos.insert((x, z), chunk);
        }
    }
    stats
}

/// Rows of `oracle/struct_terrain_campaign.txt`: (dimension, seed, name).
pub fn terrain_campaign() -> Vec<(String, i64, String)> {
    let path = root().join("crates/mc-worldgen/oracle/struct_terrain_campaign.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f[0].to_string(), f[1].parse().expect("seed"), f[6].to_string())
        })
        .collect()
}
