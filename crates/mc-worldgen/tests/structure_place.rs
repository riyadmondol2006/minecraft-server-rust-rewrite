//! Structures placed by the features stage (through `StructureHooks` and the region adapter) must
//! equal vanilla block for block, with block entities (id, loot table, loot seed), on the
//! structures-only worlds of `crates/mc-worldgen/oracle/struct_place.py`.

#[path = "../examples/structure_common/mod.rs"]
mod structure_common;

use structure_common::*;

#[test]
fn placement_matches_vanilla() {
    if !root().join("reference/generated").exists() || !root().join("server.jar").exists() {
        eprintln!("skipping: Mojang reference data missing (not available in CI)");
        return;
    }
    for run in ["s12345", "s987654321"] {
        let w = root().join("run/worldgen-structures/place").join(run).join("world");
        assert!(w.exists(), "{} missing: run crates/mc-worldgen/oracle/struct_place.py <seed> {run}", w.display());
    }
    let report = place::compare_placement(&[]);
    assert!(report.targets.len() >= 28, "campaign incomplete: {} targets", report.targets.len());
    let blocks: u64 = report.targets.iter().map(|t| t.blocks).sum();
    assert!(blocks > 40_000_000, "only {blocks} blocks compared");
    // Known residuals (docs/STATUS.md): the sculk patch feature of an ancient city feature pool
    // element (features stage), one mineshaft corridor crossing a stronghold, one hay block where
    // a desert village street overlaps a desert pyramid.
    let budget = |label: &str| match label {
        "ancient_city" => (180, 4),
        "stronghold" => (10, 0),
        "desert_pyramid" => (1, 0),
        _ => (0, 0),
    };
    let mut bad = Vec::new();
    for t in &report.targets {
        let (blocks_budget, be_budget) = budget(&t.label);
        if t.missing > 0 || t.diff > blocks_budget || t.be_diff > be_budget {
            bad.push(format!(
                "{} {}: {} blocks differ, {} block entities differ, {} vanilla chunks missing",
                t.run, t.label, t.diff, t.be_diff, t.missing
            ));
        }
    }
    assert!(bad.is_empty(), "placement differs from vanilla:\n{}", bad.join("\n"));
}
