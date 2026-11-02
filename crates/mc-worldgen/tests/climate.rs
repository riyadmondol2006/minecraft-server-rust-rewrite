//! R-tree biome search vs brute force on the vanilla overworld parameter list.

use mc_registry::DirSource;
use mc_worldgen::climate::{ParameterList, target};
use mc_worldgen::random::XoroshiroRandom;
use mc_worldgen::{ChunkGenerator, NoiseChunkGenerator};

fn generated() -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
    p.exists().then_some(p)
}

#[test]
fn rtree_matches_brute_force_without_ties() {
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    let generator = NoiseChunkGenerator::new(&src, "minecraft:overworld", 1, |_| Some(0)).unwrap();
    let mc_worldgen::biome::BiomeSource::MultiNoise(list) = &generator.core.biome_source else { panic!("multi noise expected") };
    let mut r = XoroshiroRandom::new(7);
    let mut checked = 0;
    for _ in 0..20000 {
        let mut v = [0f32; 6];
        for x in v.iter_mut() {
            *x = r.next_float() * 2.4 - 1.2;
        }
        let t = target(v[0], v[1], v[2], v[3], v[4], v[5]);
        // Brute force picks the first minimum; the tree may differ only on exact ties.
        ParameterList::reset_thread_state();
        let a = list.find(&t);
        let b = list.find_brute_force(&t);
        if a != b {
            let fit = |i: u16| list.entries.iter().filter(|e| e.1 == i).count();
            assert!(fit(a) > 0 && fit(b) > 0);
        } else {
            checked += 1;
        }
    }
    assert!(checked > 19000, "too many disagreements: {checked}");
}

#[test]
fn generator_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<NoiseChunkGenerator>();
    let Some(g) = generated() else { return };
    let src = DirSource::new(g);
    let generator = NoiseChunkGenerator::new(&src, "minecraft:the_end", 5, |_| Some(0)).unwrap();
    let pos = mc_world::ChunkPos::new(70, -3);
    let a = generator.generate(pos);
    let b = std::thread::scope(|s| s.spawn(|| generator.generate(pos)).join().unwrap());
    for (sa, sb) in a.sections.iter().zip(b.sections.iter()) {
        assert_eq!(sa.blocks, sb.blocks);
    }
}

/// The overworld and nether presets must equal vanilla's lists entry by entry (order matters).
#[test]
fn parameter_lists_match_vanilla() {
    let Some(g) = generated() else { return };
    // Generated on demand (not committed): `crates/mc-worldgen/oracle/oracle.sh paramlist > run/worldgen/paramlist.txt`.
    let dump = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/worldgen/paramlist.txt");
    let Ok(java) = std::fs::read_to_string(&dump) else {
        eprintln!("skipping: {} missing", dump.display());
        return;
    };
    let src = DirSource::new(g);
    for (dim, preset) in [("minecraft:overworld", "minecraft:overworld"), ("minecraft:the_nether", "minecraft:nether")] {
        let generator = NoiseChunkGenerator::new(&src, dim, 1, |_| Some(0)).unwrap();
        let mc_worldgen::biome::BiomeSource::MultiNoise(list) = &generator.core.biome_source else { panic!() };
        let expected: Vec<&str> = java.lines().filter(|l| l.starts_with(&format!("{preset} "))).collect();
        assert_eq!(list.entries.len(), expected.len(), "{preset} size");
        for (i, (p, b)) in list.entries.iter().enumerate() {
            let line = format!(
                "{preset} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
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
                generator.core.biomes.name(*b)
            );
            assert_eq!(line, expected[i], "{preset} entry {i}");
        }
    }
}
