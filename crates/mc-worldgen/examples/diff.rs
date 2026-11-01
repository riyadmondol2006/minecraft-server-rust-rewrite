//! Differential test against vanilla oracle dumps.
//!
//! ```sh
//! cargo run -p mc-worldgen --release --example diff -- \
//!     --java run/worldgen/dumps/surface_overworld_12345 --dim minecraft:overworld --seed 12345 --mode surface
//! ```
//! Several `--java DIR` (each with its own `--dim/--seed/--mode` before it) may be given.

#[path = "common/diff_common.rs"]
mod diff_common;

use std::path::PathBuf;

use diff_common::{compare_dir, Mode, Stats};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut generated = PathBuf::from("reference/generated");
    let (mut dim, mut seed, mut mode) = ("minecraft:overworld".to_string(), 0i64, Mode::Surface);
    let mut total = Stats::default();
    let mut ok = true;
    let mut i = 0;
    while i < args.len() {
        let v = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--generated" => generated = PathBuf::from(&v),
            "--dim" => dim = v,
            "--seed" => seed = v.parse().expect("seed"),
            "--mode" => {
                mode = match v.as_str() {
                    "biomes" => Mode::Biomes,
                    "noise" => Mode::Noise,
                    "surface" => Mode::Surface,
                    "carvers" => Mode::Carvers,
                    "generate" => Mode::Generate,
                    _ => panic!("mode must be biomes|noise|surface|carvers|generate"),
                }
            }
            "--java" => {
                let t = std::time::Instant::now();
                let s = compare_dir(&generated, &PathBuf::from(&v), &dim, seed, mode);
                println!("{}  [{:.1}s]", s.report(&format!("{dim} seed {seed} {mode:?} {v}")), t.elapsed().as_secs_f64());
                for d in &s.first_diffs {
                    println!("    {d}");
                }
                ok &= s.block_diff == 0 && s.biome_diff == 0 && s.height_diff == 0;
                total.add(&s);
            }
            o => panic!("unknown argument {o}"),
        }
        i += 2;
    }
    println!("{}", total.report("TOTAL"));
    std::process::exit(if ok { 0 } else { 1 });
}
