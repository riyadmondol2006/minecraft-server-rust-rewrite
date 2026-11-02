//! `BonusChestFeature` (world option "bonus chest") against the official server: the oracle places
//! it on the ServerLevel at a region's centre chunk with `RandomSource.create(seed)` like
//! `setInitialSpawn` (`WgPipeline` spec suffix `bonus=<seed>`, dumps
//! `run/worldgen-finish/dumps/bonus_12345/`, spec `oracle/bonus_12345.txt`); mcrs reproduces the
//! region and places the chest with the same random. Chest/torch positions and the chest's loot
//! table + seed must match. Self-skips without Mojang data, fails without dumps.

#[path = "../examples/common/features_common.rs"]
#[allow(dead_code)]
mod features_common;

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn bonus_chest_matches_vanilla() {
    let r = root();
    let generated = r.join("reference/generated");
    if !generated.exists() || !r.join("server.jar").exists() {
        eprintln!("skipping: reference/generated or server.jar missing (needs the official 26.3 data)");
        return;
    }
    let base = r.join("run/worldgen-finish/dumps/bonus_12345");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&base)
        .unwrap_or_else(|_| panic!("{} missing (see crates/mc-worldgen/README.md, Verification)", base.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|d| d.join("bonus.txt").exists())
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 5, "only {} bonus regions", dirs.len());
    let mut bad = Vec::new();
    for d in &dirs {
        match features_common::compare_bonus(&generated, d, 12345) {
            Ok(s) => eprintln!("{}: {s}", d.display()),
            Err(e) => bad.push(format!("{}: {e}", d.display())),
        }
    }
    assert!(bad.is_empty(), "bonus chest differs:\n{}", bad.join("\n"));
}
