//! Compare Rust structure starts (pieces + bounding boxes + piece NBT) with a vanilla dump:
//! `cargo run -p mc-worldgen --release --example structure_starts -- <dim> <seed> <x0> <z0> <x1> <z1> <java.nbt.gz> [threads]`

mod structure_common;

use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 8 {
        eprintln!("usage: structure_starts <dim> <seed> <x0> <z0> <x1> <z1> <java.nbt> [threads]");
        std::process::exit(2);
    }
    let (dim, seed) = (a[1].as_str(), a[2].parse::<i64>().unwrap());
    let p = |i: usize| a[i].parse::<i32>().unwrap();
    let threads = a.get(8).map(|t| t.parse().unwrap()).unwrap_or(8);
    let src = structure_common::source();
    let reg = mc_worldgen::structure::StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let sg = structure_common::generator(&src, &reg, dim, seed);
    let java = structure_common::read_gz_nbt(Path::new(&a[7]));
    let t0 = std::time::Instant::now();
    let stats = structure_common::compare_starts(&sg, &java, p(3), p(4), p(5), p(6), threads);
    eprintln!("{dim} {seed} [{},{}]..[{},{}] in {:.1}s", p(3), p(4), p(5), p(6), t0.elapsed().as_secs_f64());
    print!("{}", stats.report());
    for d in &stats.first_diffs {
        println!("  {d}");
    }
}
