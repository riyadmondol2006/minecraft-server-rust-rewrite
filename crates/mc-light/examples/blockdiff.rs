//! List block differences between two saves of a world (overworld): `blockdiff <a> <b>`.
#[path = "../tests/support/mod.rs"]
mod support;
use support::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let x = load_dimension(std::path::Path::new(&a[1]), OVERWORLD);
    let y = load_dimension(std::path::Path::new(&a[2]), OVERWORLD);
    let d = block_diff(&x, &y);
    println!("{} changed blocks", d.len());
    for c in d.iter().take(40) {
        println!("{} {} {}: {} -> {}", c.x, c.y, c.z, c.old.block().name(), c.new.block().name());
    }
}
