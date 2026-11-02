//! vanilla `FallingBlock` (sand, gravel, concrete powder, anvils, dragon egg, ...).
//!
//! `ConcretePowderBlock` solidifies next to water (placement, shape updates, landing through
//! [`on_land`]). Subclass specifics not ported yet: `AnvilBlock` landing sounds / damage setup,
//! `DragonEggBlock` teleport (they fall like sand).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, PlaceContext, registry, shapes, vanilla};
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

pub struct ConcretePowder;
pub static CONCRETE_POWDER: ConcretePowder = ConcretePowder;

/// `ConcretePowderBlock.concrete`
fn concrete_of(b: Block) -> Option<Block> {
    vanilla::CONCRETE.iter().find(|(powder, _)| *powder == b.0).map(|(_, c)| Block(*c))
}

/// `ConcretePowderBlock.canSolidify`: water fluid
fn can_solidify(s: BlockState) -> bool {
    crate::fluid::fluid_state(s).is_water()
}

/// vanilla `ConcretePowderBlock.touchesLiquid` (with its `testPos` reuse: the state read before
/// each direction is the previous neighbour; the face check uses `pos`)
fn touches_liquid(ctx: &Ctx, pos: BlockPos) -> bool {
    let mut test = pos;
    for d in Direction::ALL {
        let prev = ctx.block_state(test);
        if d != Direction::Down || can_solidify(prev) {
            test = pos.relative(d);
            let s = ctx.block_state(test);
            if can_solidify(s) && !shapes::is_face_sturdy(s, pos, d.opposite()) {
                return true;
            }
        }
    }
    false
}

fn should_solidify(ctx: &Ctx, pos: BlockPos, replaced: BlockState) -> bool {
    can_solidify(replaced) || touches_liquid(ctx, pos)
}

/// vanilla `Fallable.onLand` of the landed block (called by the falling block entity after it
/// placed `state` at `pos` over `replaced`): concrete powder solidifies.
pub fn on_land(ctx: &mut Ctx, pos: BlockPos, state: BlockState, replaced: BlockState) {
    if let Some(c) = concrete_of(state.block())
        && should_solidify(ctx, pos, replaced)
    {
        ctx.set_block_and_update(pos, c.default_state());
    }
}

impl BlockBehaviour for ConcretePowder {
    fn class_name(&self) -> &'static str {
        "ConcretePowderBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        if should_solidify(ctx, pos, ctx.block_state(pos))
            && let Some(c) = concrete_of(b)
        {
            return Some(c.default_state());
        }
        Some(b.default_state())
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, moved: bool) {
        FALLING.on_place(state, ctx, pos, old, moved);
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, np: BlockPos, n: BlockState) -> BlockState {
        if touches_liquid(ctx, pos)
            && let Some(c) = concrete_of(state.block())
        {
            return c.default_state();
        }
        FALLING.update_shape(state, ctx, pos, dir, np, n)
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        FALLING.tick(state, ctx, pos);
    }
}
