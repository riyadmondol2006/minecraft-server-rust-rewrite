//! Terrain next to structures (noise + surface with the Beardifier) vs vanilla:
//! `struct_oracle.sh terrain_campaign`, then
//! `cargo run -p mc-worldgen --release --example structure_terrain [name...]`.

mod structure_common;

use std::collections::HashMap;

use mc_worldgen::structure::StructureRegistry;
use structure_common::*;

fn main() {
    let only: Vec<String> = std::env::args().skip(1).collect();
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut gens = HashMap::new();
    let mut failed = false;
    for (dim, seed, name) in terrain_campaign() {
        if !only.is_empty() && !only.contains(&name) {
            continue;
        }
        let dir = root().join("run/worldgen-structures/terrain").join(&name);
        if !dir.join(".done").exists() {
            println!("{name}: no dump (run struct_oracle.sh terrain_campaign)");
            failed = true;
            continue;
        }
        let sg = gens.entry((dim.clone(), seed)).or_insert_with(|| generator(&src, &reg, &dim, seed));
        let stats = compare_terrain(sg, &dir, 8);
        println!("{}", stats.report(&name));
        for d in &stats.first_diffs {
            println!("    {d}");
        }
        failed |= stats.block_diff != 0;
    }
    if failed {
        std::process::exit(1);
    }
}
