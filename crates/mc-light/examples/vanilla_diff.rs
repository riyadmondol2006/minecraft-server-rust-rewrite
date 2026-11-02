//! Relight vanilla-saved worlds from scratch and compare with vanilla's saved light.
//!
//! `cargo run --release -p mc-light --example vanilla_diff -- <world dir>... [--dim overworld|the_nether|the_end|all]`
#[path = "../tests/support/mod.rs"]
mod support;

use support::*;

fn main() {
    let mut worlds = Vec::new();
    let mut dims = vec![OVERWORLD, NETHER, END];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--dim" {
            let d = args.next().expect("--dim value");
            dims = match d.as_str() {
                "overworld" => vec![OVERWORLD],
                "the_nether" => vec![NETHER],
                "the_end" => vec![END],
                _ => vec![OVERWORLD, NETHER, END],
            };
        } else {
            worlds.push(std::path::PathBuf::from(a));
        }
    }
    let mut grand = [Stats::default(), Stats::default(), Stats::default()];
    for w in &worlds {
        for &dim in &dims {
            let t0 = std::time::Instant::now();
            let chunks = load_dimension(w, dim);
            if chunks.is_empty() {
                continue;
            }
            let load = t0.elapsed();
            let (engine, light_time, lit) = relight(&chunks, dim);
            let mut by_status = std::collections::BTreeMap::new();
            for c in chunks.values() {
                *by_status.entry(c.status.name()).or_insert(0usize) += 1;
            }
            println!(
                "== {} {}: {} chunks {:?}; load {:.2}s; relight {} chunks in {:.3}s ({:.0} chunks/s)",
                w.display(),
                dim.name,
                chunks.len(),
                by_status,
                load.as_secs_f64(),
                lit,
                light_time.as_secs_f64(),
                lit as f64 / light_time.as_secs_f64()
            );
            for (ri, radius) in [0, 1, 2].into_iter().enumerate() {
                let which = final_chunks(&chunks, radius);
                let st = compare_all(&engine, &chunks, &which, dim.has_sky);
                println!(
                    "  radius {radius}: {} chunks, {} exact ({:.3}%), sections {}/{} values equal, {} saved-form exact ({} zero-materialization diffs), nibbles {:.5}%",
                    st.chunks,
                    st.chunks_exact,
                    if st.chunks == 0 { 0.0 } else { st.chunks_exact as f64 * 100.0 / st.chunks as f64 },
                    st.sections_values_equal,
                    st.sections,
                    st.sections_exact_saved_form,
                    st.zero_materialization,
                    st.nibble_rate()
                );
                if radius == 1 {
                    for d in st.first_diffs.iter().take(8) {
                        println!("    {d}");
                    }
                }
                grand[ri].add(&st);
            }
        }
    }
    for (ri, g) in grand.iter().enumerate() {
        println!(
            "TOTAL radius {ri}: {} chunks, {} exact, sections {}/{} values equal, nibbles {}/{} = {:.6}%",
            g.chunks,
            g.chunks_exact,
            g.sections_values_equal,
            g.sections,
            g.nibbles_equal,
            g.nibbles,
            g.nibble_rate()
        );
    }
}
