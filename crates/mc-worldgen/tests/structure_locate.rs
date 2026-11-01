//! `/locate structure` (vanilla `ChunkGenerator.findNearestMapStructure`) must give vanilla's
//! answer for every query of `oracle/struct_locate_queries.txt` (`oracle/struct_locate.py 12345`).

#[path = "../examples/structure_common/mod.rs"]
mod structure_common;

use std::collections::HashMap;
use std::sync::Arc;

use mc_worldgen::structure::StructureRegistry;
use mc_worldgen::structure::geom::BlockPos;
use mc_worldgen::structure::integration::StructureManager;
use mc_worldgen::structure::locate::find_nearest_map_structure;
use structure_common::*;

#[test]
fn locate_matches_vanilla() {
    if !root().join("reference/generated").exists() || !root().join("server.jar").exists() {
        eprintln!("skipping: Mojang reference data missing (not available in CI)");
        return;
    }
    let path = root().join("run/worldgen-structures/locate_12345.txt");
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("{} missing: run crates/mc-worldgen/oracle/struct_locate.py 12345", path.display()));
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut managers: HashMap<String, Arc<StructureManager>> = HashMap::new();
    let mut bad = Vec::new();
    let mut n = 0;
    for line in want.lines().filter(|l| !l.trim().is_empty()) {
        let (q, a) = line.split_once(" -> ").expect("query -> answer");
        let f: Vec<&str> = q.split_whitespace().collect();
        let (dim, x, z, s) = (f[0], f[1].parse::<i32>().unwrap(), f[2].parse::<i32>().unwrap(), f[3]);
        let m = managers.entry(dim.to_string()).or_insert_with(|| Arc::new(StructureManager::new(generator(&src, &reg, dim, 12345))));
        let got = find_nearest_map_structure(m, &[reg.by_name[s]], BlockPos::new(x, 64, z), 100)
            .map_or("none".to_string(), |(p, _)| format!("{} {}", p.x, p.z));
        n += 1;
        if got != a.trim() {
            bad.push(format!("{q}: rust {got} java {a}"));
        }
    }
    assert!(n >= 100, "only {n} queries");
    assert!(bad.is_empty(), "locate differs:\n{}", bad.join("\n"));
}
