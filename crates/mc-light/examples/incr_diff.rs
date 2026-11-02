//! Incremental-update differential test.
//!
//! `incr_diff <base world> <post world>`: `post` = `base` after console commands ran on the
//! official server. mcrs loads `base` through the vanilla load path (saved light queued,
//! `initialize_light(lighted)`), applies every block that differs between the two worlds via
//! `block_changed`, runs the light updates and compares with vanilla's saved light of `post`.
//! It also relights `post` from scratch and compares that too.
#[path = "../tests/support/mod.rs"]
mod support;

use support::*;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (base_dir, post_dir) = (std::path::Path::new(&a[1]), std::path::Path::new(&a[2]));
    let report = incremental(base_dir, post_dir, OVERWORLD);
    print!("{report}");
}

pub fn incremental(base_dir: &std::path::Path, post_dir: &std::path::Path, dim: Dim) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let mut base = load_dimension(base_dir, dim);
    let post = load_dimension(post_dir, dim);
    let mut engine = load_path(&base, dim);
    let which = final_chunks(&base, 1);
    let st = compare_all(&engine, &base, &which, dim.has_sky);
    writeln!(out, "base after load path: {} chunks, {} exact, nibbles {:.6}%", st.chunks, st.chunks_exact, st.nibble_rate()).unwrap();
    let changes = block_diff(&base, &post);
    writeln!(out, "block changes between base and post: {}", changes.len()).unwrap();
    let t0 = std::time::Instant::now();
    for c in &changes {
        apply_change(&mut engine, &mut base, c);
    }
    let processed = engine.run_updates(&Getter(&base));
    let dt = t0.elapsed();
    writeln!(
        out,
        "applied {} changes + run_updates in {:.3} ms ({} queue entries; {:.0} changes/s)",
        changes.len(),
        dt.as_secs_f64() * 1e3,
        processed,
        changes.len() as f64 / dt.as_secs_f64()
    )
    .unwrap();
    let which = final_chunks(&post, 1);
    let st = compare_all(&engine, &post, &which, dim.has_sky);
    writeln!(
        out,
        "incremental vs vanilla post: {} chunks, {} exact, sections {}/{} equal ({} saved-form exact), nibbles {}/{} = {:.6}%",
        st.chunks,
        st.chunks_exact,
        st.sections_values_equal,
        st.sections,
        st.sections_exact_saved_form,
        st.nibbles_equal,
        st.nibbles,
        st.nibble_rate()
    )
    .unwrap();
    for d in st.first_diffs.iter().take(10) {
        writeln!(out, "  {d}").unwrap();
    }
    let (scratch, _, _) = relight(&post, dim);
    let st2 = compare_all(&scratch, &post, &which, dim.has_sky);
    writeln!(
        out,
        "from-scratch(post) vs vanilla post: {} chunks, {} exact, nibbles {:.6}%",
        st2.chunks,
        st2.chunks_exact,
        st2.nibble_rate()
    )
    .unwrap();
    for d in st2.first_diffs.iter().take(5) {
        writeln!(out, "  {d}").unwrap();
    }
    out
}
