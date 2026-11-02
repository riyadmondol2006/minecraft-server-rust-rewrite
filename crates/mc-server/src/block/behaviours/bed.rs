//! vanilla `AbstractBedBlock` / `BedBlock`, block side: placement of both halves (foot by the
//! item, head in `setPlacedBy`), each half breaking without the other, `occupied` mirrored
//! between the halves, creative breaking of the foot removing the head without drops.
//!
//! Not implemented: sleeping and the `minecraft:gameplay/bed_rule` environment attribute
//! (beds exploding in the Nether / End) — agent A's player sleeping; using a bed is logged once.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, BlockHit, InteractionResult, PlaceContext, behaviour, flags, props};
use crate::game::ctx::Ctx;

pub struct Bed;
pub static BED: Bed = Bed;

fn is_head(s: BlockState) -> bool {
    props::PART.str(s) == Some("head")
}

/// `AbstractBedBlock.getNeighbourDirection(part, facing)`
fn neighbour_direction(s: BlockState) -> Option<Direction> {
    let f = props::FACING.dir(s)?;
    Some(if is_head(s) { f.opposite() } else { f })
}

impl BlockBehaviour for Bed {
    fn class_name(&self) -> &'static str {
        "AbstractBedBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let facing = place.horizontal_direction();
        let rel = place.clicked_pos().relative(facing);
        let other = ctx.block_state(rel);
        let in_border = ctx.level.border.is_within_bounds(rel.x as f64, rel.z as f64, 0.0);
        (behaviour(other.block()).can_be_replaced(other, place) && in_border).then(|| props::FACING.with_dir(b.default_state(), facing))
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _p: Option<usize>, _i: &crate::item::ItemStack) {
        if let Some(f) = props::FACING.dir(state) {
            ctx.set_block_and_update(pos.relative(f), props::PART.with_str(state, "head"));
        }
    }
    fn update_shape(&self, state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        if Some(dir) == neighbour_direction(state) {
            if n.block() == state.block() && is_head(n) != is_head(state) {
                return props::OCCUPIED.with_bool(state, props::OCCUPIED.bool(n));
            }
            return BlockState::AIR;
        }
        state
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        if ctx.players[player].prevents_block_drops()
            && !is_head(state)
            && let Some(d) = neighbour_direction(state)
        {
            let head_pos = pos.relative(d);
            let head = ctx.block_state(head_pos);
            if head.block() == state.block() && is_head(head) {
                ctx.set_block(head_pos, BlockState::AIR, flags::UPDATE_ALL | flags::UPDATE_SUPPRESS_DROPS);
                ctx.level_event(Some(player), 2001, head_pos, head.0 as i32);
            }
        }
        super::super::player_will_destroy_default(ctx, pos, state, player)
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _player: usize, _hit: &BlockHit) -> InteractionResult {
        let Some(d) = neighbour_direction(state) else { return InteractionResult::Consume };
        let other = ctx.block_state(pos.relative(d));
        if other.block() != state.block() || is_head(other) == is_head(state) {
            return InteractionResult::Consume;
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("unimplemented: sleeping in beds / bed_rule (agent A's player sleeping)"));
        InteractionResult::SuccessServer
    }
}
