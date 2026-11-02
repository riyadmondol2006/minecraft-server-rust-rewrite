//! vanilla `LeavesBlock` (+ `MangroveLeavesBlock` bone meal): `distance` to the nearest log
//! (`#prevents_nearby_leaf_decay`) kept up to date through scheduled ticks, decay of
//! non-persistent leaves at distance 7 on random ticks, waterlogging.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::bonemeal::Source;
use super::super::tags::keys;
use super::super::{BlockBehaviour, PlaceContext, PosExt, flags, ids as B, props};
use crate::fluid::FluidKind;
use crate::game::ctx::Ctx;

pub struct Leaves;
pub static LEAVES: Leaves = Leaves;

/// `state.hasProperty(LeavesBlock.DISTANCE)` (the 1–7 property; scaffolding's 0–7 `distance`
/// is a different property)
fn has_leaf_distance(s: BlockState) -> bool {
    props::DISTANCE.has(s) && props::DISTANCE.len(s.block()) == 7
}

/// vanilla `LeavesBlock.getOptionalDistanceAt` (7 when absent)
pub fn distance_at(s: BlockState) -> i32 {
    if keys::PREVENTS_NEARBY_LEAF_DECAY.state(s) {
        return 0;
    }
    if has_leaf_distance(s) {
        return props::DISTANCE.int(s);
    }
    7
}

/// vanilla `LeavesBlock.updateDistance` (`Direction.values()` order, stops at 1)
fn update_distance(ctx: &Ctx, state: BlockState, pos: BlockPos) -> BlockState {
    let mut d = 7;
    for dir in Direction::ALL {
        d = d.min(distance_at(ctx.block_state(pos.relative(dir))) + 1);
        if d == 1 {
            break;
        }
    }
    props::DISTANCE.with_int(state, d)
}

impl BlockBehaviour for Leaves {
    fn class_name(&self) -> &'static str {
        "LeavesBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let s = props::PERSISTENT.with_bool(b.default_state(), true);
        let s = props::WATERLOGGED.with_bool(s, ctx.fluid_state(pos).kind == FluidKind::Water);
        Some(update_distance(ctx, s, pos))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        if props::WATERLOGGED.bool(state) {
            ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
        }
        let from_neighbour = distance_at(n) + 1;
        if from_neighbour != 1 || props::DISTANCE.int(state) != from_neighbour {
            ctx.schedule_tick(pos, state.block(), 1);
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let s = update_distance(ctx, state, pos);
        ctx.set_block_and_update(pos, s);
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        // decaying: not persistent and distance 7
        if !props::PERSISTENT.bool(state) && props::DISTANCE.int(state) == 7 {
            super::drop_resources(ctx, state, pos, &crate::item::ItemStack::EMPTY);
            ctx.remove_block(pos, false);
        }
    }
    fn is_valid_bonemeal_target(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) -> bool {
        // MangroveLeavesBlock
        state.block() == B::MANGROVE_LEAVES && ctx.block_state(pos.below()).is_air()
    }
    fn is_bonemeal_success(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        true
    }
    fn perform_bonemeal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        if state.block() == B::MANGROVE_LEAVES {
            // MangrovePropaguleBlock.createNewHangingPropagule()
            let p = props::HANGING.with_bool(B::MANGROVE_PROPAGULE.default_state(), true);
            ctx.set_block(pos.below(), props::AGE.with_int(p, 0), flags::UPDATE_CLIENTS);
        }
    }
}
