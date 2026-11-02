//! List structure starts in a chunk box (to pick oracle regions):
//! `cargo run -p mc-worldgen --release --example find_structures -- <dim> <seed> <x0> <z0> <x1> <z1> [filter...]`
//! Prints `structure start_chunk chunk_box(x0 z0 x1 z1) pieces` for every valid start.

mod structure_common;

use mc_world::ChunkPos;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (dim, seed) = (a[0].as_str(), a[1].parse::<i64>().expect("seed"));
    let p = |i: usize| a[i].parse::<i32>().expect("coordinate");
    let (x0, z0, x1, z1) = (p(2), p(3), p(4), p(5));
    let filters: Vec<&String> = a[6..].iter().collect();
    let src = structure_common::source();
    let reg = mc_worldgen::structure::StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let sg = structure_common::generator(&src, &reg, dim, seed);
    let positions: Vec<(i32, i32)> = (z0..=z1).flat_map(|z| (x0..=x1).map(move |x| (x, z))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<String> = Vec::new();
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let (positions, next, sg, filters) = (&positions, &next, &sg, &filters);
                s.spawn(move || {
                    let mut v = Vec::new();
                    while let Some(&(x, z)) = positions.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        for st in sg.create_starts(ChunkPos::new(x, z)) {
                            if !st.is_valid() {
                                continue;
                            }
                            let name = &sg.reg.structures[st.structure].name;
                            if !filters.is_empty() && !filters.iter().any(|f| name.contains(f.as_str())) {
                                continue;
                            }
                            let bb = st.bounding_box(sg);
                            v.push(format!(
                                "{name} start {x} {z} box {} {} {} {} pieces {}",
                                bb.min_x >> 4,
                                bb.min_z >> 4,
                                bb.max_x >> 4,
                                bb.max_z >> 4,
                                st.pieces.len()
                            ));
                        }
                    }
                    v
                })
            })
            .collect();
        for h in hs {
            out.extend(h.join().unwrap());
        }
    });
    out.sort();
    for l in out {
        println!("{l}");
    }
}
