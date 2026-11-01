//! Locate chunks whose surface biome is one of the requested biomes (uncached vanilla resolver),
//! to pick interesting regions for differential tests.
//!
//! `cargo run -p mc-worldgen --release --example find_biomes -- <seed> <radius_chunks> <step_chunks> biome...`

use mc_registry::DirSource;
use mc_worldgen::NoiseChunkGenerator;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let radius: i32 = a[1].parse().unwrap();
    let step: i32 = a[2].parse().unwrap();
    let wanted: Vec<String> = a[3..].iter().map(|s| if s.contains(':') { s.clone() } else { format!("minecraft:{s}") }).collect();
    let src = DirSource::new("reference/generated");
    let g = NoiseChunkGenerator::new(&src, "minecraft:overworld", seed, |_| Some(0)).unwrap();
    for w in &wanted {
        let mut found = 0;
        'outer: for r in (0..=radius).step_by(step as usize) {
            for cz in (-r..=r).step_by(step as usize) {
                for cx in (-r..=r).step_by(step as usize) {
                    if cx.abs() != r && cz.abs() != r {
                        continue;
                    }
                    // quart y 16 = block y 64 (sea level surface)
                    if g.biome_at_quart(cx * 4 + 2, 16, cz * 4 + 2) == w {
                        println!("{w} at chunk {cx} {cz}");
                        found += 1;
                        if found >= 2 {
                            break 'outer;
                        }
                    }
                }
            }
        }
        if found == 0 {
            println!("{w}: not found within {radius} chunks");
        }
    }
}
