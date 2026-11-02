//! Write a console command script of light-relevant block changes for a vanilla world:
//! torches on the surface, holes dug under the sky, glowstone and lava in caves, shafts that
//! open caves to the sky, roofs over open ground, slabs/stairs/leaves/glass in the light path,
//! sea lanterns under water, and light sources placed then removed — several on chunk borders.
//!
//! `incr_cmds <world> <out.txt> [seed]` (positions are taken from finalized interior chunks).
#[path = "../tests/support/mod.rs"]
mod support;

use mc_data::BlockState;
use mc_world::ChunkPos;
use std::collections::HashMap;
use std::fmt::Write;
use support::*;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn block_at(chunks: &HashMap<ChunkPos, VChunk>, x: i32, y: i32, z: i32) -> BlockState {
    chunks.get(&ChunkPos::new(x >> 4, z >> 4)).map_or(BlockState::AIR, |c| c.chunk.get_block((x & 15) as u32, y, (z & 15) as u32))
}

fn surface(chunks: &HashMap<ChunkPos, VChunk>, x: i32, z: i32) -> i32 {
    (-64..320).rev().find(|&y| !block_at(chunks, x, y, z).is_air()).unwrap_or(-64)
}

fn is(chunks: &HashMap<ChunkPos, VChunk>, x: i32, y: i32, z: i32, name: &str) -> bool {
    block_at(chunks, x, y, z).block().name() == name
}

fn opaque(chunks: &HashMap<ChunkPos, VChunk>, x: i32, y: i32, z: i32) -> bool {
    mc_light::props::table().get(block_at(chunks, x, y, z)).dampening == 15
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let chunks = load_dimension(std::path::Path::new(&a[1]), OVERWORLD);
    let seed: u64 = a.get(3).map_or(1, |s| s.parse().unwrap());
    let mut rng = Rng(seed);
    let interior = final_chunks(&chunks, 3);
    assert!(!interior.is_empty(), "no finalized interior chunks");
    let mut out = String::new();
    let pick = |rng: &mut Rng, border: bool| -> (i32, i32) {
        let c = interior[rng.below(interior.len())];
        let (lx, lz) =
            if border { ([0, 15][rng.below(2)], rng.below(16) as i32) } else { (1 + rng.below(14) as i32, 1 + rng.below(14) as i32) };
        let (lx, lz) = if rng.below(2) == 0 { (lx, lz) } else { (lz, lx) };
        (c.x * 16 + lx, c.z * 16 + lz)
    };
    let mut count = HashMap::<&str, usize>::new();
    let mut tries = 0;
    let want = |k: &str, count: &HashMap<&str, usize>, n: usize| count.get(k).copied().unwrap_or(0) < n;
    while tries < 200_000 {
        tries += 1;
        let border = rng.below(3) == 0;
        let (x, z) = pick(&mut rng, border);
        let s = surface(&chunks, x, z);
        let top_is_water = is(&chunks, x, s, z, "minecraft:water");
        let kind = rng.below(11);
        match kind {
            0 if want("torch", &count, 8) && opaque(&chunks, x, s, z) && block_at(&chunks, x, s + 1, z).is_air() => {
                writeln!(out, "setblock {x} {} {z} minecraft:torch", s + 1).unwrap();
                *count.entry("torch").or_default() += 1;
            }
            1 if want("hole", &count, 6) && opaque(&chunks, x, s, z) && opaque(&chunks, x, s - 1, z) => {
                writeln!(out, "setblock {x} {s} {z} minecraft:air").unwrap();
                writeln!(out, "setblock {x} {} {z} minecraft:air", s - 1).unwrap();
                *count.entry("hole").or_default() += 1;
            }
            2 | 3 if want("cave_glowstone", &count, 6) => {
                if let Some(y) = (-58..s - 12).rev().find(|&y| block_at(&chunks, x, y, z).is_air() && opaque(&chunks, x, y - 1, z)) {
                    writeln!(out, "setblock {x} {y} {z} minecraft:glowstone").unwrap();
                    *count.entry("cave_glowstone").or_default() += 1;
                }
            }
            4 if want("shaft", &count, 5) && !top_is_water => {
                if let Some(y) = (s - 40..s - 6).rev().find(|&y| block_at(&chunks, x, y, z).is_air()) {
                    writeln!(out, "fill {x} {y} {z} {x} {s} {z} minecraft:air").unwrap();
                    *count.entry("shaft").or_default() += 1;
                }
            }
            5 if want("roof", &count, 4) && !top_is_water => {
                let y = s + 4;
                writeln!(out, "fill {} {y} {} {} {y} {} minecraft:stone", x - 4, z - 4, x + 4, z + 4).unwrap();
                *count.entry("roof").or_default() += 1;
            }
            6 if want("slab", &count, 4) && opaque(&chunks, x, s, z) => {
                // a pit covered by a bottom slab, a top slab and stairs next to it
                writeln!(out, "fill {x} {} {z} {x} {s} {z} minecraft:air", s - 3).unwrap();
                writeln!(out, "setblock {x} {s} {z} minecraft:oak_slab[type=bottom]").unwrap();
                writeln!(out, "setblock {} {} {z} minecraft:oak_slab[type=top]", x + 1, s + 1).unwrap();
                writeln!(out, "setblock {x} {} {} minecraft:stone_stairs[facing=east,half=bottom]", s + 1, z + 1).unwrap();
                *count.entry("slab").or_default() += 1;
            }
            7 if want("canopy", &count, 3) && !top_is_water => {
                let y = s + 3;
                writeln!(out, "fill {} {y} {} {} {y} {} minecraft:oak_leaves[persistent=true]", x - 2, z - 2, x + 2, z + 2).unwrap();
                writeln!(out, "setblock {x} {} {z} minecraft:glass", y + 1).unwrap();
                *count.entry("canopy").or_default() += 1;
            }
            8 if want("lantern_water", &count, 3) && top_is_water => {
                if let Some(y) =
                    (s - 30..s).find(|&y| is(&chunks, x, y, z, "minecraft:water") && !is(&chunks, x, y - 1, z, "minecraft:water"))
                {
                    writeln!(out, "setblock {x} {y} {z} minecraft:sea_lantern").unwrap();
                    *count.entry("lantern_water").or_default() += 1;
                }
            }
            9 if want("place_remove", &count, 4) && block_at(&chunks, x, s + 2, z).is_air() => {
                writeln!(out, "setblock {x} {} {z} minecraft:glowstone", s + 2).unwrap();
                writeln!(out, "sleep 1").unwrap();
                writeln!(out, "setblock {x} {} {z} minecraft:air", s + 2).unwrap();
                *count.entry("place_remove").or_default() += 1;
            }
            10 if want("cave_lava", &count, 2) => {
                if let Some(y) = (-50..s - 20).rev().find(|&y| block_at(&chunks, x, y, z).is_air() && opaque(&chunks, x, y - 1, z)) {
                    writeln!(out, "setblock {x} {y} {z} minecraft:lava").unwrap();
                    *count.entry("cave_lava").or_default() += 1;
                }
            }
            _ => {}
        }
        if count.values().sum::<usize>() >= 45 {
            break;
        }
    }
    std::fs::write(&a[2], &out).unwrap();
    let mut c: Vec<_> = count.into_iter().collect();
    c.sort();
    eprintln!("wrote {} commands: {c:?}", out.lines().count());
}
