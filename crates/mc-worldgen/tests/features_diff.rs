//! End-to-end differential test of the FEATURES stage (terrain + carvers + `applyBiomeDecoration`)
//! against real-server dumps from `oracle.sh pipeline` with `generate-structures=false`:
//! `run/worldgen-features/dumps/pipeline*/` (every biome) and
//! `run/worldgen-finish/dumps/pipeline_templates/` (desert well and sulfur springs, the
//! `minecraft:template` feature type).
//!
//! The Rust side reproduces the oracle's fixed decoration order (region ± 2 chunks of terrain, then
//! region ± 1 decorated one chunk at a time in z-then-x order) and compares, per chunk: block
//! states, all six heightmaps, biomes, block entities (id, loot table + seed, spawner, bees,
//! gateway exits), entities (id, position, yaw), scheduled block and fluid ticks, and
//! post-processing marks. Every chunk must be exact, and fossil/template features must have been
//! exercised.
//!
//! Self-skips when `reference/generated` or `server.jar` (structure templates) is absent (CI
//! without Mojang data); otherwise it FAILS when the dumps are missing, so a pass is never vacuous.

#[path = "../examples/common/features_common.rs"]
mod features_common;

use std::path::{Path, PathBuf};

use features_common::{compare_features, dump_has_structures, FStats};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Region directories of every `pipeline*` campaign under `base`.
pub fn region_dirs(base: &Path) -> Vec<PathBuf> {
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
    if !generated.exists() || !r.join("server.jar").exists() {
        eprintln!("skipping: reference/generated or server.jar missing (needs the official 26.3 data)");
        return;
    }
    let mut dirs = region_dirs(&r.join("run/worldgen-features/dumps"));
    assert!(
        !dirs.is_empty(),
        "no feature dumps under run/worldgen-features/dumps/pipeline*/ (run `WG_RUN=run/worldgen-features crates/mc-worldgen/oracle/oracle.sh pipeline <seed> <outdir> <spec>`)"
    );
    let templates = region_dirs(&r.join("run/worldgen-finish/dumps")).into_iter().filter(|d| !dump_has_structures(d)).collect::<Vec<_>>();
    assert!(
        !templates.is_empty(),
        "no template-feature dumps under run/worldgen-finish/dumps/pipeline_templates/ (see crates/mc-worldgen/README.md, Verification)"
    );
    dirs.extend(templates);
    let mut total = FStats::default();
    let mut failures = Vec::new();
    for d in &dirs {
        let seed: i64 = std::fs::read_to_string(d.join("seed.txt")).unwrap().trim().parse().unwrap();
        let s = compare_features(&generated, d, seed);
        eprintln!("{}", s.report(&d.display().to_string()));
        if s.exact_chunks != s.chunks {
            failures.push(format!("{}: {:?}", d.display(), s.first));
        }
        total.add(&s);
    }
    eprintln!("{}", total.report("TOTAL features"));
    assert!(total.chunks >= 1800, "only {} chunks compared", total.chunks);
    assert!(total.template_features >= 10, "fossil/template features not exercised ({} placements)", total.template_features);
    assert!(failures.is_empty(), "feature mismatches:\n{}", failures.join("\n"));
}
