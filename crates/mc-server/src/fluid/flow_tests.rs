//! In-process fluid behaviour tests (real `Game`, vanilla data from `server.jar`).

use crate::block::testkit::{TestWorld, assert_state};

/// A single source on flat ground spreads to Manhattan distance 7 with LEVEL = distance
/// (vanilla `FlowingFluid`: drop-off 1, no holes within the slope distance).
#[test]
fn water_spreads_in_a_diamond() {
    let Some(mut w) = TestWorld::flat(2) else { return };
    w.set(0, -60, 0, "water");
    w.ticks(80);
    for dx in -9i32..=9 {
        for dz in -9i32..=9 {
            let d = dx.abs() + dz.abs();
            let s = w.state_string(dx, -60, dz);
            if d == 0 {
                assert_eq!(s, "minecraft:water[level=0]");
            } else if d <= 7 {
                assert_eq!(s, format!("minecraft:water[level={d}]"), "at ({dx}, {dz})");
            } else {
                assert_eq!(s, "minecraft:air", "at ({dx}, {dz})");
            }
        }
    }
}

/// Two sources with one block between them make a third (game rule water_source_conversion).
#[test]
fn infinite_water_source() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "water");
    w.set(2, -60, 0, "water");
    w.ticks(20);
    assert_state(&w, 1, -60, 0, "water[level=0]");
}

/// Removing the source makes the flow recede to air.
#[test]
fn flow_dries_up() {
    let Some(mut w) = TestWorld::flat(2) else { return };
    w.set(0, -60, 0, "water");
    w.ticks(60);
    w.set(0, -60, 0, "air");
    w.ticks(80);
    for dx in -8i32..=8 {
        assert_state(&w, dx, -60, 0, "air");
    }
}

/// Lava source + water: obsidian; flowing lava + water: cobblestone; lava flowing down onto
/// water: stone.
#[test]
fn lava_water_interactions() {
    let Some(mut w) = TestWorld::flat(2) else { return };
    w.set(0, -60, 0, "lava");
    w.set(1, -60, 0, "water");
    assert_state(&w, 0, -60, 0, "obsidian");
    // flowing lava next to a water source
    w.set(5, -60, 5, "water");
    w.ticks(40);
    w.set(5, -60, 9, "lava[level=1]");
    w.tick();
    let s = w.state_string(5, -60, 9);
    assert!(s == "minecraft:cobblestone" || s.starts_with("minecraft:water"), "{s}");
    // lava falling onto a water source: the water block becomes stone (LavaFluid.spreadTo),
    // the falling lava above it stays
    w.set(-8, -60, -8, "water");
    w.ticks(30);
    w.set(-8, -58, -8, "lava");
    w.ticks(90);
    assert_state(&w, -8, -60, -8, "stone");
    assert_state(&w, -8, -59, -8, "lava[level=8]");
}

/// Waterlogged blocks are holes for nothing but hold water; flowing water does not
/// waterlog them (only sources are placed into a `SimpleWaterloggedBlock`).
#[test]
fn flowing_water_does_not_waterlog() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(2, -60, 0, "oak_slab[type=bottom]");
    w.set(0, -60, 0, "water");
    w.ticks(40);
    assert_state(&w, 2, -60, 0, "oak_slab[type=bottom,waterlogged=false]");
}
