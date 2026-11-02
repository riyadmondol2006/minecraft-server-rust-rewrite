//! vanilla `BonusChestFeature` (world option "bonus chest": placed at the world spawn by
//! `MinecraftServer.setInitialSpawn` with the level's random) behind a small level trait, so the
//! server can run it on its FULL chunks; the decoration region implements it too (data packs may
//! reference `minecraft:bonus_chest` from biome decoration).

use mc_data::{Block, BlockState};

use super::blocks::{self, Dir, Support};
use crate::proto::Hm;
use crate::random::Rng;
use crate::region::WorldGenRegion;

/// vanilla `BuiltInLootTables.SPAWN_BONUS_CHEST`.
pub const SPAWN_BONUS_CHEST: &str = "minecraft:chests/spawn_bonus_chest";

/// World access needed by [`place_bonus_chest`] (vanilla `WorldGenLevel`).
pub trait BonusChestLevel {
    /// vanilla `getHeightmapPos(type, pos).getY()` (first free y).
    fn height(&mut self, hm: Hm, x: i32, z: i32) -> i32;
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState;
    /// vanilla `setBlock(pos, state, flags)` (creating the block entity of the state).
    fn set_block(&mut self, x: i32, y: i32, z: i32, s: BlockState, flags: i32) -> bool;
    /// vanilla `RandomizableContainer.setBlockEntityLootTable`: `true` when a randomizable
    /// container block entity exists at the position (it then gets `table` and `seed`).
    fn set_loot_table(&mut self, x: i32, y: i32, z: i32, table: &str, seed: i64) -> bool;
    /// Whether a randomizable container block entity exists there (decides the `nextLong` draw).
    fn has_container(&mut self, x: i32, y: i32, z: i32) -> bool;
}

/// vanilla `BonusChestFeature.place`.
pub fn place_bonus_chest(level: &mut dyn BonusChestLevel, rnd: &mut dyn Rng, origin: (i32, i32, i32)) -> bool {
    let (cx, cz) = (origin.0 >> 4, origin.2 >> 4);
    let mut xs: Vec<i32> = (cx * 16..=cx * 16 + 15).collect();
    let mut zs: Vec<i32> = (cz * 16..=cz * 16 + 15).collect();
    // Util.toShuffledList (x list first, then z list)
    crate::structure::rand::shuffle(&mut xs, rnd);
    crate::structure::rand::shuffle(&mut zs, rnd);
    let chest = Block::from_name("minecraft:chest").map(|b| b.default_state()).unwrap_or(BlockState::AIR);
    let torch = Block::from_name("minecraft:torch").map(|b| b.default_state()).unwrap_or(BlockState::AIR);
    for &x in &xs {
        for &z in &zs {
            let y = level.height(Hm::MotionBlockingNoLeaves, x, z);
            let here = level.block(x, y, z);
            if here.is_air() || here.collision_shapes().is_empty() {
                level.set_block(x, y, z, chest, 2);
                if level.has_container(x, y, z) {
                    let seed = rnd.next_long();
                    level.set_loot_table(x, y, z, SPAWN_BONUS_CHEST, seed);
                }
                for d in Dir::HORIZONTAL {
                    let (dx, _, dz) = d.step();
                    let (tx, tz) = (x + dx, z + dz);
                    // TorchBlock.canSurvive: canSupportCenter(below, UP)
                    if blocks::is_face_sturdy(level.block(tx, y - 1, tz), Dir::Up, Support::Center) {
                        level.set_block(tx, y, tz, torch, 2);
                    }
                }
                return true;
            }
        }
    }
    false
}

impl BonusChestLevel for WorldGenRegion<'_> {
    fn height(&mut self, hm: Hm, x: i32, z: i32) -> i32 {
        WorldGenRegion::height(self, hm, x, z)
    }
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        WorldGenRegion::block(self, x, y, z)
    }
    fn set_block(&mut self, x: i32, y: i32, z: i32, s: BlockState, flags: i32) -> bool {
        WorldGenRegion::set_block(self, x, y, z, s, flags)
    }
    fn set_loot_table(&mut self, x: i32, y: i32, z: i32, table: &str, seed: i64) -> bool {
        match self.block_entity_mut(x, y, z) {
            Some(be) => {
                be.loot_table = Some(table.to_string());
                be.loot_table_seed = seed;
                true
            }
            None => false,
        }
    }
    fn has_container(&mut self, x: i32, y: i32, z: i32) -> bool {
        // the chest just placed: WorldGenRegion.getBlockEntity promotes the placeholder
        self.block_entity_mut(x, y, z).is_some_and(|be| be.id == Some("minecraft:chest"))
    }
}

/// The `minecraft:bonus_chest` feature type.
pub struct BonusChest;

impl super::FeatureImpl for BonusChest {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        place_bonus_chest(r, rnd, o)
    }
}
