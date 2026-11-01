//! World tests for vegetation, growth and bone meal (need `server.jar`, see `testkit`).
//!
//! OWNERSHIP: agent B (test-only).

use mc_protocol::types::BlockPos;

use super::bonemeal::{Source, grow_crop};
use super::testkit::{TestWorld, assert_state};
use super::{behaviour, props};

fn bonemeal(w: &mut TestWorld, x: i32, y: i32, z: i32) -> bool {
    let mut ctx = w.g.ctx(0);
    grow_crop(&mut ctx, BlockPos::new(x, y, z), Source::Interaction)
}

fn random_ticks(w: &mut TestWorld, x: i32, y: i32, z: i32, n: usize) {
    for _ in 0..n {
        let s = w.block(x, y, z);
        let mut ctx = w.g.ctx(0);
        behaviour(s.block()).random_tick(s, &mut ctx, BlockPos::new(x, y, z));
    }
}

#[test]
fn plants_break_without_their_ground() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    // flowers: #supports_vegetation
    w.set(0, -60, 0, "poppy");
    w.set(0, -61, 0, "stone");
    assert_state(&w, 0, -60, 0, "air");
    // crops: #supports_crops (farmland only)
    w.set(2, -61, 0, "farmland");
    w.set(2, -60, 0, "wheat");
    w.set(2, -61, 0, "dirt");
    assert_state(&w, 2, -60, 0, "air");
    // dead bushes accept sand, nether wart only soul sand
    w.set(4, -61, 0, "sand");
    w.set(4, -60, 0, "dead_bush");
    w.set(5, -60, 0, "stone");
    assert_state(&w, 4, -60, 0, "dead_bush");
    w.set(6, -61, 0, "soul_sand");
    w.set(6, -60, 0, "nether_wart");
    w.set(6, -61, 0, "sand");
    assert_state(&w, 6, -60, 0, "air");
    // double plants: removing the lower half takes the upper one
    w.set(8, -60, 0, "tall_grass[half=lower]");
    w.set(8, -59, 0, "tall_grass[half=upper]");
    w.set(8, -60, 0, "air");
    assert_state(&w, 8, -59, 0, "air");
    // mushrooms in full sky light only survive on podzol / mycelium / nylium
    w.set(0, -61, 3, "stone");
    w.set(0, -60, 3, "red_mushroom");
    w.set(1, -60, 3, "stone");
    assert_state(&w, 0, -60, 3, "air");
    w.set(3, -61, 3, "podzol");
    w.set(3, -60, 3, "brown_mushroom");
    w.set(4, -60, 3, "stone");
    assert_state(&w, 3, -60, 3, "brown_mushroom");
}

#[test]
fn attached_stem_reverts_when_its_fruit_goes() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -61, 0, "farmland");
    w.set(0, -60, 0, "attached_melon_stem[facing=east]");
    w.set(1, -60, 0, "melon");
    w.set(1, -60, 0, "air");
    assert_state(&w, 0, -60, 0, "melon_stem[age=7]");
}

#[test]
fn bone_meal_grows_crops_and_saplings() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -61, 0, "farmland");
    w.set(0, -60, 0, "wheat");
    assert!(bonemeal(&mut w, 0, -60, 0));
    let age = props::AGE.int(w.block(0, -60, 0));
    assert!((2..=5).contains(&age), "CropBlock.growCrops: +nextInt(2..5), got {age}");
    w.set(0, -60, 0, "wheat[age=7]");
    assert!(!bonemeal(&mut w, 0, -60, 0), "fully grown crops are not bone meal targets");
    // beetroots: (2..5) / 3 = 0 or 1
    w.set(2, -61, 0, "farmland");
    w.set(2, -60, 0, "beetroots");
    assert!(bonemeal(&mut w, 2, -60, 0));
    assert!(props::AGE.int(w.block(2, -60, 0)) <= 1);
    // torchflower crops grow 1 per use; age 2 is the torchflower block
    w.set(4, -61, 0, "farmland");
    w.set(4, -60, 0, "torchflower_crop[age=1]");
    assert!(bonemeal(&mut w, 4, -60, 0));
    assert_state(&w, 4, -60, 0, "torchflower");
    // saplings: 45 % success, stage 0 → 1 (tree growth itself is not implemented)
    w.set(6, -60, 0, "oak_sapling");
    for _ in 0..200 {
        if props::STAGE.int(w.block(6, -60, 0)) == 1 {
            break;
        }
        assert!(bonemeal(&mut w, 6, -60, 0));
    }
    assert_state(&w, 6, -60, 0, "oak_sapling[stage=1]");
    // a single dark oak sapling is not a target (2×2 only)
    w.set(8, -60, 0, "dark_oak_sapling");
    assert!(!bonemeal(&mut w, 8, -60, 0));
    // short grass → tall grass (two halves)
    w.set(0, -60, 3, "short_grass");
    assert!(bonemeal(&mut w, 0, -60, 3));
    assert_state(&w, 0, -60, 3, "tall_grass[half=lower]");
    assert_state(&w, 0, -59, 3, "tall_grass[half=upper]");
    // flower beds gain a flower
    w.set(2, -60, 3, "pink_petals[facing=north,flower_amount=2]");
    assert!(bonemeal(&mut w, 2, -60, 3));
    assert_state(&w, 2, -60, 3, "pink_petals[facing=north,flower_amount=3]");
    // stone is not bonemealable
    assert!(!bonemeal(&mut w, 0, -61, 3));
}

#[test]
fn random_ticks_grow_crops_stems_and_wart() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -61, 0, "farmland[moisture=7]");
    w.set(0, -60, 0, "wheat");
    random_ticks(&mut w, 0, -60, 0, 3000);
    assert_state(&w, 0, -60, 0, "wheat[age=7]");
    w.set(3, -61, 0, "soul_sand");
    w.set(3, -60, 0, "nether_wart");
    random_ticks(&mut w, 3, -60, 0, 2000);
    assert_state(&w, 3, -60, 0, "nether_wart[age=3]");
    // a grown pumpkin stem places a pumpkin on a free neighbour with #supports_pumpkin_stem_fruit
    w.set(6, -61, 0, "farmland");
    w.set(6, -60, 0, "pumpkin_stem[age=7]");
    random_ticks(&mut w, 6, -60, 0, 5000);
    let stem = w.state_string(6, -60, 0);
    assert!(stem.starts_with("minecraft:attached_pumpkin_stem"), "{stem}");
    let facing = props::FACING.dir(w.block(6, -60, 0)).unwrap();
    let f = BlockPos::new(6, -60, 0).relative(facing);
    assert_state(&w, f.x, f.y, f.z, "pumpkin");
}
