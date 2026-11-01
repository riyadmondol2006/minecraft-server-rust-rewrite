//! vanilla `ChangeOverTimeBlock` / `WeatheringCopper` (copper oxidation by random ticks), for
//! every block implementing `WeatheringCopper` (full blocks, stairs, slabs, doors, trapdoors,
//! bulbs, grates, bars, chains, lanterns, lightning rods, chests, golem statues).
//!
//! OWNERSHIP: agent B. Waxing / scraping with items is agent C's (`vanilla::WAXABLES`).

use mc_data::{Block, BlockState};
use mc_protocol::types::BlockPos;

use crate::block::vanilla::{IF_WEATHERING_COPPER, INTERFACES, WEATHERING};
use crate::game::ctx::Ctx;

/// `block instanceof WeatheringCopper`
#[inline]
pub fn is_weathering(b: Block) -> bool {
    INTERFACES.get(b.0 as usize).is_some_and(|i| i & IF_WEATHERING_COPPER != 0)
}

/// vanilla `WeatheringCopper.WeatherState` ordinal of a weathering block (from its name: the
/// jar's NEXT_BY_BLOCK chains go unaffected → exposed → weathered → oxidized).
pub fn age(b: Block) -> i32 {
    let n = b.name();
    if n.contains("oxidized") {
        3
    } else if n.contains("weathered") {
        2
    } else if n.contains("exposed") {
        1
    } else {
        0
    }
}

/// vanilla `WeatheringCopper.getNext(block)`
pub fn next(b: Block) -> Option<Block> {
    WEATHERING.iter().find(|e| e.0 == b.0).map(|e| Block(e.1))
}

/// vanilla `BlockState.withPropertiesOf(other)` (properties both blocks have are copied)
pub fn with_properties_of(target: Block, src: BlockState) -> BlockState {
    let mut s = target.default_state();
    for (k, v) in src.properties() {
        if let Some(n) = s.with(k, v) {
            s = n;
        }
    }
    s
}

/// vanilla `ChangeOverTimeBlock.getNextState`
fn next_state(ctx: &mut Ctx, state: BlockState, pos: BlockPos) -> Option<BlockState> {
    let own = age(state.block());
    let (mut same, mut older) = (0, 0);
    for dx in -4i32..=4 {
        for dy in -4i32..=4 {
            for dz in -4i32..=4 {
                if dx.abs() + dy.abs() + dz.abs() > 4 || (dx == 0 && dy == 0 && dz == 0) {
                    continue;
                }
                let s = ctx.block_state(BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz));
                if !is_weathering(s.block()) {
                    continue;
                }
                let a = age(s.block());
                if a < own {
                    return None;
                }
                if a > own {
                    older += 1;
                } else {
                    same += 1;
                }
            }
        }
    }
    let chance = (older + 1) as f32 / (older + same + 1) as f32;
    let modifier = if own == 0 { 0.75f32 } else { 1.0 };
    let actual = chance * chance * modifier;
    if ctx.level.random.next_float() < actual {
        return next(state.block()).map(|n| with_properties_of(n, state));
    }
    None
}

/// vanilla `ChangeOverTimeBlock.changeOverTime`
pub fn change_over_time(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if ctx.level.random.next_float() < 0.05688889 {
        if let Some(n) = next_state(ctx, state, pos) {
            ctx.set_block_and_update(pos, n);
        }
    }
}

/// The random tick of a `WeatheringCopper` block (class-specific guards of doors and chests).
pub fn random_tick(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let b = state.block();
    if crate::block::registry::is_instance(b, "DoorBlock") {
        // WeatheringCopperDoorBlock: lower half only
        if state.get("half") == Some("lower") {
            change_over_time(ctx, state, pos);
        }
        return;
    }
    if crate::block::registry::is_instance(b, "ChestBlock") {
        // WeatheringCopperChestBlock: not the right half, only while nobody has it open
        if state.get("type") == Some("right") {
            return;
        }
        let closed = ctx
            .level
            .block_entity(pos)
            .and_then(|be| be.logic_as::<crate::block_entity::chest::ChestBlockEntity>())
            .is_some_and(|c| c.open_count <= 0);
        if closed {
            change_over_time(ctx, state, pos);
        }
        return;
    }
    change_over_time(ctx, state, pos);
}
