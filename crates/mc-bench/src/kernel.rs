//! Rust side of the generation kernel, on N threads over the same chunk positions as
//! `tools/bench/java/GenBench.java`. Prints one JSON line per rep.
//!
//! * `noise-surface` (stage-equivalent with GenBench): mc-worldgen's stage API — biomes for the
//!   3x3 neighbourhood (memoized), `fill_noise` (noise, aquifers, ore veins), `build_surface` —
//!   the steps of `generate_proto` without carvers (newer mc-worldgen adds carvers there). No
//!   conversion to a final chunk.
//! * `terrain`: `ChunkGenerator::generate` as mcrs uses it (adds carvers + conversion to a
//!   final chunk). Vanilla has no isolated equivalent in GenBench, so this is Rust-only.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Result, anyhow};
use mc_registry::ResourceSource;
use mc_world::ChunkPos;
use mc_worldgen::ChunkGenerator;

/// Same positions as GenBench.positions: first n chunks (row-major) of a side×side square.
pub fn positions(rep: i32, n: usize) -> Vec<ChunkPos> {
    let side = (n as f64).sqrt().ceil() as i32;
    let (ox, oz) = (rep * 4096 - side / 2, -side / 2);
    (0..n as i32).map(|i| ChunkPos::new(ox + i % side, oz + i / side)).collect()
}

pub fn load_source(vanilla: &Path) -> Result<Box<dyn ResourceSource>> {
    Ok(if vanilla.is_dir() {
        Box::new(mc_registry::DirSource::new(vanilla))
    } else {
        Box::new(mc_registry::JarSource::new(vanilla).map_err(|e| anyhow!("reading {}: {e}", vanilla.display()))?)
    })
}

pub fn generator(vanilla: &Path, dim: &str, seed: i64) -> Result<mc_worldgen::NoiseChunkGenerator> {
    let src = load_source(vanilla)?;
    let regs = mc_registry::DataRegistries::load(src.as_ref()).map_err(|e| anyhow!("loading registries: {e}"))?;
    mc_worldgen::NoiseChunkGenerator::new(src.as_ref(), dim, seed, |name| regs.biome_id(name))
        .map_err(|e| anyhow!("building generator: {e:?}"))
}

/// vanilla-equivalent noise + surface for one chunk (mc-worldgen `generate_proto` without carvers).
fn noise_surface(g: &mc_worldgen::NoiseChunkGenerator, pos: ChunkPos) -> mc_worldgen::proto::ProtoChunk {
    use mc_worldgen::proto::ProtoChunk;
    let core = &g.core;
    let mut views: Vec<ProtoChunk> = Vec::with_capacity(9);
    for dz in -1..=1 {
        for dx in -1..=1 {
            let p = ChunkPos::new(pos.x + dx, pos.z + dz);
            let b = g.chunk_biomes(p);
            views.push(ProtoChunk::biome_only(p, core.dim_min_y, core.dim_height, (*b).clone()));
        }
    }
    let mut center = g.new_proto(pos);
    center.biomes = views[4].biomes.clone();
    if let Some(mut nc) = g.fill_noise(&mut center) {
        let region = |x: i32, z: i32| -> Option<&ProtoChunk> {
            let (dx, dz) = (x - pos.x, z - pos.z);
            if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
                return None;
            }
            Some(&views[((dz + 1) * 3 + (dx + 1)) as usize])
        };
        g.build_surface(&mut center, &mut nc, &region);
    }
    center
}

#[allow(clippy::too_many_arguments)]
pub fn bench(vanilla: &Path, dim: &str, seed: i64, threads: usize, n: usize, reps: usize, warmups: usize, stages: &str) -> Result<()> {
    if !matches!(stages, "noise-surface" | "terrain") {
        anyhow::bail!("--stages must be noise-surface or terrain");
    }
    let g = generator(vanilla, dim, seed)?;
    let threads = threads.max(1);
    for rep in -(warmups as i32)..reps as i32 {
        let pos = positions(rep + warmups as i32, n);
        let next = AtomicUsize::new(0);
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= pos.len() {
                            break;
                        }
                        if stages == "terrain" {
                            std::hint::black_box(g.generate(pos[i]));
                        } else {
                            std::hint::black_box(noise_surface(&g, pos[i]));
                        }
                    }
                });
            }
        });
        let secs = t.elapsed().as_secs_f64();
        println!(
            "{}",
            serde_json::json!({
                "impl": "rust", "stages": stages, "rep": rep, "warmup": rep < 0, "chunks": n, "threads": threads,
                "seconds": secs, "origin": [pos[0].x, pos[0].z],
            })
        );
    }
    Ok(())
}
