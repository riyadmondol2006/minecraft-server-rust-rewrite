//! Decorate a box and log every fossil / template feature placement (to pick oracle regions):
//! `cargo run -p mc-worldgen --release --example find_template_features -- <dim> <seed> <x0> <z0> <x1> <z1> [threads]`
//! (chunk coordinates; uses `MCRS_WG_LOG_TEMPLATES`).

#[path = "common/features_common.rs"]
#[allow(dead_code)]
mod features_common;

use std::collections::HashMap;
use std::path::Path;

use mc_world::ChunkPos;

fn main() {
    // SAFETY: set before any thread is spawned
    unsafe { std::env::set_var("MCRS_WG_LOG_TEMPLATES", "1") };
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dim = a[0].as_str();
    let seed: i64 = a[1].parse().expect("seed");
    let p = |i: usize| a[i].parse::<i32>().expect("coordinate");
    let (x0, z0, x1, z1) = (p(2), p(3), p(4), p(5));
    let threads = a.get(6).map(|t| t.parse().expect("threads")).unwrap_or(8usize);
    let src = features_common::data_source(Path::new("reference/generated"));
    let g = features_common::pipeline_generator(&src, dim, seed, false);
    let t = std::time::Instant::now();
    let positions: Vec<(i32, i32)> = (z0 - 1..=z1 + 1).flat_map(|z| (x0 - 1..=x1 + 1).map(move |x| (x, z))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut map = HashMap::new();
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|_| {
                let (positions, next, g) = (&positions, &next, &g);
                s.spawn(move || {
                    let mut v = Vec::new();
                    while let Some(&(x, z)) = positions.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        v.push(((x, z), g.generate_proto(ChunkPos::new(x, z))));
                    }
                    v
                })
            })
            .collect();
        for h in hs {
            map.extend(h.join().unwrap());
        }
    });
    let st = g.decorate_area(&mut map, (x0, z0, x1, z1), threads).expect("decorate");
    eprintln!("{} chunks in {:.1}s, {} template features", (x1 - x0 + 1) * (z1 - z0 + 1), t.elapsed().as_secs_f64(), st.template_features);
}
