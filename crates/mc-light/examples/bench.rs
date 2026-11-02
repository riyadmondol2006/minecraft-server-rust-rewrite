//! Throughput benchmark on a vanilla world.
//!
//! `bench <world> [reps]`: initial lighting (initialize_light + light) of every lit chunk,
//! sequential and tile-parallel; then incremental updates (torch place/remove, digging a
//! block under the sky, placing glowstone in caves) each followed by `run_updates`.
#[path = "../tests/support/mod.rs"]
mod support;

use mc_data::BlockState;
use mc_light::LevelLight;
use mc_world::{ChunkPos, ChunkStatus};
use std::time::Instant;
use support::*;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dim = OVERWORLD;
    let reps: usize = a.get(2).map_or(5, |s| s.parse().unwrap());
    let mut chunks = load_dimension(std::path::Path::new(&a[1]), dim);
    let getter = Getter(&chunks);
    let mut keys: Vec<ChunkPos> = chunks.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.z));
    let init: Vec<_> =
        keys.iter().map(|p| &chunks[p]).filter(|c| c.status >= ChunkStatus::InitializeLight).map(|c| (&c.chunk, false)).collect();
    let lit: Vec<(ChunkPos, bool)> = keys.iter().filter(|p| is_lit(&chunks[p])).map(|p| (*p, false)).collect();
    let mut best = (f64::MAX, f64::MAX);
    let mut entries = 0;
    for _ in 0..reps {
        let mut e = LevelLight::new(dim.min_y, dim.height, dim.has_sky);
        let t0 = Instant::now();
        e.initialize_light(&init, &getter);
        let t1 = Instant::now();
        entries = e.light_chunks(&lit, &getter);
        let t2 = Instant::now();
        best.0 = best.0.min((t1 - t0).as_secs_f64());
        best.1 = best.1.min((t2 - t1).as_secs_f64());
    }
    let n = lit.len() as f64;
    println!(
        "sequential: {} chunks registered in {:.1} ms, {} lit in {:.1} ms ({} queue entries) → {:.0} chunks/s overall (1 thread)",
        init.len(),
        best.0 * 1e3,
        lit.len(),
        best.1 * 1e3,
        entries,
        n / (best.0 + best.1)
    );
    #[cfg(feature = "parallel")]
    for threads in [2usize, 4, 8] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        let mut bestp = f64::MAX;
        let mut reference = None;
        for _ in 0..reps {
            let mut e = LevelLight::new(dim.min_y, dim.height, dim.has_sky);
            let t0 = Instant::now();
            e.initialize_light(&init, &getter);
            pool.install(|| e.light_chunks_parallel(&lit, &getter));
            bestp = bestp.min(t0.elapsed().as_secs_f64());
            reference.get_or_insert(e);
        }
        let e = reference.unwrap();
        let st = compare_all(&e, &chunks, &final_chunks(&chunks, 1), dim.has_sky);
        println!(
            "parallel {threads} threads: {:.1} ms → {:.0} chunks/s; vs vanilla {} / {} chunks exact",
            bestp * 1e3,
            n / bestp,
            st.chunks_exact,
            st.chunks
        );
    }
    drop(init);
    // incremental updates
    let mut e = LevelLight::new(dim.min_y, dim.height, dim.has_sky);
    let init: Vec<_> =
        keys.iter().map(|p| &chunks[p]).filter(|c| c.status >= ChunkStatus::InitializeLight).map(|c| (&c.chunk, false)).collect();
    e.initialize_light(&init, &Getter(&chunks));
    e.light_chunks(&lit, &Getter(&chunks));
    drop(init);
    let interior = final_chunks(&chunks, 2);
    let torch = BlockState::parse("minecraft:torch").unwrap();
    let glow = BlockState::parse("minecraft:glowstone").unwrap();
    let mut changes = Vec::new();
    for (i, p) in interior.iter().enumerate().take(400) {
        let c = &chunks[p].chunk;
        let (lx, lz) = ((i * 7) % 16, (i * 11) % 16);
        let top = (dim.min_y..dim.min_y + dim.height as i32).rev().find(|&y| !c.get_block(lx as u32, y, lz as u32).is_air());
        let Some(top) = top else { continue };
        let (x, z) = (p.x * 16 + lx as i32, p.z * 16 + lz as i32);
        changes.push((x, top + 1, z, torch));
        changes.push((x, top + 1, z, BlockState::AIR));
        changes.push((x, top, z, BlockState::AIR));
        let cave = (dim.min_y + 4..top - 12).rev().find(|&y| c.get_block(lx as u32, y, lz as u32).is_air());
        if let Some(y) = cave {
            changes.push((x, y, z, glow));
        }
    }
    let t0 = Instant::now();
    let mut processed = 0;
    for &(x, y, z, s) in &changes {
        let v = chunks.get_mut(&ChunkPos::new(x >> 4, z >> 4)).unwrap();
        let si = ((y - v.chunk.min_y) >> 4) as usize;
        let was_empty = v.chunk.sections[si].has_only_air();
        let old = v.chunk.set_block((x & 15) as u32, y, (z & 15) as u32, s);
        e.block_changed(&v.chunk, x, y, z, old, s, was_empty);
        processed += e.run_updates(&Getter(&chunks));
    }
    let dt = t0.elapsed().as_secs_f64();
    println!(
        "incremental: {} block changes, each followed by run_updates: {:.1} ms → {:.0} updates/s ({} queue entries)",
        changes.len(),
        dt * 1e3,
        changes.len() as f64 / dt,
        processed
    );
}
