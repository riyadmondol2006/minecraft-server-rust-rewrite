//! `/locate structure` vs vanilla: `oracle/struct_locate.py 12345`, then
//! `cargo run -p mc-worldgen --release --example structure_locate -- 12345`.

mod structure_common;

use std::collections::HashMap;
use std::sync::Arc;

use mc_worldgen::structure::StructureRegistry;
use mc_worldgen::structure::geom::BlockPos;
use mc_worldgen::structure::integration::StructureManager;
use mc_worldgen::structure::locate::find_nearest_map_structure;
use structure_common::*;

fn main() {
    let seed: i64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(12345);
    let path = root().join(format!("run/worldgen-structures/locate_{seed}.txt"));
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e} (run oracle/struct_locate.py {seed})", path.display()));
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut managers: HashMap<String, Arc<StructureManager>> = HashMap::new();
    let (mut ok, mut total) = (0, 0);
    let t0 = std::time::Instant::now();
    for line in want.lines().filter(|l| !l.trim().is_empty()) {
        let (q, a) = line.split_once(" -> ").expect("query -> answer");
        let f: Vec<&str> = q.split_whitespace().collect();
        let (dim, x, z, s) = (f[0], f[1].parse::<i32>().unwrap(), f[2].parse::<i32>().unwrap(), f[3]);
        let m = managers.entry(dim.to_string()).or_insert_with(|| Arc::new(StructureManager::new(generator(&src, &reg, dim, seed))));
        let idx = *reg.by_name.get(s).unwrap_or_else(|| panic!("unknown structure {s}"));
        let got = find_nearest_map_structure(m, &[idx], BlockPos::new(x, 64, z), 100);
        let got = got.map_or("none".to_string(), |(p, _)| format!("{} {}", p.x, p.z));
        total += 1;
        if got == a.trim() {
            ok += 1;
        } else {
            println!("MISMATCH {q}: rust {got} java {a}");
        }
    }
    println!("locate: {ok}/{total} answers equal to vanilla ({:.1}s)", t0.elapsed().as_secs_f64());
    if ok != total {
        std::process::exit(1);
    }
}
