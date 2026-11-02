//! Shared differential-test logic: compare Rust generation with vanilla oracle dumps
//! (`c.<x>.<z>.nbt`, format documented in `tools/java-extractor/README.md`).

use std::collections::BTreeMap;
use std::path::Path;

use mc_nbt::{CompoundExt, ReadLimits, Tag, read_named};
use mc_registry::DirSource;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::proto::{Hm, ProtoChunk};

pub struct JavaChunk {
    pub x: i32,
    pub z: i32,
    pub min_section: i32,
    pub blocks: Vec<Vec<i32>>,
    pub biomes: Vec<Vec<String>>,
    pub heightmaps: BTreeMap<String, Vec<i32>>,
}

pub fn read_java_chunk(path: &Path) -> JavaChunk {
    let bytes = std::fs::read(path).unwrap();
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
    JavaChunk { x: root.get_i32("xPos").unwrap(), z: root.get_i32("zPos").unwrap(), min_section, blocks, biomes, heightmaps }
}

#[derive(Default, Debug, Clone)]
pub struct Stats {
    pub chunks: usize,
    pub blocks: u64,
    pub block_diff: u64,
    pub biomes: u64,
    pub biome_diff: u64,
    pub heights: u64,
    pub height_diff: u64,
    pub exact_chunks: usize,
    pub first_diffs: Vec<String>,
}

impl Stats {
    pub fn add(&mut self, o: &Stats) {
        self.chunks += o.chunks;
        self.blocks += o.blocks;
        self.block_diff += o.block_diff;
        self.biomes += o.biomes;
        self.biome_diff += o.biome_diff;
        self.heights += o.heights;
        self.height_diff += o.height_diff;
        self.exact_chunks += o.exact_chunks;
        for d in &o.first_diffs {
            if self.first_diffs.len() < 20 {
                self.first_diffs.push(d.clone());
            }
        }
    }
    pub fn rate(n: u64, d: u64) -> f64 {
        if n == 0 { 100.0 } else { 100.0 * (n - d) as f64 / n as f64 }
    }
    pub fn report(&self, label: &str) -> String {
        format!(
            "{label}: {} chunks ({} exact) | blocks {:.5}% ({} / {} differ) | biomes {:.5}% ({} / {} differ) | heightmaps {:.5}% ({} / {} differ)",
            self.chunks,
            self.exact_chunks,
            Self::rate(self.blocks, self.block_diff),
            self.block_diff,
            self.blocks,
            Self::rate(self.biomes, self.biome_diff),
            self.biome_diff,
            self.biomes,
            Self::rate(self.heights, self.height_diff),
            self.height_diff,
            self.heights
        )
    }
}

/// Stage selection matching the oracle's `chunks ... [mode]` argument.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Biomes,
    Noise,
    Surface,
    /// Whole vanilla `terrain` step: noise + surface + carvers + final heightmap priming.
    Carvers,
    /// Full public `generate_proto` path (biome cache + noise + surface + carvers), chunk by chunk.
    Generate,
}

/// Generate and compare every dumped chunk of `dir`. Biomes for the range (expanded by one
/// chunk) are generated first in z-major order, then terrain, exactly like the oracle.
pub fn compare_dir(generated: &Path, dir: &Path, dim: &str, seed: i64, mode: Mode) -> Stats {
    let src = DirSource::new(generated);
    let generator = NoiseChunkGenerator::new(&src, dim, seed, |_| Some(0)).unwrap();
    let mut files: Vec<_> =
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "nbt")).collect();
    files.sort();
    let java: Vec<JavaChunk> = files.iter().map(|p| read_java_chunk(p)).collect();
    let (x0, x1) = (java.iter().map(|c| c.x).min().unwrap(), java.iter().map(|c| c.x).max().unwrap());
    let (z0, z1) = (java.iter().map(|c| c.z).min().unwrap(), java.iter().map(|c| c.z).max().unwrap());
    let e = if mode == Mode::Biomes { 0 } else { 1 };
    mc_worldgen::climate::ParameterList::reset_thread_state();
    let mut protos: BTreeMap<(i32, i32), ProtoChunk> = BTreeMap::new();
    for z in z0 - e..=z1 + e {
        for x in x0 - e..=x1 + e {
            if mode == Mode::Generate {
                continue;
            }
            let mut p = generator.new_proto(ChunkPos::new(x, z));
            generator.fill_biomes(&mut p);
            protos.insert((x, z), p);
        }
    }
    let biome_name = |i: u16| generator.core.biomes.name(i).to_string();
    let mut total = Stats::default();
    for z in z0..=z1 {
        for x in x0..=x1 {
            let Some(jc) = java.iter().find(|c| c.x == x && c.z == z) else { continue };
            let mut chunk =
                if mode == Mode::Generate { generator.generate_proto(ChunkPos::new(x, z)) } else { protos.remove(&(x, z)).unwrap() };
            if mode != Mode::Biomes
                && mode != Mode::Generate
                && let Some(mut nc) = generator.fill_noise(&mut chunk)
                && (mode == Mode::Surface || mode == Mode::Carvers)
            {
                let center = ProtoChunk::biome_only(chunk.pos, chunk.min_y, chunk.height, chunk.biomes.clone());
                let region =
                    |cx: i32, cz: i32| -> Option<&ProtoChunk> { if cx == x && cz == z { Some(&center) } else { protos.get(&(cx, cz)) } };
                generator.build_surface(&mut chunk, &mut nc, &region);
                if mode == Mode::Carvers {
                    generator.generate_carvers(&mut chunk, &mut nc);
                }
            }
            if mode == Mode::Carvers {
                chunk.finish_terrain(&generator.core.terrain.motion);
            }
            let mut s = Stats { chunks: 1, ..Default::default() };
            let sections = jc.blocks.len();
            let min_y = jc.min_section * 16;
            for si in 0..sections {
                for i in 0..4096 {
                    let (ly, lz, lx) = (i >> 8, (i >> 4) & 15, i & 15);
                    let y = min_y + (si * 16 + ly) as i32;
                    let rust = if mode == Mode::Biomes { 0 } else { chunk.get(lx as i32, y, lz as i32).0 as i32 };
                    let javav = jc.blocks[si][i];
                    if mode != Mode::Biomes {
                        s.blocks += 1;
                        if rust != javav {
                            s.block_diff += 1;
                            if s.first_diffs.len() < 3 {
                                s.first_diffs.push(format!(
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
                for i in 0..64 {
                    let (qy, qz, qx) = (i >> 4, (i >> 2) & 3, i & 3);
                    let rb = biome_name(chunk.biomes[((si * 4 + qy) * 4 + qz) * 4 + qx]);
                    s.biomes += 1;
                    if rb != jc.biomes[si][i] {
                        s.biome_diff += 1;
                        if s.first_diffs.len() < 6 {
                            s.first_diffs
                                .push(format!("biome chunk ({x},{z}) section {si} q({qx},{qy},{qz}): rust {rb} java {}", jc.biomes[si][i]));
                        }
                    }
                }
            }
            if mode != Mode::Biomes {
                for hm in Hm::ALL {
                    let key = hm.serialization_key();
                    let (jh, rh) = (jc.heightmaps.get(key), chunk.heightmap_values(hm));
                    if jh.is_some() != rh.is_some() {
                        s.height_diff += 256;
                        s.heights += 256;
                        if s.first_diffs.len() < 8 {
                            s.first_diffs.push(format!(
                                "heightmap {key} chunk ({x},{z}): present in java {} rust {}",
                                jh.is_some(),
                                rh.is_some()
                            ));
                        }
                    }
                    if let (Some(jh), Some(rh)) = (jh, rh) {
                        for i in 0..256 {
                            s.heights += 1;
                            if jh[i] != rh[i] {
                                s.height_diff += 1;
                                if s.first_diffs.len() < 8 {
                                    s.first_diffs.push(format!("heightmap {key} chunk ({x},{z}) col {i}: rust {} java {}", rh[i], jh[i]));
                                }
                            }
                        }
                    }
                }
            }
            if s.block_diff == 0 && s.biome_diff == 0 && s.height_diff == 0 {
                s.exact_chunks = 1;
            }
            total.add(&s);
            protos.insert((x, z), chunk);
        }
    }
    total
}
