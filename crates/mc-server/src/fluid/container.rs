//! vanilla `LiquidBlockContainer` / `SimpleWaterloggedBlock` / `BucketPickup` for blocks that
//! hold fluids without being one (waterlogging, kelp, seagrass, campfires, candles, ...).
//! Which blocks implement the interfaces comes from the jar (`block/vanilla.rs`).
//!
//! OWNERSHIP: agent B. Bucket *items* are agent C's; they call [`can_place_liquid`],
//! [`place_liquid`] and [`pickup_block`].

use mc_data::{Block, BlockState};
use mc_protocol::types::BlockPos;

use super::{FluidKind, FluidState};
use crate::block::ids as B;
use crate::block::props;
use crate::block::vanilla::{IF_BUCKET_PICKUP, IF_LIQUID_BLOCK_CONTAINER, IF_SIMPLE_WATERLOGGED_BLOCK, INTERFACES};
use crate::game::ctx::Ctx;

#[inline]
fn iface(b: Block) -> u8 {
    INTERFACES.get(b.0 as usize).copied().unwrap_or(0)
}

/// `block instanceof LiquidBlockContainer`
#[inline]
pub fn is_liquid_block_container(b: Block) -> bool {
    iface(b) & IF_LIQUID_BLOCK_CONTAINER != 0
}

/// `block instanceof SimpleWaterloggedBlock`
#[inline]
pub fn is_simple_waterlogged(b: Block) -> bool {
    iface(b) & IF_SIMPLE_WATERLOGGED_BLOCK != 0
}

/// `block instanceof BucketPickup`
#[inline]
pub fn is_bucket_pickup(b: Block) -> bool {
    iface(b) & IF_BUCKET_PICKUP != 0
}

/// Who uses a bucket (vanilla `LivingEntity user`): only the creative check of
/// `BarrierBlock.canPlaceLiquid` needs it.
#[derive(Clone, Copy, Debug)]
pub struct LiquidUser {
    pub creative_player: bool,
}

fn no_liquid_container(b: Block) -> bool {
    b == B::KELP || b == B::KELP_PLANT || b == B::SEAGRASS || b == B::TALL_SEAGRASS
}

/// vanilla `LiquidBlockContainer.canPlaceLiquid(user, level, pos, state, fluid)`
pub fn can_place_liquid(_ctx: &Ctx, user: Option<LiquidUser>, _pos: BlockPos, state: BlockState, fluid: FluidKind) -> bool {
    let b = state.block();
    if !is_liquid_block_container(b) {
        return false;
    }
    if no_liquid_container(b) {
        return false;
    }
    if b == B::BARRIER && !user.is_some_and(|u| u.creative_player) {
        return false;
    }
    if crate::block::registry::is_instance(b, "SlabBlock") && props::TYPE.str(state) == Some("double") {
        return false;
    }
    // SimpleWaterloggedBlock default
    fluid == FluidKind::Water
}

/// vanilla `LiquidBlockContainer.placeLiquid(level, pos, state, fluidState)`
pub fn place_liquid(ctx: &mut Ctx, pos: BlockPos, state: BlockState, fluid: FluidState) -> bool {
    let b = state.block();
    if !is_liquid_block_container(b) || no_liquid_container(b) {
        return false;
    }
    let reg = |c: &str| crate::block::registry::is_instance(b, c);
    if reg("SlabBlock") && props::TYPE.str(state) == Some("double") {
        return false;
    }
    let waterlogged = props::WATERLOGGED.bool(state);
    if waterlogged || fluid.kind != FluidKind::Water {
        return false;
    }
    if reg("CampfireBlock") {
        // vanilla CampfireBlock.placeLiquid
        if props::LIT.bool(state) {
            ctx.play_block_sound(None, pos, "minecraft:block.fire.extinguish", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
            crate::block::behaviours::campfire::douse(ctx, pos, state);
        }
        let s = props::LIT.with_bool(props::WATERLOGGED.with_bool(state, true), false);
        ctx.set_block(pos, s, crate::block::flags::UPDATE_ALL);
        let delay = fluid.kind.tick_delay(ctx);
        ctx.schedule_fluid_tick(pos, fluid.kind.tick_type(), delay);
        return true;
    }
    if reg("CandleBlock") {
        // vanilla CandleBlock.placeLiquid
        let new = props::WATERLOGGED.with_bool(state, true);
        if props::LIT.bool(state) {
            crate::block::behaviours::candle::extinguish(ctx, new, pos);
        } else {
            ctx.set_block_and_update(pos, new);
        }
        let delay = fluid.kind.tick_delay(ctx);
        ctx.schedule_fluid_tick(pos, fluid.kind.tick_type(), delay);
        return true;
    }
    // SimpleWaterloggedBlock.placeLiquid (DriedGhastBlock adds a sound)
    ctx.set_block_and_update(pos, props::WATERLOGGED.with_bool(state, true));
    let delay = fluid.kind.tick_delay(ctx);
    ctx.schedule_fluid_tick(pos, fluid.kind.tick_type(), delay);
    if b == B::DRIED_GHAST {
        ctx.play_block_sound(None, pos, "minecraft:block.dried_ghast.place_in_water", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
    }
    true
}

/// vanilla `BucketPickup.pickupBlock` → the filled bucket item name (`None` = nothing picked up).
pub fn pickup_block(ctx: &mut Ctx, pos: BlockPos, state: BlockState) -> Option<&'static str> {
    let b = state.block();
    if b == B::WATER || b == B::LAVA {
        // LiquidBlock.pickupBlock: sources only
        if props::LEVEL.int(state) == 0 {
            ctx.set_block(pos, BlockState::AIR, crate::block::flags::UPDATE_ALL_IMMEDIATE);
            return Some(if b == B::WATER { "minecraft:water_bucket" } else { "minecraft:lava_bucket" });
        }
        return None;
    }
    if b == B::BUBBLE_COLUMN {
        ctx.set_block(pos, BlockState::AIR, crate::block::flags::UPDATE_ALL_IMMEDIATE);
        return Some("minecraft:water_bucket");
    }
    if is_simple_waterlogged(b) && props::WATERLOGGED.bool(state) {
        ctx.set_block_and_update(pos, props::WATERLOGGED.with_bool(state, false));
        let now = ctx.block_state(pos);
        if !crate::block::behaviour(now.block()).can_survive(now, ctx, pos) {
            ctx.destroy_block(pos, true, None, crate::block::flags::UPDATE_LIMIT);
        }
        return Some("minecraft:water_bucket");
    }
    if is_bucket_pickup(b) && b == B::POWDER_SNOW {
        // PowderSnowBlock.pickupBlock
        ctx.set_block(pos, BlockState::AIR, crate::block::flags::UPDATE_ALL_IMMEDIATE);
        return Some("minecraft:powder_snow_bucket");
    }
    None
}
