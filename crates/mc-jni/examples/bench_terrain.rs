//! Single-threaded timing of the terrain stages (noise fill, surface, carvers) for an area.
//! cargo run --release -p mc-jni --example bench_terrain -- [dimension] [seed] [half-size]
use std::path::Path;
use std::time::Instant;

use mc_registry::DirSource;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::proto::ProtoChunk;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dim = args.get(1).cloned().unwrap_or_else(|| "minecraft:overworld".into());
    let seed: i64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(12345);
    let half: i32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(8);
    let threads: usize = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(1);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
    let src = DirSource::new(&root);
    let g = NoiseChunkGenerator::new(&src, &dim, seed, |_| Some(0)).expect("generator");
    // biomes first (memoized), like the server has them stored
    for z in -half - 1..=half + 1 {
        for x in -half - 1..=half + 1 {
            g.chunk_biomes(ChunkPos::new(x, z));
        }
    }
    let t_wall = Instant::now();
    let per: Vec<(f64, f64, f64, f64, usize)> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..threads).map(|_| sc.spawn(|| run(&g, half))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let wall = t_wall.elapsed().as_secs_f64();
    let n: usize = per.iter().map(|p| p.4).sum();
    let (all, t_noise, t_surface, t_carvers) = per.iter().fold((0.0, 0.0, 0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1, a.2 + p.2, a.3 + p.3));
    println!(
        "{dim} seed {seed} threads {threads}: {n} chunks, {:.2} ms/chunk per thread; noise {:.2}, surface {:.2}, carvers {:.2}; throughput {:.0} chunks/s",
        all * 1e3 / n as f64,
        t_noise * 1e3 / n as f64,
        t_surface * 1e3 / n as f64,
        t_carvers * 1e3 / n as f64,
        n as f64 / wall
    );
}

fn run(g: &NoiseChunkGenerator, half: i32) -> (f64, f64, f64, f64, usize) {
    let core = &*g.core;
    let (mut t_noise, mut t_surface, mut t_carvers) = (0f64, 0f64, 0f64);
    let mut n = 0;
    let t_all = Instant::now();
    for z in -half..half {
        for x in -half..half {
            let pos = ChunkPos::new(x, z);
            let views: Vec<ProtoChunk> = (0..9)
                .map(|i| {
                    let p = ChunkPos::new(x + i % 3 - 1, z + i / 3 - 1);
                    ProtoChunk::biome_only(p, core.dim_min_y, core.dim_height, (*g.chunk_biomes(p)).clone())
                })
                .collect();
            let mut c = g.new_proto(pos);
            c.biomes = views[4].biomes.clone();
            let t0 = Instant::now();
            let mut nc = g.fill_noise(&mut c).unwrap();
            let t1 = Instant::now();
            let region = |cx: i32, cz: i32| -> Option<&ProtoChunk> {
                let (dx, dz) = (cx - x, cz - z);
                if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
                    return None;
                }
                Some(&views[((dz + 1) * 3 + dx + 1) as usize])
            };
            g.build_surface(&mut c, &mut nc, &region);
            let t2 = Instant::now();
            g.generate_carvers(&mut c, &mut nc);
            let t3 = Instant::now();
            t_noise += (t1 - t0).as_secs_f64();
            t_surface += (t2 - t1).as_secs_f64();
            t_carvers += (t3 - t2).as_secs_f64();
            n += 1;
        }
    }
    (t_all.elapsed().as_secs_f64(), t_noise, t_surface, t_carvers, n)
}
