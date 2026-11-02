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

#[test]
fn leaves_track_the_distance_to_logs() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "oak_log");
    w.run("fill 1 -60 0 8 -60 0 oak_leaves[persistent=false,distance=7]");
    w.ticks(10);
    for x in 1..=7 {
        assert_eq!(props::DISTANCE.int(w.block(x, -60, 0)), x, "leaves at x = {x}");
    }
    assert_eq!(props::DISTANCE.int(w.block(8, -60, 0)), 7);
    w.set(0, -60, 0, "air");
    w.ticks(10);
    for x in 1..=8 {
        assert_eq!(props::DISTANCE.int(w.block(x, -60, 0)), 7, "leaves at x = {x} after the log went");
    }
    // decaying leaves (distance 7, not persistent) disappear on a random tick
    random_ticks(&mut w, 4, -60, 0, 1);
    assert_state(&w, 4, -60, 0, "air");
}

#[test]
fn farmland_dries_and_turns_to_dirt_under_blocks() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -61, 0, "farmland[moisture=2]");
    random_ticks(&mut w, 0, -61, 0, 2);
    assert_state(&w, 0, -61, 0, "farmland[moisture=0]");
    random_ticks(&mut w, 0, -61, 0, 1);
    assert_state(&w, 0, -61, 0, "dirt");
    // water within 4 blocks keeps it wet
    w.set(3, -61, 0, "farmland");
    w.set(6, -61, 0, "water");
    random_ticks(&mut w, 3, -61, 0, 1);
    assert_state(&w, 3, -61, 0, "farmland[moisture=7]");
    // a solid block on top turns it into dirt on the next tick
    w.set(3, -60, 0, "stone");
    assert_state(&w, 3, -61, 0, "farmland[moisture=7]");
    w.tick();
    assert_state(&w, 3, -61, 0, "dirt");
}

#[test]
fn snow_layers_need_a_full_face() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "snow[layers=2]");
    w.set(0, -61, 0, "stone_slab[type=bottom]");
    assert_state(&w, 0, -60, 0, "air");
    w.set(2, -61, 0, "stone_slab[type=top]");
    w.set(2, -60, 0, "snow");
    w.set(3, -60, 0, "stone");
    assert_state(&w, 2, -60, 0, "snow[layers=1]");
}

#[test]
fn columns_break_from_the_bottom() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -61, 0, "sand");
    w.set(0, -60, 0, "cactus");
    w.set(0, -59, 0, "cactus");
    w.set(0, -61, 0, "stone");
    w.ticks(3);
    assert_state(&w, 0, -60, 0, "air");
    assert_state(&w, 0, -59, 0, "air");
    // sugar cane needs water next to its ground
    w.set(3, -61, 0, "sand");
    w.set(3, -60, 0, "sugar_cane");
    w.set(4, -60, 0, "stone");
    w.tick();
    assert_state(&w, 3, -60, 0, "air");
    w.set(6, -61, 0, "sand");
    w.set(7, -61, 0, "water");
    w.set(6, -60, 0, "sugar_cane");
    w.set(5, -60, 0, "stone");
    w.tick();
    assert_state(&w, 6, -60, 0, "sugar_cane[age=0]");
}

#[test]
fn growing_plants_and_bamboo_grow() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    // weeping vines hang from netherrack and grow down into air
    w.set(0, -55, 0, "netherrack");
    w.set(0, -56, 0, "weeping_vines");
    random_ticks(&mut w, 0, -56, 0, 300);
    assert_eq!(w.block(0, -57, 0).block(), super::ids::WEEPING_VINES, "the head moved down");
    assert_eq!(w.block(0, -56, 0).block(), super::ids::WEEPING_VINES_PLANT, "the old head became a body");
    // bamboo: bone meal grows 1–2 stalks on top
    w.set(3, -60, 0, "bamboo");
    assert!(bonemeal(&mut w, 3, -60, 0));
    assert_eq!(w.block(3, -59, 0).block(), super::ids::BAMBOO);
    // cocoa ages with bone meal and needs its log
    w.set(6, -60, 0, "jungle_log");
    w.set(6, -60, 1, "cocoa[facing=north]");
    assert!(bonemeal(&mut w, 6, -60, 1));
    assert_state(&w, 6, -60, 1, "cocoa[age=1,facing=north]");
    w.set(6, -60, 0, "air");
    assert_state(&w, 6, -60, 1, "air");
}

#[test]
fn sponge_absorbs_water_and_powder_hardens() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.run("fill 0 -61 0 4 -61 4 water");
    w.set(2, -60, 2, "sponge");
    assert_state(&w, 2, -60, 2, "wet_sponge");
    for x in 0..=4 {
        for z in 0..=4 {
            assert!(w.block(x, -61, z).is_air(), "water at ({x}, -61, {z}) absorbed");
        }
    }
    w.set(8, -60, 0, "red_concrete_powder");
    w.set(9, -60, 0, "water");
    assert_state(&w, 8, -60, 0, "red_concrete");
}
