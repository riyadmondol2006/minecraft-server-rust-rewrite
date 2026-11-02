//! Throughput benchmark: chunks/second for biomes + noise + surface (full `generate`).
//!
//! `cargo run -p mc-worldgen --release --example bench -- [dimension] [chunks] [threads]`

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use mc_registry::DirSource;
use mc_world::ChunkPos;
use mc_worldgen::{ChunkGenerator, NoiseChunkGenerator};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dim = a.first().cloned().unwrap_or_else(|| "minecraft:overworld".into());
    let n: usize = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(256);
    let threads: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let src = DirSource::new("reference/generated");
    let t0 = Instant::now();
    let g = NoiseChunkGenerator::new(&src, &dim, 12345, |_| Some(0)).unwrap();
    println!("{dim}: generator built in {:.2}s ({} density nodes)", t0.elapsed().as_secs_f64(), g.core.state.program.nodes.len());
    let side = (n as f64).sqrt().ceil() as i32;
    let next = AtomicUsize::new(0);
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let pos = ChunkPos::new(i as i32 % side - side / 2, i as i32 / side - side / 2);
                    std::hint::black_box(g.generate(pos));
                }
            });
        }
    });
    let secs = t.elapsed().as_secs_f64();
    println!("{n} chunks on {threads} thread(s): {secs:.2}s = {:.1} chunks/s", n as f64 / secs);
}
