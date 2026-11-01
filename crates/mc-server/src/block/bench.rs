//! MSPT benchmarks for redstone and fluids (`#[ignore]`, need `server.jar`):
//! `cargo test -p mc-server --lib -- --ignored block::bench --nocapture`.
//!
//! The real `Game` in-process (no players, no network), level tick time measured per tick.
//!
//! OWNERSHIP: agent B (test-only).

use std::time::{Duration, Instant};

use mc_world::ChunkPos;

use super::testkit::TestWorld;

fn stats(name: &str, times: &[Duration]) {
    let ms: Vec<f64> = times.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    let mut sorted = ms.clone();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let mean = ms.iter().sum::<f64>() / n as f64;
    println!(
        "[bench] {name}: {n} ticks, mean {mean:.3} ms, p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms, max {:.3} ms",
        sorted[n / 2],
        sorted[n * 95 / 100],
        sorted[(n * 99 / 100).min(n - 1)],
        sorted[n - 1]
    );
}

/// 50 lines × 200 components (a delay-1 repeater every 16 blocks, wire between) driven by an
/// observer clock each: 10,000 wires/repeaters + 100 observers, all toggling continuously.
#[test]
#[ignore]
fn mspt_redstone_10k() {
    let Some(mut w) = TestWorld::flat(7) else { return };
    let y = -60;
    for line in 0..50 {
        let z = -50 + line * 2;
        w.run(&format!("setblock -102 {y} {z} observer[facing=east]"));
        w.run(&format!("setblock -101 {y} {z} observer[facing=west]"));
        w.run(&format!("fill -100 {y} {z} 99 {y} {z} redstone_wire"));
        let mut x = -100;
        while x < 100 {
            w.run(&format!("setblock {x} {y} {z} repeater[facing=west,delay=1]"));
            x += 16;
        }
    }
    // start the clocks: a block update in front of each observer pair
    for line in 0..50 {
        let z = -50 + line * 2;
        w.run(&format!("setblock -103 {y} {z} stone"));
    }
    let mut changes = 0usize;
    let warm = 40;
    let mut times = Vec::new();
    for t in 0..(warm + 400) {
        let before: Vec<_> = (0..50).map(|l| w.block(-90, y, -50 + l * 2)).collect();
        let t0 = Instant::now();
        w.tick();
        let dt = t0.elapsed();
        let after: Vec<_> = (0..50).map(|l| w.block(-90, y, -50 + l * 2)).collect();
        changes += before.iter().zip(&after).filter(|(a, b)| a != b).count();
        if t >= warm {
            times.push(dt);
        }
    }
    assert!(changes > 1000, "the lines should toggle continuously ({changes} wire changes sampled)");
    stats("redstone 10k components (50 clocked lines x 200)", &times);
}

/// 256 water sources falling 5 blocks onto a flat floor (16 × 16 grid, 4 apart): a few
/// thousand flowing water blocks spreading and meeting.
#[test]
#[ignore]
fn mspt_water_flood() {
    let Some(mut w) = TestWorld::flat(5) else { return };
    for i in 0..16 {
        for j in 0..16 {
            let (x, z) = (-32 + i * 4, -32 + j * 4);
            w.run(&format!("setblock {x} -55 {z} water"));
        }
    }
    let mut times = Vec::new();
    for _ in 0..300 {
        let t0 = Instant::now();
        w.tick();
        times.push(t0.elapsed());
    }
    let mut water = 0;
    for x in -40..40 {
        for z in -40..40 {
            if crate::fluid::fluid_state(w.block(x, -60, z)).is_water() {
                water += 1;
            }
        }
    }
    assert!(water > 3000, "the floor should be flooded ({water} water blocks)");
    stats("water flood (256 falling sources, first 300 ticks)", &times);
    stats("water flood (first 100 ticks)", &times[..100]);
}

/// A 96 × 96 lake of sources whose floor is removed: every source falls one block and the
/// whole sheet re-spreads.
#[test]
#[ignore]
fn mspt_lake_drop() {
    let Some(mut w) = TestWorld::flat(5) else { return };
    w.run("fill -48 -60 -48 47 -60 47 water");
    w.run("fill -48 -61 -48 47 -61 47 air");
    let mut times = Vec::new();
    for _ in 0..200 {
        let t0 = Instant::now();
        w.tick();
        times.push(t0.elapsed());
    }
    stats("lake drop (96x96 sources, floor removed, 200 ticks)", &times);
}

/// Cost of the primitives the redstone tick is made of (diagnostics for optimisation).
#[test]
#[ignore]
fn primitives() {
    let Some(mut w) = TestWorld::flat(2) else { return };
    let wire = crate::block::ids::REDSTONE_WIRE.default_state();
    let n = 200_000;
    let t0 = Instant::now();
    let mut acc = 0u64;
    {
        let ctx = w.g.ctx(0);
        for i in 0..n {
            let p = mc_protocol::types::BlockPos::new(i % 32 - 16, -60, (i / 32) % 32 - 16);
            acc += ctx.block_state(p).0 as u64;
        }
    }
    let read = t0.elapsed();
    // the same reads without the chunk map lookup
    let t0 = Instant::now();
    {
        let l = &w.g.levels[0];
        let c = &l.chunks.get(&ChunkPos::new(0, 0)).unwrap().data.chunk;
        for i in 0..n {
            acc += c.get_block((i % 16) as u32, -60, ((i / 32) % 16) as u32).0 as u64;
        }
    }
    let chunk_read = t0.elapsed();
    // the chunk map lookup alone
    let t0 = Instant::now();
    {
        let l = &w.g.levels[0];
        for i in 0..n {
            acc += l.chunks.get(&ChunkPos::new((i % 2) as i32, ((i / 2) % 2) as i32)).map_or(0, |c| c.viewers as u64);
        }
    }
    let map_read = t0.elapsed();
    println!(
        "[bench] chunk.get_block {:.1} ns; chunk map lookup {:.1} ns",
        chunk_read.as_nanos() as f64 / n as f64,
        map_read.as_nanos() as f64 / n as f64
    );
    w.run("fill -16 -60 -16 15 -60 15 redstone_wire");
    let t0 = Instant::now();
    {
        let mut ctx = w.g.ctx(0);
        for i in 0..n {
            let p = mc_protocol::types::BlockPos::new(i % 32 - 16, -60, (i / 32) % 32 - 16);
            let s = crate::block::props::POWER.with_int(wire, (i % 16) as i32);
            ctx.set_block(p, s, crate::block::flags::UPDATE_CLIENTS);
        }
    }
    let set = t0.elapsed();
    let t0 = Instant::now();
    {
        let mut ctx = w.g.ctx(0);
        for i in 0..n / 10 {
            let p = mc_protocol::types::BlockPos::new(i % 32 - 16, -61, (i / 32) % 32 - 16);
            ctx.update_neighbors_at(p, crate::block::ids::STONE);
        }
    }
    let upd = t0.elapsed();
    let t0 = Instant::now();
    {
        let ctx = w.g.ctx(0);
        for i in 0..n / 10 {
            let p = mc_protocol::types::BlockPos::new(i % 32 - 16, -60, (i / 32) % 32 - 16);
            acc += crate::redstone::wire::block_signal(&ctx, p) as u64;
        }
    }
    let sig = t0.elapsed();
    println!(
        "[bench] block_state {:.1} ns/read; set_block(flags 2) {:.1} ns; update_neighbors_at on wires {:.1} µs; wire block_signal {:.1} ns ({acc})",
        read.as_nanos() as f64 / n as f64,
        set.as_nanos() as f64 / n as f64,
        upd.as_nanos() as f64 / (n / 10) as f64 / 1000.0,
        sig.as_nanos() as f64 / (n / 10) as f64
    );
}
