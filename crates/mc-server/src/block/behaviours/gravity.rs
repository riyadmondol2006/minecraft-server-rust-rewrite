//! vanilla `FallingBlock` (sand, gravel, concrete powder, anvils, dragon egg, ...).
//!
//! Subclass specifics not ported yet (agent B): `ConcretePowderBlock` solidifying in water,
//! `AnvilBlock.falling` damage setup, `DragonEggBlock` teleport. They fall like sand.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, registry};
use super::tag;
use crate::game::ctx::Ctx;

pub struct Falling;
pub static FALLING: Falling = Falling;

/// vanilla `FallingBlock.isFree`
pub fn is_free(state: BlockState) -> bool {
    state.is_air() || tag(state, "minecraft:fire") || registry::is_instance(state.block(), "LiquidBlock") || state.is_replaceable()
}

/// vanilla `getDelayAfterPlace` (DragonEggBlock overrides with 5)
fn delay_after_place(b: Block) -> i32 {
    if registry::is_instance(b, "DragonEggBlock") { 5 } else { 2 }
}

impl BlockBehaviour for Falling {
    fn class_name(&self) -> &'static str {
        "FallingBlock"
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        ctx.schedule_tick(pos, state.block(), delay_after_place(state.block()));
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        ctx.schedule_tick(pos, state.block(), delay_after_place(state.block()));
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let below = ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z));
        if !is_free(below) || pos.y < ctx.level.dim.min_y {
            return;
        }
        crate::entity::types::falling_block::fall(ctx, pos, state);
    }
}
