//! Structure placement vs vanilla, end to end through the generator pipeline: terrain (with the
//! Beardifier), then the features stage's `decorate` with the structure hooks installed, on data
//! whose biomes have no features and no carvers (same as `oracle/struct_place.py`'s data pack).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use super::*;
use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_registry::ResourceSource;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::density::ContextSampler;
use mc_worldgen::proto::ProtoChunk;
use mc_worldgen::structure::integration::StructureManager;
use mc_worldgen::structure::{StructureGenerator, StructureRegistry};
use mc_worldgen::terrain::NoiseChunk;

/// The vanilla data with every biome's `features` and `carvers` emptied.
struct StripSource(Arc<dyn ResourceSource>);

impl ResourceSource for StripSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let data = self.0.read(path)?;
        if path.starts_with("data/minecraft/worldgen/biome/") && path.ends_with(".json") {
            let mut v: serde_json::Value = serde_json::from_slice(&data).ok()?;
            v["features"] = serde_json::json!([]);
            v["carvers"] = serde_json::json!([]);
            return serde_json::to_vec(&v).ok();
        }
        Some(data)
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        self.0.list(prefix)
    }
}

/// One chunk of a vanilla region file (`r.X.Z.mca`, zlib), or `None`.
pub fn read_region_chunk(dir: &Path, x: i32, z: i32) -> Option<Compound> {
    let path = dir.join(format!("r.{}.{}.mca", x >> 5, z >> 5));
    let data = std::fs::read(path).ok()?;
    let i = (((x & 31) + (z & 31) * 32) * 4) as usize;
    let loc = u32::from_be_bytes(data.get(i..i + 4)?.try_into().ok()?);
    let off = ((loc >> 8) * 4096) as usize;
    if off == 0 {
        return None;
    }
    let len = u32::from_be_bytes(data.get(off..off + 4)?.try_into().ok()?) as usize;
    let comp = *data.get(off + 4)?;
    let body = data.get(off + 5..off + 4 + len)?;
    let mut raw = Vec::new();
    match comp {
        2 => flate2::read::ZlibDecoder::new(body).read_to_end(&mut raw).ok()?,
        1 => flate2::read::GzDecoder::new(body).read_to_end(&mut raw).ok()?,
        3 => {
            raw.extend_from_slice(body);
            raw.len()
        }
        _ => return None,
    };
    match mc_nbt::read_named(&raw, mc_nbt::ReadLimits::UNLIMITED).ok()?.1 {
        Tag::Compound(c) => Some(c),
        _ => None,
    }
}

/// Block states of a vanilla chunk compound by (section y, index y<<8|z<<4|x).
pub fn chunk_states(c: &Compound) -> HashMap<i32, Vec<BlockState>> {
    let mut out = HashMap::new();
    let Some(Tag::List(sections)) = c.get("sections") else { return out };
    for s in sections.as_compounds() {
        let y = match s.get("Y") {
            Some(Tag::Byte(b)) => *b as i32,
            _ => continue,
        };
        let Some(bs) = s.get("block_states").and_then(|t| t.as_compound()) else { continue };
        let Some(Tag::List(pal)) = bs.get("palette") else { continue };
        // 26.3 palettes: plain strings for property-less states, `{id, properties}` otherwise
        let parse = |name: &str, props: Option<&Compound>| -> BlockState {
            let mut lit = name.to_string();
            if let Some(p) = props {
                let kv: Vec<String> = p.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect();
                lit = format!("{name}[{}]", kv.join(","));
            }
            BlockState::parse(&lit).unwrap_or_else(|| panic!("unknown vanilla state {lit}"))
        };
        let palette: Vec<BlockState> = match pal {
            mc_nbt::List::String(v) => v.iter().map(|n| parse(n, None)).collect(),
            _ => pal
                .as_compounds()
                .iter()
                .map(|e| {
                    // heterogeneous lists wrap plain strings as `{"": value}`
                    let name =
                        e.get("id").or_else(|| e.get("Name")).or_else(|| e.get("")).and_then(|t| t.as_str()).unwrap_or("minecraft:air");
                    let props = e.get("properties").or_else(|| e.get("Properties")).and_then(|t| t.as_compound());
                    parse(name, props)
                })
                .collect(),
        };
        if palette.is_empty() {
            continue;
        }
        let mut states = vec![palette[0]; 4096];
        if palette.len() > 1
            && let Some(Tag::LongArray(data)) = bs.get("data")
        {
            let bits = (usize::BITS - (palette.len() - 1).leading_zeros()).max(4) as usize;
            let per = 64 / bits;
            for (i, st) in states.iter_mut().enumerate() {
                let w = data[i / per] as u64;
                let v = ((w >> ((i % per) * bits)) & ((1u64 << bits) - 1)) as usize;
                *st = palette[v.min(palette.len() - 1)];
            }
        }
        out.insert(y, states);
    }
    out
}

struct Target {
    dim: String,
    x0: i32,
    z0: i32,
    x1: i32,
    z1: i32,
    label: String,
}

#[derive(Default, Debug)]
pub struct TargetResult {
    pub run: String,
    pub label: String,
    pub blocks: u64,
    pub diff: u64,
    pub post_processing: u64,
    pub be_total: u64,
    pub be_diff: u64,
    pub missing: usize,
}

#[derive(Default, Debug)]
pub struct PlaceReport {
    pub targets: Vec<TargetResult>,
}

/// Run the comparison for the campaign rows whose run or label is in `only` (all when empty).
pub fn compare_placement(only: &[String]) -> PlaceReport {
    let mut report = PlaceReport::default();

    let campaign = std::fs::read_to_string(root().join("crates/mc-worldgen/oracle/struct_place_campaign.txt")).expect("campaign");
    let mut by_run: Vec<(String, Vec<Target>)> = Vec::new();
    for l in campaign.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = l.split_whitespace().collect();
        let t = Target {
            dim: f[1].into(),
            x0: f[2].parse().unwrap(),
            z0: f[3].parse().unwrap(),
            x1: f[4].parse().unwrap(),
            z1: f[5].parse().unwrap(),
            label: f[6].into(),
        };
        if !only.is_empty() && !only.iter().any(|o| o == f[0] || o == &t.label) {
            continue;
        }
        match by_run.iter_mut().find(|(n, _)| n == f[0]) {
            Some((_, v)) => v.push(t),
            None => by_run.push((f[0].into(), vec![t])),
        }
    }
    let src: Arc<dyn ResourceSource> = Arc::new(StripSource(source()));
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut names: Vec<String> = src
        .list("data/minecraft/worldgen/biome/")
        .iter()
        .filter_map(|p| p.strip_prefix("data/minecraft/worldgen/biome/")?.strip_suffix(".json").map(|s| format!("minecraft:{s}")))
        .collect();
    names.sort();
    let (mut total_blocks, mut total_diff, mut total_marked) = (0u64, 0u64, 0u64);
    for (run, targets) in by_run {
        let seed: i64 = run.trim_start_matches('s').parse().expect("run name is s<seed>");
        let world = root().join("run/worldgen-structures/place").join(&run).join("world");
        let mut dims: Vec<String> = targets.iter().map(|t| t.dim.clone()).collect();
        dims.dedup();
        for dim in dims {
            let region_dir = match dim.as_str() {
                "minecraft:overworld" => world.join("region"),
                "minecraft:the_nether" => world.join("DIM-1/region"),
                _ => world.join("DIM1/region"),
            };
            let region_dir =
                if region_dir.exists() { region_dir } else { world.join("dimensions").join(dim.replace(':', "/")).join("region") };
            let make = || {
                NoiseChunkGenerator::new(&*src, &dim, seed, |n| names.iter().position(|x| x == n).map(|i| i as u16))
                    .unwrap_or_else(|e| panic!("{}", e.0))
            };
            let sg = StructureGenerator::new(reg.clone(), make()).unwrap_or_else(|e| panic!("{}", e.0));
            let mgr = Arc::new(StructureManager::new(sg));
            let ng = make().with_structure_hooks(mgr.clone()).unwrap_or_else(|_| panic!("generator shared"));
            let core = &*ng.core;
            let ts: Vec<&Target> = targets.iter().filter(|t| t.dim == dim).collect();
            let t0 = std::time::Instant::now();
            let mut protos: HashMap<(i32, i32), ProtoChunk> = HashMap::new();
            // vanilla brings the targets' neighbours to FEATURES too (LIGHT needs them), so the
            // ring is decorated as well and its terrain needs one more chunk of margin
            for t in &ts {
                for z in t.z0 - 2..=t.z1 + 2 {
                    for x in t.x0 - 2..=t.x1 + 2 {
                        if protos.contains_key(&(x, z)) {
                            continue;
                        }
                        let pos = ChunkPos::new(x, z);
                        let mut c = ng.new_proto(pos);
                        c.biomes = (*ng.chunk_biomes(pos)).clone();
                        let mut nc = NoiseChunk::new(&core.state, &core.terrain, pos);
                        nc.ctx.beardifier = mgr.beardifier_for(pos).map(|b| Arc::new(b) as Arc<dyn ContextSampler>);
                        nc.fill(&core.state, &core.terrain, &mut c);
                        let views: Vec<ProtoChunk> = (-1..=1)
                            .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
                            .map(|(dx, dz)| {
                                let p = ChunkPos::new(x + dx, z + dz);
                                ProtoChunk::biome_only(p, c.min_y, c.height, (*ng.chunk_biomes(p)).clone())
                            })
                            .collect();
                        let region = |rx: i32, rz: i32| -> Option<&ProtoChunk> {
                            let (dx, dz) = (rx - x, rz - z);
                            if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
                                return None;
                            }
                            Some(&views[((dz + 1) * 3 + (dx + 1)) as usize])
                        };
                        ng.build_surface(&mut c, &mut nc, &region);
                        ng.generate_carvers(&mut c, &mut nc);
                        c.finish_terrain(&core.terrain.motion);
                        protos.insert((x, z), c);
                    }
                }
            }
            let terrain_s = t0.elapsed().as_secs_f64();
            let t1 = std::time::Instant::now();
            let mut order: Vec<(i32, i32)> = Vec::new();
            for t in &ts {
                for z in t.z0 - 1..=t.z1 + 1 {
                    for x in t.x0 - 1..=t.x1 + 1 {
                        if !order.contains(&(x, z)) {
                            order.push((x, z));
                        }
                    }
                }
            }
            order.sort_by_key(|&(x, z)| (z, x));
            for &(x, z) in &order {
                let mut taken: Vec<ProtoChunk> = Vec::with_capacity(9);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        taken.push(protos.remove(&(x + dx, z + dz)).expect("neighbour terrain"));
                    }
                }
                {
                    let [a, b, c, d, e, f, g, h, i] = &mut taken[..] else { unreachable!() };
                    ng.decorate([a, b, c, d, e, f, g, h, i]);
                }
                let mut it = taken.into_iter();
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        protos.insert((x + dx, z + dz), it.next().unwrap());
                    }
                }
            }
            let place_s = t1.elapsed().as_secs_f64();
            if let Ok(col) = std::env::var("MCRS_PLACE_COLUMN") {
                let v: Vec<i32> = col.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() == 4
                    && let Some(rc) = protos.get(&(v[0] >> 4, v[1] >> 4))
                {
                    let vc = read_region_chunk(&region_dir, v[0] >> 4, v[1] >> 4).map(|c| chunk_states(&c)).unwrap_or_default();
                    for y in (v[2]..=v[3]).rev() {
                        let (lx, lz) = (v[0] & 15, v[1] & 15);
                        let java =
                            vc.get(&(y >> 4)).map(|s| s[(((y & 15) << 8) | (lz << 4) | lx) as usize].to_string()).unwrap_or_default();
                        println!("  y={y:4} rust {} java {java}", rc.get(lx, y, lz));
                    }
                }
            }
            for t in &ts {
                let (mut blocks, mut diff, mut marked) = (0u64, 0u64, 0u64);
                let (mut be_total, mut be_diff) = (0u64, 0u64);
                let mut first = Vec::new();
                for z in t.z0..=t.z1 {
                    for x in t.x0..=t.x1 {
                        let Some(vc) = read_region_chunk(&region_dir, x, z) else {
                            first.push(format!("vanilla chunk {x},{z} missing"));
                            continue;
                        };
                        let status = vc.get("Status").and_then(|t| t.as_str()).unwrap_or("?").to_string();
                        if status != "minecraft:full" {
                            first.push(format!("vanilla chunk {x},{z} status {status}"));
                        }
                        let vs = chunk_states(&vc);
                        let rc = &protos[&(x, z)];
                        // block entities: id, loot table and loot seed
                        let mut java_be: Vec<String> = Vec::new();
                        if let Some(Tag::List(l)) = vc.get("block_entities") {
                            for b in l.as_compounds() {
                                let g = |k: &str| b.get(k).and_then(|t| t.as_i32()).unwrap_or(0);
                                let loot = b.get("LootTable").and_then(|t| t.as_str()).unwrap_or("");
                                let seed = if loot.is_empty() { 0 } else { b.get("LootTableSeed").and_then(|t| t.as_i64()).unwrap_or(0) };
                                java_be.push(format!(
                                    "{},{},{} {} {loot} {seed}",
                                    g("x"),
                                    g("y"),
                                    g("z"),
                                    b.get("id").and_then(|t| t.as_str()).unwrap_or("")
                                ));
                            }
                        }
                        let mut rust_be: Vec<String> = rc
                            .block_entities
                            .iter()
                            .map(|(p, b)| {
                                let id = b.id.or_else(|| rc.get(p.0 & 15, p.1, p.2 & 15).physical().block_entity_type).unwrap_or("");
                                let loot = b.loot_table.clone().unwrap_or_default();
                                let seed = if loot.is_empty() { 0 } else { b.loot_table_seed };
                                format!("{},{},{} {id} {loot} {seed}", p.0, p.1, p.2)
                            })
                            .collect();
                        java_be.sort();
                        rust_be.sort();
                        be_total += java_be.len() as u64;
                        for e in &java_be {
                            if !rust_be.contains(e) {
                                be_diff += 1;
                                if first.len() < 8 {
                                    first.push(format!("block entity java {e} not in rust"));
                                }
                            }
                        }
                        for e in &rust_be {
                            if !java_be.contains(e) && first.len() < 8 {
                                first.push(format!("block entity rust {e} not in java"));
                            }
                        }
                        let min_section = rc.min_y >> 4;
                        for (si, pp) in rc.post_processing.iter().enumerate() {
                            let _ = (si, pp);
                        }
                        for (sy, states) in &vs {
                            let si = (sy - min_section) as usize;
                            if si >= rc.post_processing.len() {
                                continue;
                            }
                            let marks: std::collections::HashSet<u16> = rc.post_processing[si].iter().copied().collect();
                            for (i, &v) in states.iter().enumerate() {
                                let (lx, ly, lz) = ((i & 15) as i32, (i >> 8) as i32, ((i >> 4) & 15) as i32);
                                let y = sy * 16 + ly;
                                let r = rc.get(lx, y, lz);
                                blocks += 1;
                                if r != v {
                                    let packed = (lx | (ly << 4) | (lz << 8)) as u16;
                                    // FULL-status post-processing (LevelChunk.postProcessGeneration):
                                    // marked positions, and fluid ticks spreading from them
                                    let vb = v.block().name();
                                    let fluid_tick = vb == "minecraft:bubble_column"
                                        || ((vb == "minecraft:water" || vb == "minecraft:lava")
                                            && (v.get("level") != Some("0") || r.is_air()));
                                    if marks.contains(&packed) || fluid_tick {
                                        marked += 1;
                                        continue;
                                    }
                                    diff += 1;
                                    if first.len() < 6 {
                                        first.push(format!("({}, {y}, {}): rust {r} java {v}", x * 16 + lx, z * 16 + lz));
                                    }
                                }
                            }
                        }
                    }
                }
                total_blocks += blocks;
                total_diff += diff;
                total_marked += marked;
                report.targets.push(TargetResult {
                    run: run.clone(),
                    label: t.label.clone(),
                    blocks,
                    diff,
                    post_processing: marked,
                    be_total,
                    be_diff,
                    missing: first.iter().filter(|f| f.starts_with("vanilla chunk")).count(),
                });
                println!(
                    "{run} {:<28} chunks {:>4} | blocks {:.6}% equal ({diff} differ, {marked} FULL-status post-processing) | block entities {}/{be_total} equal",
                    t.label,
                    (t.x1 - t.x0 + 1) * (t.z1 - t.z0 + 1),
                    if blocks == 0 { 0.0 } else { 100.0 * (blocks - diff - marked) as f64 / blocks as f64 },
                    be_total - be_diff
                );
                for f in first {
                    println!("      {f}");
                }
            }
            println!(
                "{run} {dim}: terrain {terrain_s:.1}s for {} chunks, decoration {place_s:.1}s for {} chunks",
                protos.len(),
                order.len()
            );
        }
    }
    println!("TOTAL blocks {total_blocks}, differ {total_diff} (+{total_marked} at post-processing marks)");
    report
}
