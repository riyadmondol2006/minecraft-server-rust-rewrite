//! Compare the spawn column of the Rust pipeline with a vanilla world (debug aid):
//! `cargo run -p mc-worldgen --release --example spawn_debug -- <seed> <vanilla world dir>`

#[path = "common/features_common.rs"]
#[allow(dead_code)]
mod features_common;
mod structure_common;

use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().expect("seed");
    let src = features_common::data_source(Path::new("reference/generated"));
    let g = features_common::pipeline_generator(&src, "minecraft:overworld", seed, true);
    let (spawn, chunks) = g.initial_spawn(4);
    println!("rust spawn {spawn:?} origin {:?}", g.spawn_origin());
    let (x, z) = (spawn.0, spawn.2);
    let region = Path::new(&a[1]).join("dimensions/minecraft/overworld/region");
    let vc = structure_common::place::read_region_chunk(&region, x >> 4, z >> 4).expect("vanilla chunk");
    let states = structure_common::place::chunk_states(&vc);
    let rc = &chunks[&(x >> 4, z >> 4)];
    for y in (spawn.1 - 8..=spawn.1 + 12).rev() {
        let v = states.get(&(y >> 4)).map(|s| s[(((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize].to_string()).unwrap_or_default();
        let r = rc.get(x & 15, y, z & 15).to_string();
        println!("{y:4} {} rust {r:50} java {v}", if r == v { " " } else { "*" });
    }
    let mut diff = 0;
    for (sy, st) in &states {
        for (i, v) in st.iter().enumerate() {
            let (lx, ly, lz) = ((i & 15) as i32, sy * 16 + (i >> 8) as i32, ((i >> 4) & 15) as i32);
            if rc.get(lx, ly, lz) != *v {
                diff += 1;
                if diff <= 10 {
                    println!("diff ({},{ly},{}) rust {} java {v}", (x >> 4) * 16 + lx, (z >> 4) * 16 + lz, rc.get(lx, ly, lz));
                }
            }
        }
    }
    println!("{diff} blocks differ in the spawn chunk");
}
