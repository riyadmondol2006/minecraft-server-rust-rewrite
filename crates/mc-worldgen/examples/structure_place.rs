//! Structure placement vs vanilla, end to end through the generator pipeline (see
//! `structure_common/place.rs`): `oracle/struct_place.py <seed> <name>` first, then
//! `cargo run -p mc-worldgen --release --example structure_place [name|label...]`.

mod structure_common;

fn main() {
    let only: Vec<String> = std::env::args().skip(1).collect();
    let report = structure_common::place::compare_placement(&only);
    if report.targets.iter().any(|t| t.missing > 0) {
        std::process::exit(1);
    }
}
