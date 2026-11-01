//! End-to-end differential test of the FEATURES stage (terrain + carvers + `applyBiomeDecoration`)
//! against real-server dumps from `oracle.sh pipeline` (`run/worldgen-features/dumps/pipeline*/`).
//!
//! The Rust side reproduces the oracle's fixed decoration order (region ± 2 chunks of terrain, then
//! region ± 1 decorated one chunk at a time in z-then-x order) and compares, per chunk: block
//! states, all six heightmaps, biomes, block entities (id, loot table + seed, spawner, bees,
//! gateway exits), entities (id, position, yaw), scheduled block and fluid ticks, and
//! post-processing marks.
//!
//! Self-skips when `reference/generated` is absent (CI without Mojang data); otherwise it FAILS when
//! no dumps exist, so a pass is never vacuous. Chunks whose 3x3 decoration neighbourhood ran a
//! feature type that is not ported (fossil / template need the structure module's templates) are
//! reported as known gaps instead of failures; every other chunk must match exactly.

#[path = "../examples/common/features_common.rs"]
mod features_common;

use std::path::{Path, PathBuf};

use features_common::{compare_features, FStats};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn region_dirs(base: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(base) else { return out };
    for campaign in rd.flatten().map(|e| e.path()) {
        let name = campaign.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if !name.starts_with("pipeline") || !campaign.is_dir() {
            continue;
        }
        if let Ok(regions) = std::fs::read_dir(&campaign) {
            for d in regions.flatten().map(|e| e.path()) {
                if d.join("region.txt").exists() && d.join("seed.txt").exists() && d.join("features").is_dir() {
                    out.push(d);
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn features_match_vanilla_exactly() {
    let r = root();
    let generated = r.join("reference/generated");
    if !generated.exists() {
        eprintln!("skipping: reference/generated missing (needs the official 26.3 data)");
        return;
    }
    let dirs = region_dirs(&r.join("run/worldgen-features/dumps"));
    assert!(
        !dirs.is_empty(),
        "no feature dumps under run/worldgen-features/dumps/pipeline*/ (run `WG_RUN=run/worldgen-features crates/mc-worldgen/oracle/oracle.sh pipeline <seed> <outdir> <spec>`)"
    );
    let mut total = FStats::default();
    let mut failures = Vec::new();
    for d in &dirs {
        let seed: i64 = std::fs::read_to_string(d.join("seed.txt")).unwrap().trim().parse().unwrap();
        let s = compare_features(&generated, d, seed);
        eprintln!("{}", s.report(&d.display().to_string()));
        if s.exact_chunks + s.tainted_diff_chunks != s.chunks {
            failures.push(format!("{}: {:?}", d.display(), s.first));
        }
        total.add(&s);
    }
    eprintln!("{}", total.report("TOTAL features"));
    assert!(total.chunks > 0);
    assert!(failures.is_empty(), "feature mismatches outside known gaps:\n{}", failures.join("\n"));
}
