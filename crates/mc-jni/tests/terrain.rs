//! The JNI-facing terrain entry point must equal `NoiseChunkGenerator::generate_proto` (noise +
//! surface + carvers, already verified against vanilla) when fed the same biomes, carver biomes
//! and Beardifier through the wire format, with the generator built from a resource blob and a
//! lossless (quantized) biome parameter list like the Fabric mod exports.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mc_registry::{DirSource, ResourceSource};
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::biome::BiomeSource;
use mc_worldgen::density::parse::Loader;
use mc_worldgen::proto::{Hm, ProtoChunk};
use mcrs_native::terrain::{INPUT_MAGIC, OUTPUT_MAGIC, RAW_SECTION};
use mcrs_native::{MemSource, NativeGenerator, create_generator, state_key};

fn generated() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
    if p.join("data/minecraft/worldgen").exists() {
        Some(p)
    } else {
        eprintln!("skipping: reference/generated missing (needs the official 26.3 data)");
        None
    }
}

/// Every file the generator may read, like the mod's registry export.
fn blob_from_dir(root: &Path) -> Vec<u8> {
    let dir = DirSource::new(root);
    let mut m = MemSource::new();
    for prefix in
        ["data/minecraft/worldgen/", "data/minecraft/dimension_type/", "data/minecraft/tags/block/", "data/minecraft/tags/worldgen/"]
    {
        for p in dir.list(prefix) {
            if p.contains("/structure") || p.contains("/template_pool") || p.contains("/processor_list") {
                continue;
            }
            m.insert(p.clone(), dir.read(&p).unwrap());
        }
    }
    m.to_blob()
}

fn palette_bits() -> Vec<i32> {
    let mut v = vec![0i32; 257];
    for (p, b) in v.iter_mut().enumerate().skip(1) {
        *b = match p {
            1 => 0,
            2..=16 => 4,
            _ => (usize::BITS - (p - 1).leading_zeros()) as i32,
        };
    }
    v
}

fn biome_names() -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let dir = generated().unwrap();
    for p in DirSource::new(&dir).list("data/minecraft/worldgen/biome/") {
        let n = p.trim_start_matches("data/minecraft/worldgen/biome/").trim_end_matches(".json");
        v.push(format!("minecraft:{n}"));
    }
    v
}

/// The level stem with the biome source as an explicit quantized list (what the mod exports).
fn stem_json(reference: &NoiseChunkGenerator, settings: &str, min_y: i32, height: i32, source: &serde_json::Value) -> String {
    let core = &*reference.core;
    let biome_source = match &core.biome_source {
        BiomeSource::MultiNoise(list) => {
            let biomes: Vec<serde_json::Value> = list
                .entries
                .iter()
                .map(|(p, b)| {
                    let q = [
                        p.temperature.min,
                        p.temperature.max,
                        p.humidity.min,
                        p.humidity.max,
                        p.continentalness.min,
                        p.continentalness.max,
                        p.erosion.min,
                        p.erosion.max,
                        p.depth.min,
                        p.depth.max,
                        p.weirdness.min,
                        p.weirdness.max,
                        p.offset,
                    ];
                    serde_json::json!({"biome": core.biomes.name(*b), "parameters": q})
                })
                .collect();
            serde_json::json!({"type": "mcrs:multi_noise_quantized", "biomes": biomes})
        }
        _ => source.clone(),
    };
    serde_json::json!({"min_y": min_y, "height": height, "has_skylight": true, "has_ceiling": false,
        "settings": settings, "biome_source": biome_source})
    .to_string()
}

struct Decoded {
    blocks: Vec<u16>,
    wswg: Vec<i32>,
    ofwg: Vec<i32>,
    post: Vec<i64>,
}

fn decode(out: &[i64]) -> Decoded {
    assert_eq!(out[0], OUTPUT_MAGIC);
    let sections = out[1] as usize;
    let mut i = 2;
    let mut blocks = Vec::with_capacity(sections * 4096);
    for _ in 0..sections {
        let p = out[i];
        i += 1;
        if p == RAW_SECTION {
            for k in 0..1024 {
                let v = out[i + k] as u64;
                for j in 0..4 {
                    blocks.push(((v >> (16 * j)) & 0xffff) as u16);
                }
            }
            i += 1024;
            continue;
        }
        let palette: Vec<u16> = out[i..i + p as usize].iter().map(|&v| v as u16).collect();
        i += p as usize;
        let bits = out[i] as usize;
        i += 1;
        if bits == 0 {
            blocks.extend(std::iter::repeat_n(palette[0], 4096));
            continue;
        }
        let per = 64 / bits;
        let longs = 4096usize.div_ceil(per);
        for k in 0..4096 {
            let w = out[i + k / per] as u64;
            let idx = (w >> ((k % per) * bits)) & ((1u64 << bits) - 1);
            blocks.push(palette[idx as usize]);
        }
        i += longs;
    }
    let wswg = out[i..i + 256].iter().map(|&v| v as i32).collect();
    i += 256;
    let ofwg = out[i..i + 256].iter().map(|&v| v as i32).collect();
    i += 256;
    let n = out[i] as usize;
    i += 1;
    let post = out[i..i + n].to_vec();
    i += n;
    assert_eq!(i, out.len());
    Decoded { blocks, wswg, ofwg, post }
}

fn input_for(reference: &NoiseChunkGenerator, native: &NativeGenerator, pos: ChunkPos, beard: &[i32]) -> Vec<i32> {
    let rc = &*reference.core;
    let nc = &*native.generator.core;
    let map = |b: u16| nc.biomes.get(rc.biomes.name(b)).expect("biome known to native generator") as i32;
    let mut v = vec![INPUT_MAGIC, pos.x, pos.z, 0, native.quarts as i32];
    for i in 0..9 {
        let p = ChunkPos::new(pos.x + i % 3 - 1, pos.z + i / 3 - 1);
        v.extend(reference.chunk_biomes(p).iter().map(|&b| map(b)));
    }
    for dx in -8..=8 {
        for dz in -8..=8 {
            v.push(map(rc.carver_biome(ChunkPos::new(pos.x + dx, pos.z + dz))));
        }
    }
    v.extend_from_slice(beard);
    v
}

fn compare(expected: &ProtoChunk, got: &Decoded, what: &str) {
    assert_eq!(expected.blocks.len(), got.blocks.len(), "{what}: block count");
    let diff = expected.blocks.iter().zip(&got.blocks).filter(|(a, b)| a != b).count();
    assert_eq!(diff, 0, "{what}: {diff} blocks differ");
    assert_eq!(expected.heightmap_values(Hm::WorldSurfaceWg).unwrap().to_vec(), got.wswg, "{what}: WORLD_SURFACE_WG");
    assert_eq!(expected.heightmap_values(Hm::OceanFloorWg).unwrap().to_vec(), got.ofwg, "{what}: OCEAN_FLOOR_WG");
    let mut post = Vec::new();
    for (sec, list) in expected.post_processing.iter().enumerate() {
        post.extend(list.iter().map(|&p| ((sec as i64) << 16) | p as i64));
    }
    assert_eq!(post, got.post, "{what}: post-processing marks");
}

fn check_dimension(dimension: &str, seed: i64, chunks: &[(i32, i32)]) {
    let Some(root) = generated() else { return };
    let dir = DirSource::new(&root);
    let names = biome_names();
    let ids = |n: &str| names.iter().position(|x| x == n).map(|i| i as u16);
    let reference = NoiseChunkGenerator::new(&dir, dimension, seed, ids).unwrap();
    let loader = Loader::new(&dir);
    let dim = mc_worldgen::settings::load_dimension(&loader, "minecraft:normal", dimension).unwrap();
    let stem = stem_json(&reference, &dim.settings_name, dim.min_y, dim.height, &dim.biome_source);
    let native = create_generator(dimension, seed, &blob_from_dir(&root), &stem, &names, &palette_bits(), false).unwrap();
    for &(x, z) in chunks {
        let pos = ChunkPos::new(x, z);
        let expected = reference.generate_proto(pos);
        let out = native.build_terrain(&input_for(&reference, &native, pos, &[0])).unwrap();
        compare(&expected, &decode(&out), &format!("{dimension} {x},{z}"));
    }
}

#[test]
fn overworld_terrain_matches_generate_proto() {
    // origin, an ocean / aquifer-heavy area, mountains, far coordinates
    check_dimension("minecraft:overworld", 12345, &[(0, 0), (-1, 3), (40, -25), (-317, 211), (6250, -6250)]);
}

#[test]
fn nether_and_end_terrain_match_generate_proto() {
    check_dimension("minecraft:the_nether", 987654321, &[(0, 0), (11, -7)]);
    check_dimension("minecraft:the_end", 987654321, &[(0, 0), (70, 70)]);
}

#[test]
fn beardifier_inputs_reach_the_noise() {
    let Some(root) = generated() else { return };
    let dir = DirSource::new(&root);
    let names = biome_names();
    let ids = |n: &str| names.iter().position(|x| x == n).map(|i| i as u16);
    let seed = 12345;
    let reference = NoiseChunkGenerator::new(&dir, "minecraft:overworld", seed, ids).unwrap();
    let loader = Loader::new(&dir);
    let dim = mc_worldgen::settings::load_dimension(&loader, "minecraft:normal", "minecraft:overworld").unwrap();
    let stem = stem_json(&reference, &dim.settings_name, dim.min_y, dim.height, &dim.biome_source);
    let native = create_generator("minecraft:overworld", seed, &blob_from_dir(&root), &stem, &names, &palette_bits(), false).unwrap();
    let pos = ChunkPos::new(0, 0);
    // one beard_box piece + one bury piece + one junction, like a village / ancient city
    let rigid1 = [2, 60, 3, 12, 70, 9, 3, 1];
    let rigid2 = [-6, 40, -6, 4, 50, 4, 1, 0];
    let affected = [-6 - 24, 40 - 24, -6 - 24, 12 + 24, 70 + 24, 9 + 24];
    let mut beard = vec![1];
    beard.extend_from_slice(&affected);
    beard.push(2);
    beard.extend_from_slice(&rigid1);
    beard.extend_from_slice(&rigid2);
    beard.extend_from_slice(&[1, 8, 64, 8]);
    let out = decode(&native.build_terrain(&input_for(&reference, &native, pos, &beard)).unwrap());
    // reference: same pipeline with the Beardifier set directly in the sampling context
    use mc_worldgen::structure::beardifier::{Beardifier, Rigid};
    use mc_worldgen::structure::data::TerrainAdjustment;
    use mc_worldgen::structure::geom::BoundingBox;
    use mc_worldgen::structure::jigsaw::{JigsawJunction, Projection};
    let bb = |v: &[i32]| BoundingBox { min_x: v[0], min_y: v[1], min_z: v[2], max_x: v[3], max_y: v[4], max_z: v[5] };
    let b = Beardifier {
        pieces: vec![
            Rigid { bb: bb(&rigid1), adjustment: TerrainAdjustment::BeardBox, ground_level_delta: 1 },
            Rigid { bb: bb(&rigid2), adjustment: TerrainAdjustment::Bury, ground_level_delta: 0 },
        ],
        junctions: vec![JigsawJunction { source_x: 8, source_ground_y: 64, source_z: 8, delta_y: 0, dest_projection: Projection::Rigid }],
        affected: bb(&affected),
    };
    let core = &*reference.core;
    let mut views: Vec<ProtoChunk> = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let p = ChunkPos::new(dx, dz);
            views.push(ProtoChunk::biome_only(p, core.dim_min_y, core.dim_height, (*reference.chunk_biomes(p)).clone()));
        }
    }
    let mut center = reference.new_proto(pos);
    center.biomes = views[4].biomes.clone();
    let mut nc = mc_worldgen::terrain::NoiseChunk::new(&core.state, &core.terrain, pos);
    nc.ctx.beardifier = Some(Arc::new(b));
    nc.fill(&core.state, &core.terrain, &mut center);
    let region = |x: i32, z: i32| -> Option<&ProtoChunk> {
        if !(-1..=1).contains(&x) || !(-1..=1).contains(&z) {
            return None;
        }
        Some(&views[((z + 1) * 3 + (x + 1)) as usize])
    };
    reference.build_surface(&mut center, &mut nc, &region);
    reference.generate_carvers(&mut center, &mut nc);
    compare(&center, &out, "beardified 0,0");
    // and the beard changed something compared to the plain chunk
    let plain = reference.generate_proto(pos);
    assert_ne!(plain.blocks, out.blocks, "the Beardifier inputs had no effect");
}

#[test]
fn bad_inputs_are_errors_not_panics() {
    let Some(root) = generated() else { return };
    let dir = DirSource::new(&root);
    let names = biome_names();
    let ids = |n: &str| names.iter().position(|x| x == n).map(|i| i as u16);
    let reference = NoiseChunkGenerator::new(&dir, "minecraft:the_end", 1, ids).unwrap();
    let loader = Loader::new(&dir);
    let dim = mc_worldgen::settings::load_dimension(&loader, "minecraft:normal", "minecraft:the_end").unwrap();
    let stem = stem_json(&reference, &dim.settings_name, dim.min_y, dim.height, &dim.biome_source);
    let native = create_generator("minecraft:the_end", 1, &blob_from_dir(&root), &stem, &names, &palette_bits(), false).unwrap();
    let good = input_for(&reference, &native, ChunkPos::new(0, 0), &[0]);
    assert!(native.build_terrain(&good).is_ok());
    for cut in [0, 1, 5, good.len() / 2, good.len() - 1] {
        assert!(native.build_terrain(&good[..cut]).is_err(), "cut {cut}");
    }
    let mut bad = good.clone();
    bad[10] = 9999; // biome index out of range
    assert!(native.build_terrain(&bad).is_err());
    let mut bad = good.clone();
    bad.push(1); // trailing
    assert!(native.build_terrain(&bad).is_err());
    let mut bad = good[..good.len() - 1].to_vec();
    bad.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, -5]); // negative rigid count
    assert!(native.build_terrain(&bad).is_err());
    // unknown generator pieces fail cleanly
    assert!(create_generator("x", 1, b"\x01", &stem, &names, &palette_bits(), false).is_err());
    assert!(create_generator("x", 1, &[], "{}", &names, &palette_bits(), false).is_err());
    let mut bits = palette_bits();
    bits[200] = 3;
    assert!(create_generator("minecraft:the_end", 1, &blob_from_dir(&root), &stem, &names, &bits, false).is_err());
}

#[test]
fn state_keys_are_canonical_and_unique() {
    let mut seen = std::collections::HashSet::new();
    for i in 0..mc_data::BlockState::COUNT {
        let s = mc_data::BlockState(i as u16);
        let k = state_key(s);
        assert!(k.starts_with("minecraft:"), "{k}");
        assert_eq!(mc_data::BlockState::parse(&k), Some(s), "{k}");
        assert!(seen.insert(k));
    }
    assert_eq!(state_key(mc_data::BlockState::AIR), "minecraft:air");
}

#[test]
fn biomes_match_fill_biomes() {
    let Some(root) = generated() else { return };
    let dir = DirSource::new(&root);
    let names = biome_names();
    let ids = |n: &str| names.iter().position(|x| x == n).map(|i| i as u16);
    for (dimension, seed, chunks) in [
        ("minecraft:overworld", 12345i64, &[(0, 0), (-1, 3), (40, -25), (-317, 211), (6250, -6250), (100, 100)][..]),
        ("minecraft:the_nether", 987654321, &[(0, 0), (11, -7), (-40, 22)][..]),
        ("minecraft:the_end", 987654321, &[(0, 0), (70, 70), (-200, 13)][..]),
    ] {
        let reference = NoiseChunkGenerator::new(&dir, dimension, seed, ids).unwrap();
        let loader = Loader::new(&dir);
        let dim = mc_worldgen::settings::load_dimension(&loader, "minecraft:normal", dimension).unwrap();
        let stem = stem_json(&reference, &dim.settings_name, dim.min_y, dim.height, &dim.biome_source);
        let native = create_generator(dimension, seed, &blob_from_dir(&root), &stem, &names, &palette_bits(), false).unwrap();
        let native_names: Vec<String> = native.generator.core.biomes.names().map(str::to_owned).collect();
        for &(x, z) in chunks {
            let expected = reference.chunk_biomes(ChunkPos::new(x, z));
            let got = native.build_biomes(x, z).expect("no R-tree tie expected in these chunks");
            assert_eq!(got.len(), expected.len());
            for (i, (&g, &e)) in got.iter().zip(expected.iter()).enumerate() {
                assert_eq!(native_names[g as usize], reference.core.biomes.name(e), "{dimension} {x},{z} quart {i}");
            }
        }
    }
}
