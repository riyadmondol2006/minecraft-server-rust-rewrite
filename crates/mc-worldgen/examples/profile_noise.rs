//! Break down the noise stage: aquifer construction, final-density volume, aquifer per block.
use std::time::{Duration, Instant};

use mc_registry::DirSource;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::terrain::NoiseChunk;

fn main() {
    let src = DirSource::new("reference/generated");
    let g = NoiseChunkGenerator::new(&src, "minecraft:overworld", 12345, |_| Some(0)).unwrap();
    let c = &*g.core;
    let (mut t_new, mut t_vol, mut t_aq) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let n = 64;
    for i in 0..n {
        let pos = ChunkPos::new(i % 8, i / 8);
        let t = Instant::now();
        let mut nc = NoiseChunk::new(&c.state, &c.terrain, pos);
        t_new += t.elapsed();
        let vol = nc.volume;
        let t = Instant::now();
        let mut d = vec![0f32; vol.size()];
        c.state.program.sample_volume(&mut nc.ctx, c.state.router.final_density, &mut d, &vol);
        t_vol += t.elapsed();
        let t = Instant::now();
        let mut solid = 0usize;
        for z in 0..16 {
            for x in 0..16 {
                for y in (0..vol.size_y).rev() {
                    let v = d[vol.index_unchecked(x, y, z)];
                    if nc
                        .aquifer
                        .compute_substance(&c.state.program, &mut nc.ctx, vol.block_x(x), vol.block_y(y), vol.block_z(z), v as f64)
                        .is_none()
                    {
                        solid += 1;
                    }
                }
            }
        }
        std::hint::black_box(solid);
        t_aq += t.elapsed();
    }
    let ms = |d: Duration| d.as_secs_f64() * 1000.0 / n as f64;
    println!(
        "per chunk: noise-chunk/aquifer init {:.2} ms, final density volume {:.2} ms, aquifer loop {:.2} ms",
        ms(t_new),
        ms(t_vol),
        ms(t_aq)
    );
}
