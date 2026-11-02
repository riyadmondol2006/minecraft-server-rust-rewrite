//! Full-generation throughput (terrain + carvers + decoration = vanilla `features` status) and a
//! determinism check of the parallel decoration schedule.
//!
//! ```sh
//! cargo run -p mc-worldgen --release --example features_bench -- [--dim minecraft:overworld] [--seed 12345] [--size 24] [--threads 8] [--x 0 --z 0] [--structures]
//! ```
//! Generates `size x size` chunks to `features` status: terrain for the area grown by one chunk
//! (parallel, chunks independent), then `decorate_area` (wave schedule). Decoration is run with 1
//! thread and with `threads` threads from identical terrain; the resulting chunks must be identical.

#[path = "common/features_common.rs"]
mod features_common;

use std::collections::HashMap;
use std::time::Instant;

use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::proto::ProtoChunk;

fn terrain(g: &NoiseChunkGenerator, x0: i32, z0: i32, x1: i32, z1: i32, threads: usize) -> HashMap<(i32, i32), ProtoChunk> {
    let positions: Vec<(i32, i32)> = (z0..=z1).flat_map(|z| (x0..=x1).map(move |x| (x, z))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out = HashMap::new();
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let (positions, next) = (&positions, &next);
                s.spawn(move || {
                    let mut v = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&(x, z)) = positions.get(i) else { break };
                        v.push(((x, z), g.generate_proto(ChunkPos::new(x, z))));
                    }
                    v
                })
            })
            .collect();
        for h in handles {
            out.extend(h.join().unwrap());
        }
    });
    out
}

fn digest(map: &HashMap<(i32, i32), ProtoChunk>, x0: i32, z0: i32, x1: i32, z1: i32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for z in z0..=z1 {
        for x in x0..=x1 {
            let c = &map[&(x, z)];
            c.blocks.hash(&mut h);
            c.post_processing.hash(&mut h);
            for t in &c.block_ticks {
                (t.pos, t.kind).hash(&mut h);
            }
            for t in &c.fluid_ticks {
                (t.pos, t.kind).hash(&mut h);
            }
            for (p, be) in &c.block_entities {
                (p, be.id, &be.loot_table, be.loot_table_seed).hash(&mut h);
            }
        }
    }
    h.finish()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let dim = opt("--dim").unwrap_or_else(|| "minecraft:overworld".into());
    let seed: i64 = opt("--seed").map(|s| s.parse().unwrap()).unwrap_or(12345);
    let size: i32 = opt("--size").map(|s| s.parse().unwrap()).unwrap_or(24);
    let threads: usize = opt("--threads").map(|s| s.parse().unwrap()).unwrap_or(8);
    let cx: i32 = opt("--x").map(|s| s.parse().unwrap()).unwrap_or(0);
    let cz: i32 = opt("--z").map(|s| s.parse().unwrap()).unwrap_or(0);
    let generated = opt("--generated").unwrap_or_else(|| "reference/generated".into());
    let structures = args.iter().any(|a| a == "--structures");
    let src = features_common::data_source(std::path::Path::new(&generated));
    let t = Instant::now();
    let g: NoiseChunkGenerator = features_common::pipeline_generator(&src, &dim, seed, structures);
    println!("{dim} seed {seed}: generator built in {:.2}s (structures: {structures})", t.elapsed().as_secs_f64());
    let (x0, z0, x1, z1) = (cx - size / 2, cz - size / 2, cx - size / 2 + size - 1, cz - size / 2 + size - 1);
    let n = (size * size) as f64;

    let t = Instant::now();
    let base = terrain(&g, x0 - 1, z0 - 1, x1 + 1, z1 + 1, threads);
    let t_terrain = t.elapsed().as_secs_f64();
    let n_terrain = ((size + 2) * (size + 2)) as f64;
    println!("terrain ({} chunks, {threads} threads): {:.2}s = {:.1} chunks/s", n_terrain, t_terrain, n_terrain / t_terrain);

    let mut runs = Vec::new();
    for th in [1usize, threads] {
        let mut map: HashMap<(i32, i32), ProtoChunk> = base.iter().map(|(k, v)| (*k, v.clone())).collect();
        // structure starts keep state that decoration mutates (vanilla decorates a chunk once):
        // every run gets a fresh generator with unplaced starts
        let gd = if structures { features_common::pipeline_generator(&src, &dim, seed, true) } else { g.clone() };
        // starts/references of the fresh manager (a server computes them at structure_starts /
        // structure_references, before terrain); not part of the decoration timing
        let t = Instant::now();
        let waves = gd.decoration_waves((x0, z0, x1, z1));
        if th == 1 {
            println!(
                "schedule: {} waves for {} chunks ({:.2}s incl. structure starts/references)",
                waves.len(),
                n,
                t.elapsed().as_secs_f64()
            );
        }
        let t = Instant::now();
        let st = gd.decorate_area(&mut map, (x0, z0, x1, z1), th).expect("decorate_area");
        let dt = t.elapsed().as_secs_f64();
        println!(
            "decoration ({} chunks, {th} threads): {:.2}s = {:.1} chunks/s (far reads {} writes {}, unimplemented placements {})",
            n,
            dt,
            n / dt,
            st.far_reads,
            st.far_writes,
            st.unimplemented_attempts
        );
        runs.push((th, dt, digest(&map, x0 - 1, z0 - 1, x1 + 1, z1 + 1)));
    }
    let deterministic = runs.windows(2).all(|w| w[0].2 == w[1].2);
    println!("parallel decoration identical to sequential z-then-x order: {deterministic}");
    let dt_par = runs.last().map(|r| r.1).unwrap_or(0.0);
    println!(
        "end-to-end features status ({threads} threads): {:.1} chunks/s (terrain {:.2}s + decoration {:.2}s for {} chunks)",
        n / (t_terrain + dt_par),
        t_terrain,
        dt_par,
        n
    );
    if !deterministic {
        std::process::exit(1);
    }
}
