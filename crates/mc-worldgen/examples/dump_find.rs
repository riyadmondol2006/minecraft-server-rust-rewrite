//! Find blocks by name in oracle pipeline dumps (debug aid):
//! `cargo run -p mc-worldgen --release --example dump_find -- minecraft:potent_sulfur run/.../pipeline/*`
//! Scans `<region>/features/c.X.Z.nbt` and prints the region and count (first position) per match.

#[path = "common/features_common.rs"]
mod features_common;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((name, dirs)) = args.split_first() else {
        eprintln!("usage: dump_find <block> <region dir>...");
        std::process::exit(2);
    };
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(std::path::Path::new(d).join("features")) else { continue };
        let (mut n, mut first) = (0usize, None);
        for e in rd.flatten() {
            let p = e.path();
            let p = if p.extension().is_some_and(|x| x == "gz") { p.with_extension("") } else { p };
            let c = features_common::read_chunk(&p);
            let min_y = c.min_section * 16;
            for (si, sec) in c.blocks.iter().enumerate() {
                for (i, &v) in sec.iter().enumerate() {
                    if mc_data::BlockState(v as u16).block().name() == name {
                        n += 1;
                        first.get_or_insert((
                            c.x * 16 + (i & 15) as i32,
                            min_y + (si * 16 + (i >> 8)) as i32,
                            c.z * 16 + ((i >> 4) & 15) as i32,
                        ));
                    }
                }
            }
        }
        if n > 0 {
            println!("{d}: {n} x {name}, first at {first:?}");
        }
    }
}
