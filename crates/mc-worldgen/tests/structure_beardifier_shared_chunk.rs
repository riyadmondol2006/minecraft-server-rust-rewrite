//! Regression: `StructureManager::beardifier_for` locked the starts of a source chunk once per
//! reference while keeping earlier guards, so a chunk whose references point at two structures
//! starting in the *same* chunk (a mineshaft next to a ruined portal, ...) re-locked a mutex its
//! own thread held. On a server that froze the tick thread for good (found by a real 26.3 client
//! at view distance 32 timing out, docs/client-compatibility.md). The area is the one where it
//! happened: seed "compat-test-1", around block (6000, 6000).

#[path = "../examples/structure_common/mod.rs"]
mod structure_common;

use std::sync::Arc;
use std::time::Duration;

use mc_world::ChunkPos;
use mc_worldgen::structure::StructureRegistry;
use mc_worldgen::structure::integration::StructureManager;
use structure_common::*;

/// Java `String.hashCode` (the seed of a world created with `level-seed=compat-test-1`).
fn java_hash(s: &str) -> i64 {
    s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32)) as i64
}

/// Would the previous locking order self-deadlock on `p`? (walk each reference's source chunk
/// starts in order until the first valid start of that structure, keeping the matched guard)
fn old_order_deadlocks(m: &StructureManager, p: ChunkPos) -> bool {
    let mut held: Vec<(ChunkPos, usize)> = Vec::new();
    for (structure, chunks) in m.references_at(p).iter() {
        for c in chunks {
            let starts = m.starts_at(*c);
            for (i, s) in starts.iter().enumerate() {
                if held.contains(&(*c, i)) {
                    return true;
                }
                let s = s.lock().unwrap();
                if s.structure == *structure && s.is_valid() {
                    held.push((*c, i));
                    break;
                }
            }
        }
    }
    false
}

#[test]
fn beardifier_with_two_structures_starting_in_one_chunk() {
    if !root().join("server.jar").exists() {
        eprintln!("skipping: server.jar missing (Mojang data, not available in CI)");
        return;
    }
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let seed = java_hash("compat-test-1");
    let m = Arc::new(StructureManager::new(generator(&src, &reg, "minecraft:overworld", seed)));
    let mut found = Vec::new();
    'scan: for r in 0..48i32 {
        for dx in -r..=r {
            for dz in -r..=r {
                if dx.abs() != r && dz.abs() != r {
                    continue;
                }
                let p = ChunkPos::new(375 + dx, 375 + dz);
                if old_order_deadlocks(&m, p) {
                    found.push(p);
                    if found.len() == 3 {
                        break 'scan;
                    }
                }
            }
        }
    }
    assert!(!found.is_empty(), "no chunk with two referenced structures starting in one chunk near (375, 375)");
    for p in found {
        let (tx, rx) = std::sync::mpsc::channel();
        let m2 = m.clone();
        std::thread::spawn(move || {
            let b = m2.beardifier_for(p).is_some();
            let _ = tx.send(b);
        });
        let r = rx.recv_timeout(Duration::from_secs(60));
        assert!(r.is_ok(), "beardifier_for({p}) did not finish: self-deadlock on a structure start");
        println!("beardifier_for({p}) ok (beardifier: {})", r.unwrap());
    }
}
