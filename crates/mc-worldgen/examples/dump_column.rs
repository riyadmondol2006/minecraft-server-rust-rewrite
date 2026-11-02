//! Print one column of an oracle dump (debug aid):
//! `cargo run -p mc-worldgen --release --example dump_column -- <c.X.Z.nbt> <x> <z> <y0> <y1>`

#[path = "common/features_common.rs"]
#[allow(dead_code)]
mod features_common;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = features_common::read_chunk(std::path::Path::new(&a[0]));
    let p = |i: usize| a[i].parse::<i32>().expect("number");
    let (x, z, y0, y1) = (p(1), p(2), p(3), p(4));
    let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
    for (k, v) in &c.heightmaps {
        println!("{k} = {}", v[lz * 16 + lx]);
    }
    for y in (y0..=y1).rev() {
        let si = ((y - c.min_section * 16) >> 4) as usize;
        let i = (((y & 15) as usize) << 8) | (lz << 4) | lx;
        println!("{y:4} {}", mc_data::BlockState(c.blocks[si][i] as u16));
    }
}
