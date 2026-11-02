//! Debug probe: dump one column (blocks, sources, vanilla vs mcrs light).
//! `probe <world> <dim> <x> <z> <y0> <y1>`
#[path = "../tests/support/mod.rs"]
mod support;
use mc_light::LightLayer;
use mc_world::ChunkPos;
use support::*;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dim = match a[2].as_str() {
        "the_nether" => NETHER,
        "the_end" => END,
        _ => OVERWORLD,
    };
    let (x, z, y0, y1): (i32, i32, i32, i32) = (a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap(), a[6].parse().unwrap());
    let chunks = load_dimension(std::path::Path::new(&a[1]), dim);
    let (engine, _, _) = relight(&chunks, dim);
    let pos = ChunkPos::new(x >> 4, z >> 4);
    let v = &chunks[&pos];
    println!("status {:?} light_on {}", v.status, v.light_on);
    if let Some(s) = engine.sky_sources(pos) {
        println!("lowest source y here {}", s.lowest_source_y((x & 15) as usize, (z & 15) as usize));
    }
    for y in (y0..=y1).rev() {
        let b = v.chunk.get_block((x & 15) as u32, y, (z & 15) as u32);
        let vs = v.sky.get(&(y >> 4)).map(|a| {
            let i = ((y & 15) as usize) << 8 | ((z & 15) as usize) << 4 | (x & 15) as usize;
            (a[i >> 1] >> ((i & 1) * 4)) & 15
        });
        let vb = v.block.get(&(y >> 4)).map(|a| {
            let i = ((y & 15) as usize) << 8 | ((z & 15) as usize) << 4 | (x & 15) as usize;
            (a[i >> 1] >> ((i & 1) * 4)) & 15
        });
        let ms = engine
            .data_layer(LightLayer::Sky, pos.x, y >> 4, pos.z)
            .map(|d| d.get((x & 15) as usize, (y & 15) as usize, (z & 15) as usize));
        let mb = engine
            .data_layer(LightLayer::Block, pos.x, y >> 4, pos.z)
            .map(|d| d.get((x & 15) as usize, (y & 15) as usize, (z & 15) as usize));
        let name = b.block().name();
        let props: Vec<String> = b.properties().map(|(k, v)| format!("{k}={v}")).collect();
        println!("y={y:4} sky v={vs:?} m={ms:?} block v={vb:?} m={mb:?}  {name}[{}]", props.join(","));
    }
}
