//! Pipeline tests on the official data (the repository's `server.jar`; skipped without it).
//!
//! * `proto_round_trip_is_exact`: terrain + decoration, saved at `features` and read back, is
//!   the identical proto chunk (blocks, biomes, all heightmaps, block entities, ticks, marks).
//! * `pregen_makes_full_lit_chunks`: a small pre-generation through the real `Game`.
//! * `determinism_1_vs_8_threads` (ignored, ~1 min): the same pre-generation with 1 and 8 worker
//!   threads gives byte-identical region records (`LastUpdate` aside).
//!
//! `cargo test -p mc-server --lib chunk::tests -- --include-ignored --nocapture`

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_nbt::{Compound, Tag};
use mc_world::ChunkPos;

use crate::game::Game;

pub(crate) fn jar() -> Option<PathBuf> {
    let jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    jar.is_file().then_some(jar)
}

/// A `Game` on a fresh world in `dir` (server.properties lines in `props`).
pub(crate) fn test_game(dir: &Path, props: &str, threads: usize) -> Option<Game> {
    let jar = jar()?;
    std::fs::write(dir.join("server.properties"), props).unwrap();
    let props = crate::config::properties::ServerProperties::load(&dir.join("server.properties")).unwrap();
    let lists = crate::config::lists::UserLists::load(dir).unwrap();
    let engine = crate::config::engine::EngineConfig::load(dir).unwrap();
    let (data, source) = crate::data::GameData::load(&jar).unwrap();
    let keypair = mc_protocol::crypto::ServerKeyPair::generate().unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let metrics = Arc::new(crate::metrics::Metrics::new());
    let shared = Arc::new(crate::shared::Shared::new(dir.to_path_buf(), props, lists, data, keypair, None, None, tx, metrics, engine));
    Some(Game::new(shared, rx, threads, Arc::from(source)).unwrap())
}

/// Run a pre-generation task to completion (game ticks without sleeping between them).
pub(crate) fn pregen_blocking(g: &mut Game, li: usize, center: ChunkPos, radius: i32, timeout: Duration) -> Duration {
    let started = Instant::now();
    let id = crate::game::pregen::start(g, li, center, radius);
    loop {
        g.tick += 1;
        g.chunk_tick();
        g.light_tick();
        crate::game::pregen::tick(g);
        g.unload_chunks();
        let t = g.pregen.tasks.iter().find(|t| t.id == id).expect("task");
        if t.state == crate::game::pregen::State::Done {
            break;
        }
        assert!(started.elapsed() < timeout, "pregen did not finish: {}/{}", t.done, t.total);
        std::thread::sleep(Duration::from_micros(300));
    }
    started.elapsed()
}

/// Every chunk record of a region folder, `LastUpdate` removed.
fn region_records(dir: &Path) -> BTreeMap<(i32, i32), Compound> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for f in rd.flatten() {
        let p = f.path();
        let Some((rx, rz)) = mc_anvil::parse_region_name(&p) else { continue };
        let mut r = mc_anvil::RegionFile::open_read_only(&p).unwrap();
        for i in 0..1024 {
            let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
            if let Ok(Some(mut c)) = r.read_nbt(x, z) {
                c.shift_remove("LastUpdate");
                out.insert((x, z), c);
            }
        }
    }
    out
}

#[test]
fn proto_round_trip_is_exact() {
    let Some(jar) = jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let (data, source) = crate::data::GameData::load(&jar).unwrap();
    let g = mc_worldgen::NoiseChunkGenerator::new(source.as_ref(), "minecraft:overworld", 12345, |b| data.registries.biome_id(b)).unwrap();
    let biomes = super::proto_io::BiomeMap::new(&g);
    let mut protos: Vec<mc_worldgen::proto::ProtoChunk> =
        (-1..=1).flat_map(|z| (-1..=1).map(move |x| ChunkPos::new(x, z))).map(|p| g.generate_proto(p)).collect();
    {
        let mut it = protos.iter_mut();
        let refs: [&mut mc_worldgen::proto::ProtoChunk; 9] = std::array::from_fn(|_| it.next().unwrap());
        g.decorate(refs);
    }
    let names = data.biome_names.clone();
    for (i, p) in protos.into_iter().enumerate() {
        let mut gc = super::proto_io::GenChunk::new(p);
        gc.status = if i == 4 { mc_world::ChunkStatus::Features } else { mc_world::ChunkStatus::Terrain };
        let d = super::proto_io::gen_to_data(&gc, &biomes);
        let nbt = d.to_nbt(&names).unwrap();
        let back = mc_anvil::ChunkData::from_nbt(nbt.clone(), -64, 384, &names).unwrap();
        let g2 = super::proto_io::data_to_gen(back, &g, &biomes).unwrap();
        let (a, b) = (&gc.proto, &g2.proto);
        assert_eq!(g2.status, gc.status);
        assert!(a.blocks == b.blocks, "blocks of chunk {i}");
        assert_eq!(a.biomes, b.biomes, "biomes of chunk {i}");
        for t in mc_worldgen::proto::Hm::ALL {
            assert_eq!(a.heightmap_values(t), b.heightmap_values(t), "heightmap {t:?} of chunk {i}");
        }
        assert_eq!(a.post_processing, b.post_processing);
        assert_eq!(a.block_ticks, b.block_ticks);
        assert_eq!(a.fluid_ticks, b.fluid_ticks);
        assert_eq!(a.block_entities.len(), b.block_entities.len());
        // saved again: identical record
        let again = super::proto_io::gen_to_data(&g2, &biomes).to_nbt(&names).unwrap();
        assert_eq!(nbt, again, "record of chunk {i} changes on a second save");
    }
}

#[test]
fn pregen_makes_full_lit_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let Some(mut g) = test_game(dir.path(), "level-seed=12345\nview-distance=4\n", 4) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let t = pregen_blocking(&mut g, 0, ChunkPos::new(20, 20), 2, Duration::from_secs(300));
    eprintln!("pregen 25 chunks: {:.2}s, stats {:?}", t.as_secs_f64(), g.levels[0].pipeline.stats);
    g.save_all(true, false);
    let recs = region_records(&crate::game::world::region_dir(&g.world_dir, "minecraft:overworld"));
    for x in 18..=22 {
        for z in 18..=22 {
            let r = recs.get(&(x, z)).unwrap_or_else(|| panic!("chunk {x},{z} saved"));
            assert_eq!(r.get("Status").and_then(|t| t.as_str()), Some("minecraft:full"));
            assert_eq!(r.get("isLightOn"), Some(&Tag::Byte(1)));
            let sections = r.get("sections").and_then(|t| t.as_list()).unwrap().as_compounds();
            assert!(sections.iter().any(|s| s.contains_key("SkyLight")), "sky light saved");
            assert!(r.get("structures").is_some());
        }
    }
    // proto rings are saved at their status
    let ring = recs.get(&(17, 20)).expect("ring chunk saved");
    let st = ring.get("Status").and_then(|t| t.as_str()).unwrap();
    assert!(["minecraft:initialize_light", "minecraft:light", "minecraft:features", "minecraft:terrain"].contains(&st), "{st}");
}

/// A record without the light of a chunk that is not lit yet (`initialize_light` rings hold
/// partial light from lit neighbours, recomputed when they are lit).
fn without_unlit_light(r: &Compound) -> Compound {
    let mut r = r.clone();
    let lit = matches!(r.get("Status").and_then(|t| t.as_str()), Some("minecraft:light" | "minecraft:spawn" | "minecraft:full"));
    if !lit && let Some(Tag::List(mc_nbt::List::Compound(list))) = r.get_mut("sections") {
        for s in list.iter_mut() {
            s.shift_remove("SkyLight");
            s.shift_remove("BlockLight");
        }
    }
    r
}

/// Which parts of two records differ (status, top-level keys, section fields by Y).
fn describe_diff(a: &Compound, b: &Compound) -> String {
    let st = |r: &Compound| r.get("Status").and_then(|t| t.as_str()).unwrap_or("?").to_string();
    let mut out = format!("status {} / {}", st(a), st(b));
    for (k, v) in a.iter() {
        if b.get(k) != Some(v) && k != "sections" {
            out.push_str(&format!("; key {k}"));
            if k == "block_entities" {
                let list = |r: &Compound| -> Vec<String> {
                    r.get("block_entities")
                        .and_then(|t| t.as_list())
                        .map(|l| {
                            l.as_compounds()
                                .iter()
                                .map(|c| {
                                    format!(
                                        "{}@{},{},{}",
                                        c.get("id").and_then(|t| t.as_str()).unwrap_or("?"),
                                        c.get("x").and_then(|t| t.as_i32()).unwrap_or(0),
                                        c.get("y").and_then(|t| t.as_i32()).unwrap_or(0),
                                        c.get("z").and_then(|t| t.as_i32()).unwrap_or(0)
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let (la, lb) = (list(a), list(b));
                out.push_str(&format!(
                    " (only a: {:?}; only b: {:?})",
                    la.iter().filter(|x| !lb.contains(x)).collect::<Vec<_>>(),
                    lb.iter().filter(|x| !la.contains(x)).collect::<Vec<_>>()
                ));
            }
        }
    }
    for k in b.keys() {
        if a.get(k).is_none() {
            out.push_str(&format!("; only-b {k}"));
        }
    }
    if let (Some(Tag::List(mc_nbt::List::Compound(sa))), Some(Tag::List(mc_nbt::List::Compound(sb)))) =
        (a.get("sections"), b.get("sections"))
    {
        if sa.len() != sb.len() {
            out.push_str(&format!("; {} / {} sections", sa.len(), sb.len()));
        }
        for (x, y) in sa.iter().zip(sb.iter()) {
            for (k, v) in x.iter() {
                if y.get(k) != Some(v) {
                    out.push_str(&format!("; section Y={:?} {k}", x.get("Y").and_then(|t| t.as_i32())));
                }
            }
            for (k, v) in y.iter() {
                if x.get(k).is_none() {
                    let range = match v {
                        Tag::ByteArray(b) => {
                            let nib = b.iter().flat_map(|&v| [v as u8 & 15, (v as u8) >> 4]);
                            let (lo, hi) = nib.fold((15u8, 0u8), |(lo, hi), n| (lo.min(n), hi.max(n)));
                            format!(" (nibbles {lo}..={hi})")
                        }
                        _ => String::new(),
                    };
                    out.push_str(&format!("; section Y={:?} only-b {k}{range}", x.get("Y").and_then(|t| t.as_i32())));
                }
            }
        }
    } else if a.get("sections") != b.get("sections") {
        out.push_str("; sections (other list type)");
    }
    out
}

/// A record without the SkyLight layers whose values equal what their absence means: all 15,
/// with the next layer above in the record having a bottom row of 15 (or no layer above) — a
/// missing sky layer reads the bottom row of the next layer up (vanilla
/// `SkyLightSectionStorage.getLightValue`). Such layers exist while a neighbouring section is
/// registered, so whether a border chunk saved one depends on when its unlit neighbour was
/// unloaded from the light engine (vanilla has the same order dependence); the light is equal.
fn without_implied_sky_layers(r: &Compound) -> Compound {
    let mut r = r.clone();
    if let Some(Tag::List(mc_nbt::List::Compound(list))) = r.get_mut("sections") {
        let mut idx: Vec<usize> = (0..list.len()).collect();
        idx.sort_by_key(|&i| list[i].get("Y").and_then(|t| t.as_i32()).unwrap_or(0));
        let mut absent_is_15 = true;
        for &i in idx.iter().rev() {
            let Some(Tag::ByteArray(b)) = list[i].get("SkyLight") else { continue };
            if b.len() != 2048 {
                continue;
            }
            if absent_is_15 && b.iter().all(|&v| v as u8 == 0xFF) {
                list[i].shift_remove("SkyLight");
            } else {
                // bottom row (y = 0): the first 256 nibbles
                absent_is_15 = b[..128].iter().all(|&v| v as u8 == 0xFF);
            }
        }
    }
    r
}

/// (byte-identical, differ only in not-yet-lit light, differ only in implied all-15 sky layers,
/// differ otherwise).
fn compare_runs(a: &BTreeMap<(i32, i32), Compound>, b: &BTreeMap<(i32, i32), Compound>) -> (usize, usize, usize, Vec<(i32, i32)>) {
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>(), "same chunks saved");
    let (mut exact, mut unlit_light_only, mut implied_sky) = (0, 0, 0);
    let mut diff = Vec::new();
    for (k, ra) in a {
        let rb = &b[k];
        if ra == rb {
            exact += 1;
        } else if without_unlit_light(ra) == without_unlit_light(rb) {
            unlit_light_only += 1;
        } else if without_implied_sky_layers(&without_unlit_light(ra)) == without_implied_sky_layers(&without_unlit_light(rb)) {
            implied_sky += 1;
        } else {
            diff.push(*k);
        }
    }
    (exact, unlit_light_only, implied_sky, diff)
}

#[test]
fn implied_sky_layers_are_only_the_redundant_ones() {
    let section = |y: i32, sky: Option<Vec<i8>>| {
        let mut c = Compound::new();
        c.insert("Y".into(), Tag::Byte(y as i8));
        if let Some(s) = sky {
            c.insert("SkyLight".into(), Tag::ByteArray(s));
        }
        c
    };
    let full = vec![-1i8; 2048];
    let mut dark_bottom = vec![-1i8; 2048];
    dark_bottom[0] = 0; // (0,0,0) = 0 light, so the section below it is not implied 15
    let rec = |secs: Vec<Compound>| {
        let mut r = Compound::new();
        r.insert("sections".into(), Tag::List(mc_nbt::List::Compound(secs)));
        r
    };
    // an all-15 layer under nothing (or under an all-15 one) is redundant
    let a = rec(vec![section(5, None), section(6, Some(full.clone())), section(7, None)]);
    let b = rec(vec![section(5, None), section(6, None), section(7, None)]);
    assert_eq!(without_implied_sky_layers(&a), without_implied_sky_layers(&b));
    // ... but not under a layer whose bottom row is not all 15
    let c = rec(vec![section(6, Some(full.clone())), section(7, Some(dark_bottom.clone()))]);
    let d = rec(vec![section(6, None), section(7, Some(dark_bottom))]);
    assert_ne!(without_implied_sky_layers(&c), without_implied_sky_layers(&d));
    // and a layer with any value below 15 is always kept
    let mut dim = full.clone();
    dim[100] = 0x7F;
    assert_ne!(without_implied_sky_layers(&rec(vec![section(6, Some(dim))])), without_implied_sky_layers(&rec(vec![section(6, None)])));
}

#[test]
#[ignore]
fn determinism_1_vs_8_threads() {
    let radius: i32 = std::env::var("MCRS_DET_RADIUS").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
    // `MCRS_DET_CENTER=x,z` / `MCRS_DET_SEED` pick another area (e.g. a structure region)
    let center = std::env::var("MCRS_DET_CENTER")
        .ok()
        .and_then(|v| v.split_once(',').and_then(|(x, z)| Some(ChunkPos::new(x.trim().parse().ok()?, z.trim().parse().ok()?))))
        .unwrap_or(ChunkPos::new(-30, 40));
    let seed = std::env::var("MCRS_DET_SEED").unwrap_or_else(|_| "12345".into());
    eprintln!("determinism: seed {seed}, centre {center}, radius {radius}");
    let mut games = Vec::new();
    let mut dirs = Vec::new();
    for threads in [1usize, 8] {
        let dir = tempfile::tempdir().unwrap();
        let Some(g) = test_game(dir.path(), &format!("level-seed={seed}\n"), threads) else {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        };
        games.push((threads, g));
        dirs.push(dir);
    }
    // phase 1: the square; phase 2: grown by 3 so phase 1's rings become full and lit
    for (phase, r) in [(1, radius), (2, radius + 3)] {
        let mut runs = Vec::new();
        for (threads, g) in games.iter_mut() {
            let t = pregen_blocking(g, 0, center, r, Duration::from_secs(1800));
            g.save_all(true, false);
            let recs = region_records(&crate::game::world::region_dir(&g.world_dir, "minecraft:overworld"));
            eprintln!(
                "phase {phase}, {threads} thread(s): {} chunks in {:.1}s, {} records",
                (2 * r + 1).pow(2),
                t.as_secs_f64(),
                recs.len()
            );
            runs.push(recs);
        }
        let (exact, unlit, implied_sky, diff) = compare_runs(&runs[0], &runs[1]);
        eprintln!(
            "phase {phase}: {exact} of {} records byte-identical, {unlit} differ only in the partial light of not-yet-lit ring chunks, {implied_sky} only in implied all-15 sky layers, {} differ otherwise",
            runs[0].len(),
            diff.len()
        );
        for k in diff.iter().take(10) {
            eprintln!("  differs: chunk {k:?}: {}", describe_diff(&runs[0][k], &runs[1][k]));
        }
        assert!(diff.is_empty(), "records differ: {:?}", &diff[..diff.len().min(10)]);
        if phase == 2 {
            // phase 1's ring (now full and lit): identical including light values
            for x in center.x - radius - 2..=center.x + radius + 2 {
                for z in center.z - radius - 2..=center.z + radius + 2 {
                    let (a, b) = (runs[0].get(&(x, z)), runs[1].get(&(x, z)));
                    assert_eq!(a.map(without_implied_sky_layers), b.map(without_implied_sky_layers), "chunk {x},{z} after it was lit");
                }
            }
        }
    }
}

// ---- differential against the official server --------------------------------------------------

/// One chunk of a `WgPipeline` dump (`crates/mc-worldgen/oracle`, `tools/java-extractor` layout).
struct Dump {
    min_section: i32,
    blocks: Vec<Vec<i32>>,
    biomes: Vec<Vec<String>>,
    heightmaps: BTreeMap<String, Vec<i32>>,
    block_entities: Vec<String>,
    entities: Vec<String>,
    block_ticks: Vec<String>,
    fluid_ticks: Vec<String>,
    post_processing: Vec<(i32, i32, i32)>,
}

fn be_key(c: &Compound) -> String {
    let g = |k: &str| c.get(k).and_then(|t| t.as_i32()).unwrap_or(0);
    let mut s = format!("{} {},{},{}", c.get("id").and_then(|t| t.as_str()).unwrap_or("?"), g("x"), g("y"), g("z"));
    if let Some(t) = c.get("LootTable").and_then(|t| t.as_str()) {
        s.push_str(&format!(" loot={t} seed={}", c.get("LootTableSeed").and_then(|t| t.as_i64()).unwrap_or(0)));
    }
    s
}

fn entity_key(c: &Compound) -> String {
    let pos: Vec<String> = c
        .get("Pos")
        .and_then(|t| t.as_list())
        .map(|l| l.iter().filter_map(|t| t.as_f64()).map(|v| format!("{v:.3}")).collect())
        .unwrap_or_default();
    format!("{} {}", c.get("id").and_then(|t| t.as_str()).unwrap_or("?"), pos.join(","))
}

fn tick_keys(list: Option<&Tag>) -> Vec<String> {
    let mut v: Vec<String> = list
        .and_then(|t| t.as_list())
        .map(|l| {
            l.as_compounds()
                .iter()
                .map(|t| {
                    let g = |k: &str| t.get(k).and_then(|v| v.as_i32()).unwrap_or(0);
                    format!("{} {},{},{} p={}", t.get("i").and_then(|v| v.as_str()).unwrap_or("?"), g("x"), g("y"), g("z"), g("p"))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn read_dump(path: &Path) -> Dump {
    // dumps may be stored gzipped (`c.x.z.nbt.gz`)
    let root = match std::fs::read(path) {
        Ok(bytes) => {
            let (_, root, _) = mc_nbt::read_named(&bytes, mc_nbt::ReadLimits::UNLIMITED).unwrap();
            let Tag::Compound(root) = root else { panic!("dump root") };
            root
        }
        Err(_) => {
            let gz = path.with_extension("nbt.gz");
            let limits = mc_anvil::Limits { max_bytes: 1 << 30, max_accounted: 1 << 30, ..mc_anvil::Limits::default() };
            mc_anvil::read_gzip_nbt_with(&gz, &limits).unwrap_or_else(|e| panic!("{}: {e}", gz.display()))
        }
    };
    let names: Vec<String> = root
        .get("biome_names")
        .and_then(|t| t.as_list())
        .map(|l| l.iter().filter_map(|t| t.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut d = Dump {
        min_section: i32::MAX,
        blocks: Vec::new(),
        biomes: Vec::new(),
        heightmaps: BTreeMap::new(),
        block_entities: Vec::new(),
        entities: Vec::new(),
        block_ticks: tick_keys(root.get("block_ticks")),
        fluid_ticks: tick_keys(root.get("fluid_ticks")),
        post_processing: Vec::new(),
    };
    for s in root.get("sections").and_then(|t| t.as_list()).unwrap().as_compounds() {
        let Some(Tag::Byte(y)) = s.get("Y") else { panic!("Y") };
        d.min_section = d.min_section.min(*y as i32);
        d.blocks.push(s.get("block_states").and_then(|t| t.as_int_array()).unwrap().to_vec());
        d.biomes.push(s.get("biomes").and_then(|t| t.as_int_array()).unwrap().iter().map(|&i| names[i as usize].clone()).collect());
    }
    if let Some(Tag::Compound(h)) = root.get("heightmaps") {
        for (k, v) in h {
            d.heightmaps.insert(k.clone(), v.as_int_array().unwrap().to_vec());
        }
    }
    d.block_entities =
        root.get("block_entities").and_then(|t| t.as_list()).map(|l| l.as_compounds().iter().map(be_key).collect()).unwrap_or_default();
    d.block_entities.sort();
    d.entities =
        root.get("entities").and_then(|t| t.as_list()).map(|l| l.as_compounds().iter().map(entity_key).collect()).unwrap_or_default();
    d.entities.sort();
    d.post_processing = root
        .get("post_processing")
        .and_then(|t| t.as_list())
        .map(|l| l.iter().filter_map(|t| t.as_int_array().map(|a| (a[0], a[1], a[2]))).collect())
        .unwrap_or_default();
    d.post_processing.sort();
    d
}

#[derive(Default, Debug)]
struct DiffStats {
    chunks: u64,
    exact: u64,
    blocks: u64,
    block_diff: u64,
    biome_diff: u64,
    height_diff: u64,
    be: u64,
    be_diff: u64,
    entity_diff: u64,
    tick_diff: u64,
    pp_diff: u64,
    examples: Vec<String>,
}

/// Compare one stored mcrs record (+ its entity records) with a dump chunk.
fn diff_chunk(rec: &Compound, ents: &[Compound], d: &Dump, names: &Vec<String>, s: &mut DiffStats) {
    let data = mc_anvil::ChunkData::from_nbt(rec.clone(), d.min_section * 16, (d.blocks.len() * 16) as u32, names).unwrap();
    let mut bad = false;
    for (si, sec) in data.chunk.sections.iter().enumerate() {
        let ours = sec.blocks.to_values();
        for (i, &v) in d.blocks[si].iter().enumerate() {
            s.blocks += 1;
            if ours[i] as i32 != v {
                s.block_diff += 1;
                bad = true;
            }
        }
        let bio: Vec<&str> = sec.biomes.to_values().into_iter().map(|b| names[b as usize].as_str()).collect();
        let n = bio.iter().zip(&d.biomes[si]).filter(|(a, b)| **a != b.as_str()).count();
        s.biome_diff += n as u64;
        bad |= n > 0;
    }
    for h in &data.chunk.heightmaps {
        let Some(v) = d.heightmaps.get(h.kind.key()) else { continue };
        let min_y = d.min_section * 16;
        let n = (0..256).filter(|&i| min_y + h.heights[i] as i32 != v[i]).count();
        s.height_diff += n as u64;
        bad |= n > 0;
    }
    // vanilla features-status dumps keep `DUMMY` placeholders; at `full` (mcrs's inner chunks are
    // full) `promotePendingBlockEntity` creates the block's own type: compare that on both sides
    let dummy_type = |key: &String| -> String {
        let Some(rest) = key.strip_prefix("DUMMY ") else { return key.clone() };
        let p: Vec<i32> = rest.split(',').filter_map(|v| v.parse().ok()).collect();
        let (x, y, z) = (p[0], p[1], p[2]);
        let si = ((y >> 4) - d.min_section) as usize;
        let id = d.blocks[si][(((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize];
        let ty = mc_data::BlockState::from_id(id as u32).and_then(|s| s.physical().block_entity_type).unwrap_or("DUMMY");
        format!("{ty} {rest}")
    };
    let mut want: Vec<String> = d.block_entities.iter().map(dummy_type).collect();
    want.sort();
    let mut bes: Vec<String> = data.block_entities.iter().map(be_key).map(|k| dummy_type(&k)).collect();
    bes.sort();
    s.be += d.block_entities.len() as u64;
    let only = |a: &[String], b: &[String]| a.iter().filter(|x| !b.contains(x)).take(3).cloned().collect::<Vec<_>>();
    if bes != want {
        s.be_diff += 1;
        bad = true;
        if s.examples.len() < 6 {
            s.examples.push(format!("BE {:?}: mcrs-only {:?} vanilla-only {:?}", data.chunk.pos, only(&bes, &want), only(&want, &bes)));
        }
    }
    let mut es: Vec<String> = ents.iter().map(entity_key).collect();
    es.sort();
    if es != d.entities {
        s.entity_diff += 1;
        bad = true;
        if s.examples.len() < 6 {
            s.examples.push(format!(
                "ENT {:?}: mcrs-only {:?} vanilla-only {:?}",
                data.chunk.pos,
                only(&es, &d.entities),
                only(&d.entities, &es)
            ));
        }
    }
    if tick_keys(rec.get("block_ticks")) != d.block_ticks || tick_keys(rec.get("fluid_ticks")) != d.fluid_ticks {
        s.tick_diff += 1;
        bad = true;
    }
    let pp: Vec<(i32, i32, i32)> = {
        let n = data.chunk.sections.len();
        let mut v = Vec::new();
        for (si, l) in super::proto_io::post_processing_from_nbt(&data.raw_extra, n).into_iter().enumerate() {
            for p in l {
                v.push((
                    data.chunk.pos.x * 16 + (p & 15) as i32,
                    d.min_section * 16 + si as i32 * 16 + ((p >> 4) & 15) as i32,
                    data.chunk.pos.z * 16 + ((p >> 8) & 15) as i32,
                ));
            }
        }
        v.sort();
        v
    };
    if pp != d.post_processing {
        s.pp_diff += 1;
        bad = true;
    }
    s.chunks += 1;
    if !bad {
        s.exact += 1;
    }
}

/// mcrs pre-generation vs the official server's `WgPipeline` (generate-structures=true, the same
/// z-then-x decoration order): for every dumped region `S` (decorated `S±1` by the oracle),
/// mcrs pre-generates `S` shrunk by one (it decorates the target ±2 = `S±1`, in the same order)
/// and every chunk of `S` is compared from mcrs's region files (blocks, biomes, heightmaps,
/// block entities with loot seeds, entities, scheduled ticks, post-processing marks).
/// `MCRS_ORACLE_DUMPS` = a dump folder of one seed (default: the structures campaign of 12345).
#[test]
#[ignore]
fn vanilla_pipeline_diff() {
    let root = std::env::var("MCRS_ORACLE_DUMPS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/worldgen-finish/dumps/pipeline_structures_12345"));
    let Ok(rd) = std::fs::read_dir(&root) else {
        eprintln!("skipping: no oracle dumps at {}", root.display());
        return;
    };
    let mut regions: Vec<(String, String, i32, i32, i32, i32)> = Vec::new();
    let mut seed = None;
    for e in rd.flatten() {
        let p = e.path();
        let Ok(r) = std::fs::read_to_string(p.join("region.txt")) else { continue };
        let f: Vec<&str> = r.split_whitespace().collect();
        let n = |i: usize| f[i].parse::<i32>().unwrap();
        regions.push((p.file_name().unwrap().to_string_lossy().into(), f[0].into(), n(1), n(2), n(3), n(4)));
        seed = std::fs::read_to_string(p.join("seed.txt")).ok().map(|s| s.trim().to_string());
    }
    regions.sort();
    let filter = std::env::var("MCRS_ORACLE_FILTER").unwrap_or_default();
    regions.retain(|r| r.0.contains(&filter));
    let seed = seed.expect("seed.txt");
    let dir = tempfile::tempdir().unwrap();
    let Some(mut g) = test_game(dir.path(), &format!("level-seed={seed}\n"), 8) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let spawn = g.world.spawn;
    let names = g.shared.data.biome_names.clone();
    let mut total = DiffStats::default();
    for (name, dim, x0, z0, x1, z1) in &regions {
        let li = g.levels.iter().position(|l| &l.name == dim).expect("dimension");
        let sc = ChunkPos::new(spawn.0 >> 4, spawn.2 >> 4);
        if li == 0 && x0 - 3 <= sc.x + 9 && sc.x - 9 <= x1 + 3 && z0 - 3 <= sc.z + 9 && sc.z - 9 <= z1 + 3 {
            eprintln!("{name}: skipped (overlaps the spawn search area around chunk {sc})");
            continue;
        }
        // S shrunk by one: centre + radius only for squares; otherwise one task per row band
        let (w, h) = (x1 - x0 + 1, z1 - z0 + 1);
        assert!(w >= 3 && h >= 3, "region {name} too small");
        // a pregen task is a square: cover the inner rectangle with a forced ticket instead
        g.levels[li].force_area(7, x0 + 1, z0 + 1, x1 - 1, z1 - 1);
        let started = Instant::now();
        loop {
            g.tick += 1;
            g.chunk_tick();
            g.light_tick();
            let done = (x0 + 1..=x1 - 1).all(|x| (z0 + 1..=z1 - 1).all(|z| g.levels[li].is_loaded(ChunkPos::new(x, z))));
            if done {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(1200), "{name} did not finish");
            std::thread::sleep(Duration::from_micros(300));
        }
        g.levels[li].unforce_area(7);
        g.save_all(true, false);
        let recs = region_records(&crate::game::world::region_dir(&g.world_dir, dim));
        let ents = region_records(&crate::game::world::entities_dir(&g.world_dir, dim));
        let mut s = DiffStats::default();
        let rdir = root.join(name).join("features");
        for x in *x0..=*x1 {
            for z in *z0..=*z1 {
                let d = read_dump(&rdir.join(format!("c.{x}.{z}.nbt")));
                let rec = recs.get(&(x, z)).unwrap_or_else(|| panic!("{name}: chunk {x},{z} not saved"));
                let mut e: Vec<Compound> = ents.get(&(x, z)).map(crate::entity::persist::chunk_entities).unwrap_or_default();
                if let Some(l) = rec.get("entities").and_then(|t| t.as_list()) {
                    e.extend(l.as_compounds().iter().cloned());
                }
                diff_chunk(rec, &e, &d, &names, &mut s);
            }
        }
        let examples = std::mem::take(&mut s.examples);
        eprintln!("{name} ({dim} {x0} {z0} {x1} {z1}): {:.1}s {s:?}", started.elapsed().as_secs_f64());
        for e in examples {
            eprintln!("    {e}");
        }
        for (a, b) in [
            (&mut total.chunks, s.chunks),
            (&mut total.exact, s.exact),
            (&mut total.blocks, s.blocks),
            (&mut total.block_diff, s.block_diff),
            (&mut total.biome_diff, s.biome_diff),
            (&mut total.height_diff, s.height_diff),
            (&mut total.be, s.be),
            (&mut total.be_diff, s.be_diff),
            (&mut total.entity_diff, s.entity_diff),
            (&mut total.tick_diff, s.tick_diff),
            (&mut total.pp_diff, s.pp_diff),
        ] {
            *a += b;
        }
    }
    eprintln!("TOTAL {total:?}");
    eprintln!(
        "blocks {:.5} % exact, {}/{} chunks fully exact",
        100.0 * (total.blocks - total.block_diff) as f64 / total.blocks.max(1) as f64,
        total.exact,
        total.chunks
    );
}

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()))
        .unwrap_or(0)
}

/// Memory per loaded full chunk: a forced 21x21 area of a noise world (441 full chunks + their
/// rings), RSS before/after and the size of the chunk data itself (block/biome palettes,
/// heightmaps, cached packet, light layers the engine keeps).
/// `cargo test -p mc-server --release --lib chunk::tests::memory_per_full_chunk -- --ignored --nocapture`
#[test]
#[ignore]
fn memory_per_full_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let Some(mut g) = test_game(dir.path(), "level-seed=12345\n", 8) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    // drop what the spawn search left loaded
    for _ in 0..400 {
        g.tick += 1;
        g.chunk_tick();
        g.light_tick();
        g.unload_chunks();
    }
    let before = rss_kib();
    let (c, r) = (ChunkPos::new(200, 200), 10);
    g.levels[0].force_area(9, c.x - r, c.z - r, c.x + r, c.z + r);
    let started = Instant::now();
    while !(c.x - r..=c.x + r).all(|x| (c.z - r..=c.z + r).all(|z| g.levels[0].is_loaded(ChunkPos::new(x, z)))) {
        g.tick += 1;
        g.chunk_tick();
        g.light_tick();
        assert!(started.elapsed() < Duration::from_secs(900));
        std::thread::sleep(Duration::from_micros(300));
    }
    // encode every chunk once (the packet cache is part of a loaded chunk's cost)
    let all: Vec<ChunkPos> = g.levels[0].chunks.keys().copied().collect();
    g.levels[0].encode_missing(&all);
    let after = rss_kib();
    let l = &g.levels[0];
    let n = l.chunks.len();
    let pipeline = l.pipeline.len();
    let packets: usize = l.chunks.values().filter_map(|c| c.packet.as_ref()).map(|p| p.len()).sum();
    let sections: usize = l
        .chunks
        .values()
        .map(|c| c.data.chunk.sections.iter().map(|s| s.blocks.to_disk().1.map_or(0, |d| d.len() * 8) + 128).sum::<usize>())
        .sum();
    let light: usize = l
        .chunks
        .keys()
        .map(|p| {
            l.light
                .saved_sections(*p)
                .iter()
                .map(|s| s.block_light.is_some() as usize * 2048 + s.sky_light.is_some() as usize * 2048)
                .sum::<usize>()
        })
        .sum();
    eprintln!(
        "{n} full chunks (+{pipeline} pipeline chunks): RSS +{:.1} MiB = {:.1} KiB per full chunk; per chunk: block/biome data ~{:.1} KiB, \
         cached packet {:.1} KiB, light layers {:.1} KiB (in {:.1}s)",
        (after.saturating_sub(before)) as f64 / 1024.0,
        after.saturating_sub(before) as f64 / n as f64,
        sections as f64 / 1024.0 / n as f64,
        packets as f64 / 1024.0 / n as f64,
        light as f64 / 1024.0 / n as f64,
        started.elapsed().as_secs_f64()
    );
}

// ---- light vs vanilla ---------------------------------------------------------------------------

/// Write a pre-generated world for the light comparison: `MCRS_LIGHT_WORLD=<server dir>`
/// (the world goes to `<dir>/world`), seed 12345, 21x21 chunks around chunk (300, 300).
#[test]
#[ignore]
fn make_light_world() {
    let Ok(dir) = std::env::var("MCRS_LIGHT_WORLD") else {
        eprintln!("skipping: set MCRS_LIGHT_WORLD");
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some(mut g) = test_game(&dir, "level-seed=12345\n", 8) else { return };
    let t = pregen_blocking(&mut g, 0, ChunkPos::new(300, 300), 10, Duration::from_secs(1800));
    g.save_all(true, false);
    for l in &g.levels {
        l.close_storage();
    }
    eprintln!("pregen 441 chunks in {:.1}s", t.as_secs_f64());
}

/// Light of two worlds (`MCRS_LIGHT_A` = mcrs, `MCRS_LIGHT_B` = the same world relit by the
/// official server) for the chunks of the 21x21 area whose 3x3 neighbourhood has identical
/// blocks in both (vanilla post-processes ticking chunks, which may move fluids).
#[test]
#[ignore]
fn compare_light_worlds() {
    let (Ok(a), Ok(b)) = (std::env::var("MCRS_LIGHT_A"), std::env::var("MCRS_LIGHT_B")) else {
        eprintln!("skipping: set MCRS_LIGHT_A and MCRS_LIGHT_B (world folders)");
        return;
    };
    let ra = region_records(&crate::game::world::region_dir(Path::new(&a), "minecraft:overworld"));
    let rb = region_records(&crate::game::world::region_dir(Path::new(&b), "minecraft:overworld"));
    // decoded block states (palette order differs between the two writers)
    let names: Vec<String> = {
        let jar = jar().expect("server.jar");
        crate::data::GameData::load(&jar).unwrap().0.biome_names.clone()
    };
    let blocks = |r: &Compound| -> Option<Vec<Vec<u16>>> {
        let d = mc_anvil::ChunkData::from_nbt(r.clone(), -64, 384, &names).ok()?;
        Some(d.chunk.sections.iter().map(|s| s.blocks.to_values()).collect())
    };
    let same_blocks = |x: i32, z: i32| -> bool {
        match (ra.get(&(x, z)), rb.get(&(x, z))) {
            (Some(p), Some(q)) => blocks(p).is_some() && blocks(p) == blocks(q),
            _ => false,
        }
    };
    let layer = |r: &Compound, y: i32, key: &str| -> Option<Vec<i8>> {
        r.get("sections")?.as_list()?.as_compounds().iter().find(|s| s.get("Y").and_then(|v| v.as_i32()) == Some(y))?.get(key).and_then(
            |t| match t {
                Tag::ByteArray(b) => Some(b.clone()),
                _ => None,
            },
        )
    };
    let (mut chunks, mut skipped, mut nibbles, mut nib_diff, mut sections, mut presence_diff) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut examples = Vec::new();
    // the outermost row/column of the area is excluded: vanilla's forceload makes the ring
    // around it ticking (and lit), mcrs leaves that ring at initialize_light like generation does
    for x in 291..=309 {
        for z in 291..=309 {
            if !(-1..=1).all(|dx| (-1..=1).all(|dz| same_blocks(x + dx, z + dz))) {
                skipped += 1;
                continue;
            }
            let (p, q) = (&ra[&(x, z)], &rb[&(x, z)]);
            chunks += 1;
            for y in -5..=20 {
                for key in ["SkyLight", "BlockLight"] {
                    sections += 1;
                    let (u, v) = (layer(p, y, key), layer(q, y, key));
                    if u.is_some() != v.is_some() {
                        presence_diff += 1;
                    }
                    let zero = vec![0i8; 2048];
                    let (u, v) = (u.unwrap_or_else(|| zero.clone()), v.unwrap_or_else(|| zero.clone()));
                    for i in 0..4096 {
                        nibbles += 1;
                        let (s, t) = ((u[i >> 1] as u8 >> ((i & 1) * 4)) & 15, (v[i >> 1] as u8 >> ((i & 1) * 4)) & 15);
                        if s != t {
                            nib_diff += 1;
                            if examples.len() < 8 {
                                examples.push(format!("{key} chunk {x},{z} section {y} index {i}: mcrs {s} vanilla {t}"));
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "light: {chunks} chunks compared ({skipped} skipped: blocks changed by vanilla post-processing nearby), \
         {nibbles} nibbles, {nib_diff} differ ({:.5} % exact); {sections} layers, {presence_diff} present on one side only",
        100.0 * (nibbles - nib_diff) as f64 / nibbles.max(1) as f64
    );
    for e in examples {
        eprintln!("  {e}");
    }
}

/// Which blocks the official server changed when it loaded the mcrs world (diagnostic for
/// `compare_light_worlds`).
#[test]
#[ignore]
fn light_world_block_changes() {
    let (Ok(a), Ok(b)) = (std::env::var("MCRS_LIGHT_A"), std::env::var("MCRS_LIGHT_B")) else { return };
    let ra = region_records(&crate::game::world::region_dir(Path::new(&a), "minecraft:overworld"));
    let rb = region_records(&crate::game::world::region_dir(Path::new(&b), "minecraft:overworld"));
    let names: Vec<String> = crate::data::GameData::load(&jar().unwrap()).unwrap().0.biome_names.clone();
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let (mut changed_chunks, mut pp_chunks) = (0, 0);
    for x in 290..=310 {
        for z in 290..=310 {
            let (Some(p), Some(q)) = (ra.get(&(x, z)), rb.get(&(x, z))) else { continue };
            let da = mc_anvil::ChunkData::from_nbt(p.clone(), -64, 384, &names).unwrap();
            let db = mc_anvil::ChunkData::from_nbt(q.clone(), -64, 384, &names).unwrap();
            let marks = super::proto_io::post_processing_from_nbt(&da.raw_extra, 24).iter().map(|l| l.len()).sum::<usize>();
            if marks > 0 {
                pp_chunks += 1;
            }
            let mut any = false;
            for (sa, sb) in da.chunk.sections.iter().zip(&db.chunk.sections) {
                for (u, v) in sa.blocks.to_values().into_iter().zip(sb.blocks.to_values()) {
                    if u != v {
                        any = true;
                        let k = format!("{} -> {}", mc_data::BlockState(u).block().name(), mc_data::BlockState(v).block().name());
                        *kinds.entry(k).or_default() += 1;
                    }
                }
            }
            changed_chunks += any as u32;
        }
    }
    eprintln!("{changed_chunks} of 441 chunks changed by vanilla on load ({pp_chunks} have post-processing marks)");
    for (k, n) in kinds.iter().take(20) {
        eprintln!("  {n:6} {k}");
    }
}

// ---- older worlds ---------------------------------------------------------------------------------

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, t) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            copy_dir(&p, &t);
        } else if e.file_name() != "session.lock" {
            std::fs::copy(&p, &t).unwrap();
        }
    }
}

/// A world written by the official 26.2 server (the datafix agent's verification world,
/// `MCRS_UPGRADE_WORLDS` = its `worlds` folder): level.dat, saved data, chunks and entity chunks
/// are upgraded by mc-datafix on load and written back at 5023; a pre-26.1 world (1.21.11) is
/// refused without touching it.
#[test]
#[ignore]
fn upgrades_26_2_world_and_refuses_old_layout() {
    let root = std::env::var("MCRS_UPGRADE_WORLDS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/datafix/worlds"));
    if !root.join("26.2/world/level.dat").is_file() || jar().is_none() {
        eprintln!("skipping: no 26.2 world at {} (or no server.jar)", root.display());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&root.join("26.2/world"), &dir.path().join("world"));
    let mut g = test_game(dir.path(), "level-seed=0\n", 4).expect("game");
    let lvl = mc_anvil::read_gzip_nbt(dir.path().join("world/level.dat")).unwrap();
    assert_eq!(lvl.get("Data").and_then(|d| d.as_compound()).and_then(|d| d.get("DataVersion")), Some(&Tag::Int(mc_data::WORLD_VERSION)));
    let (sx, _, sz) = g.world.spawn;
    let c = ChunkPos::new(sx >> 4, sz >> 4);
    let before = region_records(&crate::game::world::region_dir(&g.world_dir, "minecraft:overworld"));
    let old: Vec<(i32, i32)> = before
        .iter()
        .filter(|(k, r)| {
            (k.0 - c.x).abs() <= 2 && (k.1 - c.z).abs() <= 2 && r.get("DataVersion") != Some(&Tag::Int(mc_data::WORLD_VERSION))
        })
        .map(|(k, _)| *k)
        .collect();
    assert!(!old.is_empty(), "the 26.2 world has old records around its spawn");
    g.levels[0].force_area(3, c.x - 2, c.z - 2, c.x + 2, c.z + 2);
    let started = Instant::now();
    while !(c.x - 2..=c.x + 2).all(|x| (c.z - 2..=c.z + 2).all(|z| g.levels[0].is_loaded(ChunkPos::new(x, z)))) {
        assert!(g.levels[0].pipeline.failed.is_empty(), "failed records: {:?}", g.levels[0].pipeline.failed);
        assert!(started.elapsed() < Duration::from_secs(300), "area did not load");
        g.tick += 1;
        g.chunk_tick();
        g.light_tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    let upgraded = g.levels[0].pipeline.stats.upgraded;
    g.save_all(true, false);
    let after = region_records(&crate::game::world::region_dir(&g.world_dir, "minecraft:overworld"));
    for k in &old {
        assert_eq!(after[k].get("DataVersion"), Some(&Tag::Int(mc_data::WORLD_VERSION)), "chunk {k:?} written back at 5023");
    }
    eprintln!("26.2 world: {upgraded} records upgraded on load, {} rewritten at 5023", old.len());
    drop(g);

    // pre-26.1 layout: refused, nothing changed
    if root.join("1.21.11/world/level.dat").is_file() {
        let dir2 = tempfile::tempdir().unwrap();
        copy_dir(&root.join("1.21.11/world"), &dir2.path().join("world"));
        let before = std::fs::read(dir2.path().join("world/level.dat")).unwrap();
        std::fs::write(dir2.path().join("server.properties"), "level-seed=0\n").unwrap();
        let props = crate::config::properties::ServerProperties::load(&dir2.path().join("server.properties")).unwrap();
        let lists = crate::config::lists::UserLists::load(dir2.path()).unwrap();
        let engine = crate::config::engine::EngineConfig::load(dir2.path()).unwrap();
        let (data, source) = crate::data::GameData::load(&jar().unwrap()).unwrap();
        let keypair = mc_protocol::crypto::ServerKeyPair::generate().unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(crate::shared::Shared::new(
            dir2.path().to_path_buf(),
            props,
            lists,
            data,
            keypair,
            None,
            None,
            tx,
            Arc::new(crate::metrics::Metrics::new()),
            engine,
        ));
        let err = Game::new(shared, rx, 2, Arc::from(source)).err().expect("pre-26.1 world refused");
        eprintln!("1.21.11 world refused: {err}");
        assert!(err.to_string().contains("pre-26.1"), "{err}");
        assert_eq!(std::fs::read(dir2.path().join("world/level.dat")).unwrap(), before, "level.dat untouched");
    }
}
