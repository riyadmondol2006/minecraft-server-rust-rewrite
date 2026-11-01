//! Terrain next to structures (noise + surface with the Beardifier) must equal vanilla block for
//! block. Dumps: `crates/mc-worldgen/oracle/struct_oracle.sh terrain_campaign`.

#[path = "../examples/structure_common/mod.rs"]
mod structure_common;

use std::collections::HashMap;

use mc_worldgen::structure::StructureRegistry;
use structure_common::*;

#[test]
fn terrain_with_beardifier_matches_vanilla() {
    if !root().join("reference/generated").exists() || !root().join("server.jar").exists() {
        eprintln!("skipping: Mojang reference data missing (not available in CI)");
        return;
    }
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut gens = HashMap::new();
    let mut bearded = 0;
    let mut report = Vec::new();
    for (dim, seed, name) in terrain_campaign() {
        let dir = root().join("run/worldgen-structures/terrain").join(&name);
        assert!(dir.join(".done").exists(), "{} missing: run crates/mc-worldgen/oracle/struct_oracle.sh terrain_campaign", dir.display());
        let sg = gens.entry((dim.clone(), seed)).or_insert_with(|| generator(&src, &reg, &dim, seed));
        let stats = compare_terrain(sg, &dir, 4);
        bearded += stats.bearded_chunks;
        if stats.block_diff != 0 {
            report.push(format!("{}\n    {}", stats.report(&name), stats.first_diffs.join("\n    ")));
        }
    }
    assert!(bearded > 300, "only {bearded} chunks had a beardifier: the campaign does not exercise it");
    assert!(report.is_empty(), "terrain differs from vanilla:\n{}", report.join("\n"));
}
