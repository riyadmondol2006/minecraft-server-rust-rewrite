//! `findNearestMapStructure` with reference recording (exploration maps: `skipKnownStructures` =
//! `createReference = true`) and without (eyes of ender, dolphins) against the official server:
//! `WgPipeline` `locate` spec lines (`oracle/locate_maps_12345.txt`) call
//! `ServerLevel.findNearestMapStructure` repeatedly from one origin in a fresh world, so every
//! referencing answer must skip the structures found before
//! (`run/worldgen-finish/dumps/locate_maps_12345/locate.txt`). Queries are replayed in file order
//! on one `StructureManager` per dimension.

#[path = "../examples/structure_common/mod.rs"]
mod structure_common;

use std::collections::HashMap;
use std::sync::Arc;

use mc_worldgen::structure::geom::BlockPos;
use mc_worldgen::structure::integration::StructureManager;
use mc_worldgen::structure::locate::find_nearest_map_structure_with;
use mc_worldgen::structure::StructureRegistry;
use structure_common::*;

#[test]
fn map_locate_with_references_matches_vanilla() {
    if !root().join("reference/generated").exists() || !root().join("server.jar").exists() {
        eprintln!("skipping: Mojang reference data missing (not available in CI)");
        return;
    }
    let path = root().join("run/worldgen-finish/dumps/locate_maps_12345/locate.txt");
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!("{} missing: run oracle.sh pipeline 12345 <out> crates/mc-worldgen/oracle/locate_maps_12345.txt structures", path.display())
    });
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut managers: HashMap<String, Arc<StructureManager>> = HashMap::new();
    let (mut n, mut referencing) = (0, 0);
    let mut bad = Vec::new();
    for line in want.lines().filter(|l| !l.trim().is_empty()) {
        let (q, a) = line.split_once(" -> ").expect("query -> answer");
        let f: Vec<&str> = q.split_whitespace().collect();
        let (dim, set, x, z, radius, create) =
            (f[0], f[1], f[2].parse::<i32>().unwrap(), f[3].parse::<i32>().unwrap(), f[4].parse::<i32>().unwrap(), f[5] == "true");
        let m = managers.entry(dim.to_string()).or_insert_with(|| Arc::new(StructureManager::new(generator(&src, &reg, dim, 12345))));
        let wanted = m.g.structure_set(set).unwrap_or_else(|e| panic!("{set}: {}", e.0));
        assert!(!wanted.is_empty(), "{set} resolves to nothing");
        let got = find_nearest_map_structure_with(m, &wanted, BlockPos::new(x, 64, z), radius, create)
            .map_or("none".to_string(), |(p, _)| format!("{} {}", p.x, p.z));
        eprintln!("{q}: rust {got} java {}", a.trim());
        n += 1;
        referencing += create as usize;
        if got != a.trim() {
            bad.push(format!("{q}: rust {got} java {a}"));
        }
    }
    assert!(n >= 40 && referencing >= 30, "only {n} queries ({referencing} referencing)");
    assert!(bad.is_empty(), "map locate differs:\n{}", bad.join("\n"));
}
