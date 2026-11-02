//! Public API checks: `ChunkGenerator::generate` output mirrors the staged pipeline, biome ids
//! are mapped through the caller's table, and errors are reported (no panics) for bad input.

use mc_registry::DirSource;
use mc_world::{ChunkPos, ChunkStatus, HeightmapType};
use mc_worldgen::proto::Hm;
use mc_worldgen::{ChunkGenerator, NoiseChunkGenerator};

fn generated() -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
    p.exists().then_some(p)
}

/// The generator (incl. carver and feature data) is shared by the server's worker threads.
#[test]
fn generator_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<NoiseChunkGenerator>();
    assert_send_sync::<mc_worldgen::proto::ProtoChunk>();
}

#[test]
fn generate_matches_proto_and_maps_biome_ids() {
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    // Give every biome a distinct id: 100 + its index in a name-sorted list.
    let mut names: Vec<String> = Vec::new();
    let probe = NoiseChunkGenerator::new(&src, "minecraft:overworld", 42, |_| Some(0)).unwrap();
    names.extend(probe.core.biomes.names().map(|s| s.to_string()));
    names.sort();
    let id_of = |n: &str| names.iter().position(|x| x == n).map(|i| 100 + i as u16);
    let generator = NoiseChunkGenerator::new(&src, "minecraft:overworld", 42, id_of).unwrap();
    assert_eq!(generator.implemented_stages(), &[ChunkStatus::Empty, ChunkStatus::Biomes, ChunkStatus::Terrain]);
    assert_eq!(generator.partial_stages()[0].0, ChunkStatus::StructureStarts);
    assert_eq!(generator.partial_stages()[1].0, ChunkStatus::Features);
    for pos in [ChunkPos::new(0, 0), ChunkPos::new(-37, 912)] {
        let chunk = generator.generate(pos);
        let proto = generator.generate_proto(pos);
        assert_eq!(chunk.status, ChunkStatus::Terrain);
        assert_eq!(chunk.min_y, -64);
        assert_eq!(chunk.height(), 384);
        for y in -64..320 {
            for z in 0..16 {
                for x in 0..16 {
                    assert_eq!(chunk.get_block(x as u32, y, z as u32), proto.get(x, y, z), "block {x},{y},{z}");
                }
            }
        }
        for qy in -16..80 {
            for qz in 0..4 {
                for qx in 0..4 {
                    let want = id_of(generator.core.biomes.name(proto.noise_biome(qx, qy, qz))).unwrap();
                    assert_eq!(chunk.get_biome(qx as u32, qy, qz as u32), want);
                }
            }
        }
        for (t, h) in [(HeightmapType::WorldSurfaceWg, Hm::WorldSurfaceWg), (HeightmapType::OceanFloorWg, Hm::OceanFloorWg)] {
            let hm = chunk.heightmap(t).expect("heightmap present");
            let want = proto.heightmap_values(h).unwrap();
            for (have, want) in hm.heights.iter().zip(want.iter()) {
                assert_eq!(*have as i32 + chunk.min_y, *want);
            }
        }
    }
}

#[test]
fn bad_inputs_are_errors_not_panics() {
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    assert!(NoiseChunkGenerator::new(&src, "minecraft:not_a_dimension", 1, |_| Some(0)).is_err());
    assert!(NoiseChunkGenerator::new(&src, "minecraft:overworld", 1, |_| None).is_err());
    let loader = mc_worldgen::density::parse::Loader::new(&src);
    assert!(loader.density_function("minecraft:does/not/exist").is_err());
    assert!(loader.density_function("../../etc/passwd").is_err());
    let bad: serde_json::Value =
        serde_json::json!({"type": "minecraft:interval_select", "input": 0.0, "thresholds": [1.0, 0.0], "functions": [0.0, 1.0, 2.0]});
    assert!(loader.parse_df(&bad, 0).is_err());
    let bad: serde_json::Value = serde_json::json!({"type": "minecraft:gradient", "axis": "y", "from_coordinate": 3, "to_coordinate": 3, "from_value": 0.0, "to_value": 1.0});
    assert!(loader.parse_df(&bad, 0).is_err());
}

#[test]
fn router_and_biome_debug_accessors() {
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    let generator = NoiseChunkGenerator::new(&src, "minecraft:the_nether", 7, |_| Some(0)).unwrap();
    let v = generator.sample_router("final_density", 0, 64, 0).unwrap();
    assert!(v.is_finite());
    assert!(generator.sample_router("nope", 0, 0, 0).is_none());
    let b = generator.biome_at_quart(0, 16, 0);
    assert!(b.starts_with("minecraft:"));
    let d = generator.sample_density(&src, "minecraft:nether/base_3d_noise", 1, 2, 3).unwrap();
    assert!(d.is_finite());
}

/// `getBaseHeight` (WORLD_SURFACE_WG / OCEAN_FLOOR_WG) at 300 random columns per dimension,
/// compared with vanilla (`oracle.sh baseheight <dim> 4242`).
#[test]
fn base_height_matches_vanilla() {
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    for (dim, data) in [
        ("minecraft:overworld", include_str!("data/java_baseheight_overworld.txt")),
        ("minecraft:the_nether", include_str!("data/java_baseheight_the_nether.txt")),
        ("minecraft:the_end", include_str!("data/java_baseheight_the_end.txt")),
    ] {
        let generator = NoiseChunkGenerator::new(&src, dim, 4242, |_| Some(0)).unwrap();
        let mut n = 0;
        for line in data.lines() {
            let v: Vec<i32> = line.split_whitespace().map(|s| s.parse().unwrap()).collect();
            assert_eq!(generator.base_height(v[0], v[1], Hm::WorldSurfaceWg), v[2], "{dim} WORLD_SURFACE_WG at {},{}", v[0], v[1]);
            assert_eq!(generator.base_height(v[0], v[1], Hm::OceanFloorWg), v[3], "{dim} OCEAN_FLOOR_WG at {},{}", v[0], v[1]);
            n += 1;
        }
        assert_eq!(n, 300);
    }
}

/// Without structures the dependency-aware decoration schedule is the `3z + x` wave schedule.
#[test]
fn decoration_waves_without_structures_are_3z_plus_x() {
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    let g = NoiseChunkGenerator::new(&src, "minecraft:overworld", 1, |_| Some(0)).unwrap();
    let (x0, z0, x1, z1) = (-3, 5, 7, 11);
    let waves = g.decoration_waves((x0, z0, x1, z1));
    let mut expect: Vec<Vec<(i32, i32)>> = Vec::new();
    for w in 3 * z0 + x0..=3 * z1 + x1 {
        let c: Vec<(i32, i32)> = (z0..=z1).map(|z| (w - 3 * z, z)).filter(|&(x, _)| (x0..=x1).contains(&x)).collect();
        if !c.is_empty() {
            expect.push(c);
        }
    }
    let mut got = waves.clone();
    for w in &mut got {
        w.sort_by_key(|&(x, z)| (z, x));
    }
    for w in &mut expect {
        w.sort_by_key(|&(x, z)| (z, x));
    }
    assert_eq!(got, expect);
}
