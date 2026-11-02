//! Time each generation stage separately (biomes / noise / surface).
use std::time::{Duration, Instant};

use mc_registry::DirSource;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::proto::ProtoChunk;

fn main() {
    let dim = std::env::args().nth(1).unwrap_or_else(|| "minecraft:overworld".into());
    let src = DirSource::new("reference/generated");
    let g = NoiseChunkGenerator::new(&src, &dim, 12345, |_| Some(0)).unwrap();
    let (mut tb, mut tn, mut ts) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let n = 64;
    for i in 0..n {
        let pos = ChunkPos::new(i % 8, i / 8);
        let t = Instant::now();
        let mut p = g.new_proto(pos);
        g.fill_biomes(&mut p);
        tb += t.elapsed();
        let t = Instant::now();
        let mut nc = g.fill_noise(&mut p).unwrap();
        tn += t.elapsed();
        let center = ProtoChunk::biome_only(pos, p.min_y, p.height, p.biomes.clone());
        let region = |x: i32, z: i32| -> Option<&ProtoChunk> { if x == pos.x && z == pos.z { Some(&center) } else { None } };
        let t = Instant::now();
        g.build_surface(&mut p, &mut nc, &region);
        ts += t.elapsed();
    }
    let ms = |d: Duration| d.as_secs_f64() * 1000.0 / n as f64;
    println!("{dim}: per chunk biomes {:.2} ms, noise {:.2} ms, surface {:.2} ms", ms(tb), ms(tn), ms(ts));
}
