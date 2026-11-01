//! Trace one structure attempt: `structure_debug <dim> <seed> <chunkX> <chunkZ> <structure>`.

mod structure_common;

use mc_world::ChunkPos;
use mc_worldgen::structure::climate::ClimateCtx;
use mc_worldgen::structure::{GenCtx, Heightmap};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dim, seed) = (a[1].as_str(), a[2].parse::<i64>().unwrap());
    let (cx, cz) = (a[3].parse::<i32>().unwrap(), a[4].parse::<i32>().unwrap());
    let src = structure_common::source();
    let reg = mc_worldgen::structure::StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let sg = structure_common::generator(&src, &reg, dim, seed);
    let si = sg.structure_index(&a[5]).expect("structure");
    for &set in &sg.possible_sets {
        let def = &sg.reg.sets[set];
        println!("set {} structure_chunk={}", def.name, sg.is_structure_chunk(set, cx, cz));
    }
    let core = sg.core();
    let mut climate = ClimateCtx::new();
    let mut ctx = GenCtx::new(&sg, &mut climate, ChunkPos::new(cx, cz), si);
    let (mx, mz) = (ctx.middle_block_x(), ctx.middle_block_z());
    println!("could_exist_on_top_of_center = {}", ctx.could_valid_biome_exist_on_top_of_chunk_center());
    for hm in [Heightmap::OceanFloorWg, Heightmap::WorldSurfaceWg] {
        println!("first occupied {hm:?} at {mx},{mz} = {}", ctx.first_occupied_height(mx, mz, hm));
    }
    let y = ctx.first_occupied_height(mx, mz, Heightmap::OceanFloorWg);
    let b = ctx.climate.point(core, mx >> 2, y >> 2, mz >> 2);
    println!("cached point biome at ({mx},{y},{mz}) = {}", core.biomes.name(b));
    let mut fresh = ClimateCtx::new();
    let b2 = fresh.point(core, mx >> 2, y >> 2, mz >> 2);
    println!("fresh point biome = {}", core.biomes.name(b2));
    for qy in ((y >> 2) - 3)..=((y >> 2) + 3) {
        let b3 = fresh.point(core, mx >> 2, qy, mz >> 2);
        println!("  qy {qy}: {}", core.biomes.name(b3));
    }
    let starts = sg.create_starts(ChunkPos::new(cx, cz));
    for s in starts {
        println!("start {} pieces {}", sg.reg.structures[s.structure].name, s.pieces.len());
    }
}
