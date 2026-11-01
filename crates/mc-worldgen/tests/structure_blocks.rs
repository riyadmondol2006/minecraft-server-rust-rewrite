//! Block-state transforms used by structure placement vs vanilla: `BlockState.rotate` (3
//! rotations), `BlockState.mirror` (2 mirrors) and shape predicates for every block state,
//! against `struct_oracle.sh blocks run/worldgen-structures/blocks.bin`.

use std::path::Path;

use mc_data::BlockState;
use mc_worldgen::structure::block;
use mc_worldgen::structure::geom::{Mirror, Rotation};

#[test]
fn block_transforms_match_vanilla() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root.join("reference/generated").exists() {
        eprintln!("skipping: reference data missing");
        return;
    }
    let path = root.join("run/worldgen-structures/blocks.bin");
    let data = std::fs::read(&path)
        .unwrap_or_else(|_| panic!("{} missing; run crates/mc-worldgen/oracle/struct_oracle.sh blocks {}", path.display(), path.display()));
    let n = i32::from_be_bytes(data[0..4].try_into().unwrap()) as usize;
    assert_eq!(n, BlockState::COUNT);
    let mut bad = Vec::new();
    let mut checked = 0usize;
    for i in 0..n {
        let r = &data[4 + i * 13..4 + i * 13 + 13];
        let v = |k: usize| u16::from_be_bytes([r[k * 2], r[k * 2 + 1]]);
        let s = BlockState(i as u16);
        let checks = [
            ("cw90", block::rotate(s, Rotation::Clockwise90).0, v(0)),
            ("cw180", block::rotate(s, Rotation::Clockwise180).0, v(1)),
            ("ccw90", block::rotate(s, Rotation::CounterClockwise90).0, v(2)),
            ("left_right", block::mirror(s, Mirror::LeftRight).0, v(3)),
            ("front_back", block::mirror(s, Mirror::FrontBack).0, v(4)),
        ];
        let flags = v(5);
        let preds = [
            ("dynamic_shape", block::has_dynamic_shape(s), flags & 1 != 0),
            ("collision_full", block::collision_full(s), flags & 2 != 0),
            ("liquid", block::liquid(s), flags & 4 != 0),
            ("liquid_container", block::is_liquid_container(s), flags & 8 != 0),
            ("top_sturdy", block::top_face_sturdy(s), flags & 16 != 0),
            ("outline_full", block::outline_full(s), flags & 32 != 0),
            ("solid_render", block::solid_render(s), flags & 64 != 0),
            ("falling_block", block::is_falling_block(s), flags & 256 != 0),
            ("center_support_down", block::center_support_down_shape(s), r[12] != 0),
        ];
        let mut preds = preds.to_vec();
        for d in mc_worldgen::structure::geom::Direction::ALL {
            preds.push(("face_sturdy", block::face_sturdy(s, d), flags & (512 << d.ordinal()) != 0));
        }
        for (name, got, want) in checks {
            checked += 1;
            if got != want {
                bad.push(format!("{name} {s}: got {} want {}", BlockState(got), BlockState(want)));
            }
        }
        for (name, got, want) in preds {
            checked += 1;
            if got != want {
                bad.push(format!("{name} {s}: got {got} want {want}"));
            }
        }
    }
    eprintln!("checked {checked} transforms/predicates, {} mismatches", bad.len());
    let mut groups: std::collections::BTreeMap<String, usize> = Default::default();
    for b in &bad {
        let k: Vec<&str> = b.split(['[', ' ']).take(2).collect();
        *groups.entry(k.join(":")).or_default() += 1;
    }
    for (k, v) in &groups {
        eprintln!("  {v:5} {k}");
    }
    assert!(bad.is_empty(), "{} mismatches, first: {:#?}", bad.len(), &bad[..bad.len().min(40)]);
}
