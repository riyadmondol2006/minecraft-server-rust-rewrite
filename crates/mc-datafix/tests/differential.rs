//! Full differential runs against the official 26.3 server (ignored: they need the generated
//! worlds under `run/datafix/` and Java; see the README).
//!
//!   cargo test -p mc-datafix --release --test differential -- --ignored --nocapture

#[allow(dead_code)]
#[path = "../examples/common/region.rs"]
mod region;

use mc_datafix::{ChunkContext, DataKind, Value, upgrade};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const VERSIONS: [&str; 8] = ["1.18.2", "1.19.4", "1.20.1", "1.20.6", "1.21.1", "1.21.4", "1.21.11", "26.2"];
const DIMS: [(&str, &str); 3] = [("overworld", ""), ("the_nether", "DIM-1"), ("the_end", "DIM1")];

fn run_dir() -> PathBuf {
    std::env::var_os("DATAFIX_RUN").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/datafix"))
}

fn records(dir: &Path) -> BTreeMap<(String, usize, usize), mc_nbt::Compound> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("mca") {
            continue;
        }
        let r = region::Region::open(&p).unwrap();
        for (x, z) in r.chunks() {
            let bytes = r.read(x, z).unwrap().unwrap();
            out.insert((p.file_name().unwrap().to_string_lossy().to_string(), x, z), region::read_nbt(&bytes).unwrap());
        }
    }
    out
}

/// Every chunk / entity chunk / POI chunk upgraded by mc-datafix must equal what the official
/// server wrote with `--forceUpgrade` (scripts/force_upgrade.py). Records the official upgrader
/// left at their old DataVersion are counted separately: vanilla `RegionStorageUpgrader.upgrade`
/// closes the storage without joining the last write, and `IOWorker.close` drops a store task that
/// has not started yet, so the final chunk of a storage is sometimes not rewritten.
#[test]
#[ignore]
fn force_upgrade_worlds_match_exactly() {
    let run = run_dir();
    let mut checked = 0;
    for v in VERSIONS {
        let orig = run.join("worlds").join(v).join("world");
        let up = run.join("upgraded").join(v).join("world");
        if !orig.exists() || !up.exists() {
            eprintln!("skipping {v}: no generated/upgraded world");
            continue;
        }
        let (mut total, mut exact, mut skipped) = (0usize, 0usize, 0usize);
        for (dim, legacy) in DIMS {
            for kind in ["region", "entities", "poi"] {
                let modern = orig.join("dimensions/minecraft").join(dim).join(kind);
                let src = if modern.exists() {
                    modern
                } else if legacy.is_empty() {
                    orig.join(kind)
                } else {
                    orig.join(legacy).join(kind)
                };
                let vanilla = records(&up.join("dimensions/minecraft").join(dim).join(kind));
                for (key, rec) in records(&src) {
                    let from = mc_datafix::data_version(&rec).unwrap_or(-1);
                    let k = match kind {
                        "region" => DataKind::Chunk(ChunkContext::new(&format!("minecraft:{dim}"), Some("minecraft:noise"))),
                        "entities" => DataKind::Entities,
                        _ => DataKind::Poi,
                    };
                    let van_rec =
                        vanilla.get(&key).cloned().unwrap_or_else(|| panic!("{v} {dim} {kind} {key:?} missing in vanilla output"));
                    if mc_datafix::data_version(&van_rec) != Some(mc_datafix::CURRENT_VERSION) {
                        skipped += 1;
                        continue;
                    }
                    let ours = Value::Compound(Value::from_compound(upgrade(k, rec, from).unwrap()));
                    let van = Value::Compound(Value::from_compound(van_rec));
                    total += 1;
                    if ours.same(&van) {
                        exact += 1;
                    } else {
                        eprintln!("{v} {dim} {kind} {key:?} differs");
                    }
                }
            }
        }
        eprintln!("{v}: {exact}/{total} records exact ({skipped} not rewritten by vanilla, excluded)");
        assert_eq!(exact, total, "{v}");
        checked += 1;
    }
    assert!(checked > 0, "no worlds found under {}", run.display());
}
