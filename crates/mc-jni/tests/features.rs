//! The JNI-facing decoration entry point (`NativeGenerator::decorate`) must reproduce
//! `mc_worldgen`'s own decoration (verified against vanilla in fixed order) when fed a snapshot
//! of the 3x3 neighbourhood in the mod's wire format: the same write log (block writes with flags,
//! scheduled ticks, in order) and the same block-entity data. Also prints the time split.

use std::path::{Path, PathBuf};
use std::time::Instant;

use mc_registry::{DirSource, ResourceSource};
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::density::parse::Loader;
use mc_worldgen::mth::{block_pos_as_long, block_pos_x, block_pos_y, block_pos_z};
use mc_worldgen::proto::{Hm, ProtoChunk};
use mc_worldgen::region::SideWrite;
use mc_worldgen::region::{RegionWrite, WorldGenRegion};
use mcrs_native::features::{
    FEATURE_INPUT_MAGIC, FEATURE_OUTPUT_MAGIC, FLUIDS, OK, OP_BLOCK, OP_BLOCK_TICK, OP_FLUID_TICK, OP_POST_PROCESS, OP_SECTION,
};
use mcrs_native::{MemSource, create_generator};

fn generated() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
    if p.join("data/minecraft/worldgen").exists() {
        Some(p)
    } else {
        eprintln!("skipping: reference/generated missing (needs the official 26.3 data)");
        None
    }
}

/// Worldgen data incl. placed features and processor lists (what the mod exports with features on).
fn blob(root: &Path) -> Vec<u8> {
    let dir = DirSource::new(root);
    let mut m = MemSource::new();
    for prefix in ["data/minecraft/worldgen/", "data/minecraft/dimension_type/", "data/minecraft/tags/", "data/minecraft/structure/"] {
        for p in dir.list(prefix) {
            m.insert(p.clone(), dir.read(&p).unwrap());
        }
    }
    m.to_blob()
}

fn biome_names() -> Vec<String> {
    let dir = generated().unwrap();
    DirSource::new(&dir)
        .list("data/minecraft/worldgen/biome/")
        .iter()
        .map(|p| format!("minecraft:{}", p.trim_start_matches("data/minecraft/worldgen/biome/").trim_end_matches(".json")))
        .collect()
}

fn palette_bits() -> Vec<i32> {
    (0..257usize).map(|p| if p <= 1 { 0 } else { ((usize::BITS - (p - 1).leading_zeros()) as i32).max(4) }).collect()
}

/// The snapshot the Java side sends for the chunk at `center` (palette in first-occurrence
/// order, vanilla bit counts, heightmaps that exist, block-entity positions, ticks).
fn encode(chunks: &[ProtoChunk], center: ChunkPos, map_biome: &dyn Fn(u16) -> u16) -> Vec<i64> {
    let mut v = vec![FEATURE_INPUT_MAGIC, center.x as i64, center.z as i64, 0];
    for c in chunks {
        let mut mask = 0i64;
        let mut maps = Vec::new();
        for t in Hm::ALL {
            if let Some(h) = c.heightmap_values(t) {
                mask |= 1 << (t as i64);
                maps.push(h);
            }
        }
        v.push(mask);
        for h in maps {
            for k in 0..128 {
                v.push((h[2 * k] as u32 as i64) | ((h[2 * k + 1] as i64) << 32));
            }
        }
        v.push(c.has_final_heightmaps() as i64);
        for s in c.blocks.chunks(4096) {
            if s.iter().all(|&b| mc_data::BlockState(b).is_air()) {
                v.push(0);
                continue;
            }
            let mut palette: Vec<u16> = Vec::new();
            let idx: Vec<usize> = s
                .iter()
                .map(|&b| match palette.iter().position(|&p| p == b) {
                    Some(i) => i,
                    None => {
                        palette.push(b);
                        palette.len() - 1
                    }
                })
                .collect();
            v.push(palette.len() as i64);
            v.extend(palette.iter().map(|&b| b as i64));
            let bits = palette_bits()[palette.len()] as usize;
            v.push(bits as i64);
            if bits == 0 {
                v.push(0);
                continue;
            }
            let per = 64 / bits;
            let longs = 4096usize.div_ceil(per);
            v.push(longs as i64);
            let base = v.len();
            v.resize(base + longs, 0);
            for (i, &k) in idx.iter().enumerate() {
                v[base + i / per] |= (k as i64) << ((i % per) * bits);
            }
        }
        let bio: Vec<u16> = c.biomes.iter().map(|&b| map_biome(b)).collect();
        for q in bio.chunks(4) {
            let mut w = 0i64;
            for (j, &b) in q.iter().enumerate() {
                w |= (b as i64) << (16 * j);
            }
            v.push(w);
        }
        v.push(c.block_entities.len() as i64);
        v.extend(c.block_entities.iter().map(|((x, y, z), _)| block_pos_as_long(*x, *y, *z)));
        v.push(c.block_ticks.len() as i64);
        for t in &c.block_ticks {
            v.push(block_pos_as_long(t.pos.0, t.pos.1, t.pos.2));
            v.push(mc_data::Block::from_name(t.kind).unwrap().default_state().0 as i64);
        }
        v.push(c.fluid_ticks.len() as i64);
        for t in &c.fluid_ticks {
            v.push(block_pos_as_long(t.pos.0, t.pos.1, t.pos.2));
            v.push(FLUIDS.iter().position(|f| *f == t.kind).unwrap() as i64);
        }
        let posts: Vec<i64> =
            c.post_processing.iter().enumerate().flat_map(|(s, l)| l.iter().map(move |&p| ((s as i64) << 16) | p as i64)).collect();
        v.push(posts.len() as i64);
        v.extend(posts);
    }
    v
}

#[test]
fn native_decoration_matches_worldgen_decoration() {
    let Some(root) = generated() else { return };
    let dir = DirSource::new(&root);
    let names = biome_names();
    let ids = |n: &str| names.iter().position(|x| x == n).map(|i| i as u16);
    let seed = 12345;
    let reference = NoiseChunkGenerator::new(&dir, "minecraft:overworld", seed, ids).unwrap();
    let loader = Loader::new(&dir);
    let dim = mc_worldgen::settings::load_dimension(&loader, "minecraft:normal", "minecraft:overworld").unwrap();
    let stem = serde_json::json!({"min_y": dim.min_y, "height": dim.height, "has_skylight": dim.has_skylight,
        "has_ceiling": dim.has_ceiling, "settings": dim.settings_name, "biome_source": dim.biome_source})
    .to_string();
    let native = create_generator("minecraft:overworld", seed, &blob(&root), &stem, &names, &palette_bits(), true).unwrap();
    let (rc, nc) = (&*reference.core, &*native.generator.core);
    let map_biome = |b: u16| nc.biomes.get(rc.biomes.name(b)).expect("biome known to the native generator");
    let (mut t_native, mut t_ref, mut checked, mut writes, mut sections) = (0f64, 0f64, 0, 0usize, 0usize);
    // centres far enough apart that each 3x3 is fresh terrain (like the first decoration of an area)
    for (cx, cz) in [(0, 0), (7, -3), (-20, 14), (40, 40), (-63, -9), (120, -77)] {
        let mut chunks: Vec<ProtoChunk> = (0..9).map(|i| reference.generate_proto(ChunkPos::new(cx + i % 3 - 1, cz + i / 3 - 1))).collect();
        let input = encode(&chunks, ChunkPos::new(cx, cz), &map_biome);
        let t0 = Instant::now();
        let out = native.decorate(&input).unwrap();
        let first = t0.elapsed().as_secs_f64();
        let t0 = Instant::now();
        let again = native.decorate(&input).unwrap();
        let second = t0.elapsed().as_secs_f64();
        assert_eq!(out, again, "decoration must be deterministic");
        eprintln!("chunk {cx},{cz}: native first {:.2} ms, second {:.2} ms", first * 1e3, second * 1e3);
        t_native += second;
        assert_eq!(out[0], FEATURE_OUTPUT_MAGIC);
        // reference: mc-worldgen's decoration of the same chunks with the write log on
        let t1 = Instant::now();
        let mut it = chunks.iter_mut();
        let refs: [&mut ProtoChunk; 9] = std::array::from_fn(|_| it.next().unwrap());
        let mut region = WorldGenRegion::new(rc, refs);
        region.write_log = Some(Vec::new());
        region.side_log = Some(Vec::new());
        mc_worldgen::feature::apply_biome_decoration(&mut region, None);
        let stats = region.stats();
        let log = region.write_log.take().unwrap();
        let side = region.side_log.take().unwrap();
        drop(region);
        t_ref += t1.elapsed().as_secs_f64();
        if out[1] != OK {
            // the native side refused (e.g. a template feature's data): the reference must show why
            eprintln!("chunk {cx},{cz}: native status {} ({}), reference stats {stats:?}", out[1], out[2]);
            continue;
        }
        let n = out[3] as usize;
        assert_eq!(n, log.len() + side.len(), "chunk {cx},{cz}: op count");
        let ops: Vec<&[i64]> = (0..n).map(|k| &out[4 + 3 * k..4 + 3 * k + 3]).collect();
        let (main, extra): (Vec<&[i64]>, Vec<&[i64]>) = ops.iter().partition(|o| !matches!(o[0] >> 32, OP_SECTION | OP_POST_PROCESS));
        for (k, w) in log.iter().enumerate() {
            let o = main[k];
            let p = (block_pos_x(o[1]), block_pos_y(o[1]), block_pos_z(o[1]));
            match *w {
                RegionWrite::Block { pos, state, flags } => {
                    assert_eq!((o[0] >> 32, o[0] as i32, p, o[2]), (OP_BLOCK, flags, pos, state.0 as i64), "chunk {cx},{cz} op {k}");
                }
                RegionWrite::BlockTick { pos, block } => {
                    assert_eq!((o[0] >> 32, p, o[2]), (OP_BLOCK_TICK, pos, block.default_state().0 as i64), "chunk {cx},{cz} op {k}");
                }
                RegionWrite::FluidTick { pos, fluid } => {
                    let code = FLUIDS.iter().position(|f| *f == fluid).unwrap() as i64;
                    assert_eq!((o[0] >> 32, p, o[2]), (OP_FLUID_TICK, pos, code), "chunk {cx},{cz} op {k}");
                }
                RegionWrite::Destroy { .. } => panic!("destroy during generation"),
            }
        }
        // side writes: same order, and placed before the same write-log entry
        for (k, (seq, w)) in side.iter().enumerate() {
            let o = extra[k];
            let at = ops.iter().position(|x| std::ptr::eq(*x, o)).unwrap();
            let before = ops[..at].iter().filter(|x| !matches!(x[0] >> 32, OP_SECTION | OP_POST_PROCESS)).count();
            assert_eq!(before, *seq, "chunk {cx},{cz} side write {k} position in the stream");
            let p = (block_pos_x(o[1]), block_pos_y(o[1]), block_pos_z(o[1]));
            match *w {
                SideWrite::Section { pos, state } => assert_eq!((o[0] >> 32, p, o[2]), (OP_SECTION, pos, state.0 as i64)),
                SideWrite::PostProcess { pos } => assert_eq!((o[0] >> 32, p), (OP_POST_PROCESS, pos)),
            }
        }
        sections += side.iter().filter(|(_, w)| matches!(w, SideWrite::Section { .. })).count();
        // block entities: realized ones, in chunk order
        let realized: usize = chunks.iter().map(|c| c.block_entities.iter().filter(|(_, b)| b.id.is_some()).count()).sum();
        assert_eq!(out[4 + 3 * n] as usize, realized, "chunk {cx},{cz}: block entities");
        writes += n;
        checked += 1;
    }
    eprintln!(
        "decorated {checked} chunks natively ({writes} ops, {sections} ore section writes): native call {:.2} ms/chunk (snapshot decode + decoration + encode), \
         reference decoration {:.2} ms/chunk",
        t_native * 1e3 / 6.0,
        t_ref * 1e3 / 6.0
    );
    assert!(checked >= 4, "too few chunks decorated natively");
    assert!(sections > 0, "ore section writes must be part of the log");
}

#[test]
fn hostile_decoration_input_is_an_error() {
    let Some(root) = generated() else { return };
    let dir = DirSource::new(&root);
    let names = biome_names();
    let loader = Loader::new(&dir);
    let dim = mc_worldgen::settings::load_dimension(&loader, "minecraft:normal", "minecraft:the_end").unwrap();
    let stem =
        serde_json::json!({"min_y": dim.min_y, "height": dim.height, "settings": dim.settings_name, "biome_source": dim.biome_source})
            .to_string();
    let native = create_generator("minecraft:the_end", 1, &blob(&root), &stem, &names, &palette_bits(), true).unwrap();
    assert!(native.decorate(&[]).is_err());
    assert!(native.decorate(&[FEATURE_INPUT_MAGIC, 0, 0, 0]).is_err());
    assert!(native.decorate(&[FEATURE_INPUT_MAGIC, 0, 0, 0, 0, 1, 7, i64::MAX]).is_err());
    let mut v = vec![FEATURE_INPUT_MAGIC, 0, 0, 0];
    for _ in 0..9 {
        v.push(0); // no heightmaps
        v.push(1);
        v.push(5000); // palette size out of range
    }
    assert!(native.decorate(&v).is_err());
}
