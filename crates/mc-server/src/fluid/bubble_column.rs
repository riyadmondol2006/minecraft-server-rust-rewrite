//! vanilla `BubbleColumnBlock` (column building over soul sand / magma, water ticks). Entity
//! effects (`onAboveBubbleColumn` / `onInsideBubbleColumn`) are agent A's.
//!
//! OWNERSHIP: agent B.

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use super::{FluidKind, fluid_state};
use crate::block::PosExt;
use crate::block::ids as B;
use crate::block::props;
use crate::block::tags::keys;
use crate::block::{BlockBehaviour, flags};
use crate::game::ctx::Ctx;

pub struct BubbleColumn;
pub static BUBBLE_COLUMN: BubbleColumn = BubbleColumn;

/// vanilla `BubbleColumnBlock.canOccupy` (`#bubble_column_can_occupy` = water source in a
/// `LiquidBlock`, full)
pub fn can_occupy(s: BlockState) -> bool {
    if s.block() == B::BUBBLE_COLUMN {
        return true;
    }
    let f = fluid_state(s);
    f.kind == FluidKind::Water && crate::block::registry::is_instance(s.block(), "LiquidBlock") && f.is_source() && f.amount() >= 8
}

/// vanilla `BubbleColumnBlock.getColumnState`
fn column_state(below: BlockState, occupy: BlockState) -> BlockState {
    if below.block() == B::BUBBLE_COLUMN {
        return below;
    }
    let col = B::BUBBLE_COLUMN.default_state();
    if keys::ENABLES_BUBBLE_COLUMN_PUSH_UP.state(below) {
        return props::DRAG.with_bool(col, false);
    }
    if keys::ENABLES_BUBBLE_COLUMN_DRAG_DOWN.state(below) {
        return props::DRAG.with_bool(col, true);
    }
    if occupy.block() == B::BUBBLE_COLUMN {
        return B::WATER.default_state();
    }
    occupy
}

/// vanilla `BubbleColumnBlock.updateColumn(bubbleColumn, level, occupyAt, belowState)`
pub fn update_column(ctx: &mut Ctx, occupy_at: BlockPos, below: BlockState) {
    let occupy = ctx.block_state(occupy_at);
    update_column_with(ctx, occupy_at, occupy, below);
}

/// vanilla `BubbleColumnBlock.updateColumn(…, occupyState, belowState)`
pub fn update_column_with(ctx: &mut Ctx, occupy_at: BlockPos, occupy: BlockState, below: BlockState) {
    if !can_occupy(occupy) {
        return;
    }
    let col = column_state(below, occupy);
    ctx.set_block(occupy_at, col, flags::UPDATE_CLIENTS);
    let mut pos = occupy_at.above();
    while can_occupy(ctx.block_state(pos)) && ctx.set_block(pos, col, flags::UPDATE_CLIENTS) {
        pos = pos.above();
    }
}

impl BlockBehaviour for BubbleColumn {
    fn class_name(&self) -> &'static str {
        "BubbleColumnBlock"
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let below = ctx.block_state(pos.below());
        update_column_with(ctx, pos, state, below);
    }
    fn update_shape(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        dir: Direction,
        _np: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        let delay = FluidKind::Water.tick_delay(ctx);
        ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), delay);
        if !self.can_survive(state, ctx, pos)
            || dir == Direction::Down
            || (dir == Direction::Up && neighbor.block() != B::BUBBLE_COLUMN && can_occupy(neighbor))
        {
            ctx.schedule_tick(pos, B::BUBBLE_COLUMN, 5);
        }
        state
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let below = ctx.block_state(pos.below());
        below.block() == B::BUBBLE_COLUMN
            || keys::ENABLES_BUBBLE_COLUMN_PUSH_UP.state(below)
            || keys::ENABLES_BUBBLE_COLUMN_DRAG_DOWN.state(below)
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
}
