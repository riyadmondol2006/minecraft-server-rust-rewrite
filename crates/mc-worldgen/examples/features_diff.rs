//! Features differential run against `oracle.sh pipeline` dumps.
//!
//! ```sh
//! cargo run -p mc-worldgen --release --example features_diff -- --seed 12345 run/worldgen-features/dumps/pipeline/<region> ...
//! ```
//! Each region directory holds `region.txt`, optionally `seed.txt`, and `features/c.X.Z.nbt`.

#[path = "common/features_common.rs"]
mod features_common;

use std::path::PathBuf;

use features_common::{FStats, compare_features};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut generated = PathBuf::from("reference/generated");
    let mut seed: Option<i64> = None;
    let mut total = FStats::default();
    let mut ok = true;
    let mut i = 0;
    let mut top = 25usize;
    while i < args.len() {
        match args[i].as_str() {
            "--generated" => {
                generated = PathBuf::from(&args[i + 1]);
                i += 2;
                continue;
            }
            "--seed" => {
                seed = Some(args[i + 1].parse().expect("seed"));
                i += 2;
                continue;
            }
            "--top" => {
                top = args[i + 1].parse().expect("top");
                i += 2;
                continue;
            }
            d => {
                let dir = PathBuf::from(d);
                let s = seed
                    .or_else(|| std::fs::read_to_string(dir.join("seed.txt")).ok().and_then(|x| x.trim().parse().ok()))
                    .expect("--seed or seed.txt");
                let t = std::time::Instant::now();
                let st = compare_features(&generated, &dir, s);
                println!("{}  [{:.1}s]", st.report(d), t.elapsed().as_secs_f64());
                for f in &st.first {
                    println!("    {f}");
                }
                ok &= st.block_diff == 0 && st.height_diff == 0 && st.be_diff == 0 && st.biome_diff == 0;
                total.add(&st);
                i += 1;
            }
        }
    }
    println!("{}", total.report("TOTAL"));
    let mut pairs: Vec<_> = total.pairs.iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(a.1));
    for ((r, j), n) in pairs.iter().take(top) {
        println!("  {n:8}  rust {r}  <->  java {j}");
    }
    std::process::exit(if ok { 0 } else { 1 });
}
