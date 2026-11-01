//! vanilla `ObserverBlock` (2-tick pulse on a shape update in front).
//!
//! OWNERSHIP: agent B.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::ids as B;
use crate::block::props;
use crate::block::{BlockBehaviour, PlaceContext, flags};
use crate::game::ctx::Ctx;

pub struct Observer;
pub static OBSERVER: Observer = Observer;

#[inline]
fn facing(s: BlockState) -> Direction {
    props::FACING.dir(s).unwrap_or(Direction::South)
}

/// vanilla `ObserverBlock.updateNeighborsInFront`
fn update_neighbors_in_front(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let dir = facing(state);
    let opp = pos.relative(dir.opposite());
    let o = crate::block::neighbor::initial_orientation(ctx, Some(dir.opposite()), None);
    ctx.neighbor_changed(opp, B::OBSERVER, o);
    ctx.update_neighbors_at_except_from_facing(opp, B::OBSERVER, Some(dir), o);
}

impl BlockBehaviour for Observer {
    fn class_name(&self) -> &'static str {
        "ObserverBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        // vanilla: getNearestLookingDirection().getOpposite().getOpposite()
        Some(props::FACING.with_dir(block.default_state(), place.nearest_looking_direction()))
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if props::POWERED.bool(state) {
            ctx.set_block(pos, props::POWERED.with_bool(state, false), flags::UPDATE_CLIENTS);
        } else {
            ctx.set_block(pos, props::POWERED.with_bool(state, true), flags::UPDATE_CLIENTS);
            ctx.schedule_tick(pos, B::OBSERVER, 2);
        }
        update_neighbors_in_front(ctx, pos, state);
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        // vanilla startSignal
        if facing(state) == dir && !props::POWERED.bool(state) && !ctx.has_scheduled_tick(pos, B::OBSERVER) {
            ctx.schedule_tick(pos, B::OBSERVER, 2);
        }
        state
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn should_redstone_wire_connect_to(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Option<Direction>) -> bool {
        dir == Some(facing(state))
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        if props::POWERED.bool(state) { 15 } else { 0 }
    }
    fn signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        if facing(state) == dir { self.own_signal(state, ctx, pos) } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        self.signal(state, ctx, pos, dir)
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if state.block() != old.block() && props::POWERED.bool(state) && !ctx.has_scheduled_tick(pos, B::OBSERVER) {
            let new = props::POWERED.with_bool(state, false);
            ctx.set_block(pos, new, flags::UPDATE_CLIENTS | flags::UPDATE_KNOWN_SHAPE);
            update_neighbors_in_front(ctx, pos, new);
        }
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        if props::POWERED.bool(state) && ctx.has_scheduled_tick(pos, B::OBSERVER) {
            update_neighbors_in_front(ctx, pos, props::POWERED.with_bool(state, false));
        }
    }
}
