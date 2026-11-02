//! Full pipeline with structures (terrain incl. Beardifier + carvers + `applyBiomeDecoration` with
//! every structure step) against real-server dumps made with `generate-structures=true`:
//! `run/worldgen-finish/dumps/pipeline_structures_<seed>/` (`oracle.sh pipeline <seed> <out>
//! <spec> structures`, specs `crates/mc-worldgen/oracle/structures_<seed>.txt`).
//!
//! Regions cover ancient cities, strongholds crossed by mineshafts, trial chambers, villages
//! (plains, snowy, savanna, desert next to a desert pyramid), monuments, a mansion, outposts,
//! temples, ruins, shipwrecks, bastions, fortresses, nether fossils and end cities in both seeds.
//! Compared per chunk like `features_diff`: blocks, six heightmaps, biomes, block entities (loot
//! seeds), entities (id, position, yaw), block/fluid ticks, post-processing marks. Every chunk must
//! be exact.
//!
//! Self-skips without `reference/generated` / `server.jar`; FAILS when the dumps are missing.

#[path = "../examples/common/features_common.rs"]
mod features_common;

use std::path::{Path, PathBuf};

use features_common::{compare_features, dump_has_structures, FStats};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn features_with_structures_match_vanilla_exactly() {
    let r = root();
    let generated = r.join("reference/generated");
    if !generated.exists() || !r.join("server.jar").exists() {
        eprintln!("skipping: reference/generated or server.jar missing (needs the official 26.3 data)");
        return;
    }
    let mut dirs = Vec::new();
    for seed in ["12345", "987654321"] {
        let base = r.join(format!("run/worldgen-finish/dumps/pipeline_structures_{seed}"));
        let mut found: Vec<PathBuf> = std::fs::read_dir(&base)
            .unwrap_or_else(|_| panic!("{} missing (see crates/mc-worldgen/README.md, Verification)", base.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|d| d.join("region.txt").exists() && d.join("features").is_dir())
            .collect();
        found.sort();
        assert!(found.len() >= 10, "{}: only {} regions", base.display(), found.len());
        dirs.extend(found);
    }
    // spawn chunks of the seeds whose level.dat spawn y is decoration-order dependent (tests/spawn.rs)
    for seed in ["1", "2024", "65536"] {
        let d = r.join(format!("run/worldgen-finish/dumps/spawn_check_{seed}/spawn_{seed}"));
        assert!(d.join("features").is_dir(), "{} missing", d.display());
        dirs.push(d);
    }
    let mut total = FStats::default();
    let mut failures = Vec::new();
    for d in &dirs {
        assert!(dump_has_structures(d), "{} was not generated with structures", d.display());
        let seed: i64 = std::fs::read_to_string(d.join("seed.txt")).unwrap().trim().parse().unwrap();
        let s = compare_features(&generated, d, seed);
        eprintln!("{}", s.report(&d.display().to_string()));
        if s.exact_chunks != s.chunks {
            failures.push(format!("{}: {:?}", d.display(), s.first));
        }
        total.add(&s);
    }
    eprintln!("{}", total.report("TOTAL features+structures"));
    assert!(total.chunks >= 1200, "only {} chunks compared", total.chunks);
    assert!(total.be >= 1500, "only {} block entities compared", total.be);
    assert!(failures.is_empty(), "mismatches:\n{}", failures.join("\n"));
}
