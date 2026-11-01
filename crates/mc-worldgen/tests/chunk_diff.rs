//! End-to-end differential test: noise + surface (+ biomes, heightmaps) against vanilla 26.3
//! oracle dumps produced by `run/worldgen/run.sh chunks ...` (see README). Every region listed in
//! `crates/mc-worldgen/oracle/campaign.txt` whose dump exists is compared; missing dumps are skipped.

#[path = "../examples/common/diff_common.rs"]
mod diff_common;

use std::path::Path;

use diff_common::{compare_dir, Mode, Stats};

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn chunks_match_vanilla_exactly() {
    let r = root();
    let generated = r.join("reference/generated");
    let campaign = r.join("crates/mc-worldgen/oracle/campaign.txt");
    if !generated.exists() || !campaign.exists() {
        eprintln!("skipping: reference data or campaign list missing");
        return;
    }
    let mut regions: Vec<(String, i64, std::path::PathBuf, Mode)> = vec![
        ("minecraft:overworld".into(), 12345, r.join("run/worldgen/dumps/noise_overworld_12345"), Mode::Noise),
        ("minecraft:overworld".into(), 12345, r.join("run/worldgen/dumps/surface_overworld_12345"), Mode::Surface),
        ("minecraft:the_nether".into(), 12345, r.join("run/worldgen/dumps/nether_12345_a"), Mode::Surface),
        ("minecraft:the_end".into(), 12345, r.join("run/worldgen/dumps/end_12345_a"), Mode::Surface),
        ("minecraft:the_end".into(), 12345, r.join("run/worldgen/dumps/end_12345_b"), Mode::Surface),
    ];
    for line in std::fs::read_to_string(&campaign).unwrap().lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() != 7 || f[0].starts_with('#') {
            continue;
        }
        let dir = r.join("run/worldgen/dumps/campaign").join(f[6]);
        if dir.join(".done").exists() {
            regions.push((f[0].to_string(), f[1].parse().unwrap(), dir, Mode::Surface));
        }
    }
    let mut total = Stats::default();
    let mut failures = Vec::new();
    let mut compared_dirs = 0usize;
    for (dim, seed, dir, mode) in regions {
        if !dir.exists() {
            continue;
        }
        compared_dirs += 1;
        let s = compare_dir(&generated, &dir, &dim, seed, mode);
        eprintln!("{}", s.report(&format!("{dim} {seed} {mode:?} {}", dir.display())));
        if s.block_diff + s.biome_diff + s.height_diff != 0 {
            failures.push(format!("{}: {:?}", dir.display(), s.first_diffs));
        }
        total.add(&s);
    }
    eprintln!("{}", total.report("TOTAL"));
    // Reference data exists, so an empty comparison means the dumps are missing: fail rather
    // than report a vacuous pass. Regenerate with `crates/mc-worldgen/oracle/oracle.sh campaign`.
    assert!(compared_dirs > 0, "no oracle dumps found under run/worldgen/dumps; nothing was compared");
    assert!(failures.is_empty(), "mismatches:\n{}", failures.join("\n"));
}
