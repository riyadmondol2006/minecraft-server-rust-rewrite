//! vanilla `DoublePlantBlock` (tall grass, large fern, tall flowers): two halves that keep each
//! other alive, placement of the upper half, drop handling when breaking either half.
//!
//! The subclasses `TallSeagrassBlock`, `SmallDripleafBlock` and `PitcherCropBlock` are bound to
//! the plain behaviour (their own rules are not ported yet).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, PlaceContext, StateExt, behaviour, block, flags};
use super::tag;
use crate::game::ctx::Ctx;

pub struct DoublePlant;
pub static DOUBLE_PLANT: DoublePlant = DoublePlant;

fn above(p: BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y + 1, p.z)
}
fn below(p: BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y - 1, p.z)
}

/// vanilla `Block.playerWillDestroy` (the `super` call of overrides).
pub fn block_player_will_destroy(ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
    super::super::player_will_destroy_default(ctx, pos, state, player)
}

/// vanilla `DoublePlantBlock.preventDropFromBottomPart`
pub fn prevent_drop_from_bottom_part(ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) {
    if state.get("half") != Some("upper") {
        return;
    }
    let bp = below(pos);
    let bs = ctx.block_state(bp);
    if bs.block() == state.block() && bs.get("half") == Some("lower") {
        let f = bs.fluid();
        let air = if f.kind == "minecraft:water" { block("minecraft:water").default_state() } else { BlockState::AIR };
        ctx.set_block(bp, air, flags::UPDATE_ALL | flags::UPDATE_SUPPRESS_DROPS);
        ctx.level_event(Some(player), 2001, bp, bs.0 as i32);
    }
}

/// vanilla `DoublePlantBlock.copyWaterloggedFrom`
fn copy_waterlogged_from(ctx: &Ctx, pos: BlockPos, s: BlockState) -> BlockState {
    if s.has_prop("waterlogged") {
        let f = ctx.block_state(pos).fluid();
        return s.with_bool("waterlogged", f.kind == "minecraft:water" && f.source);
    }
    s
}

/// vanilla `VegetationBlock.mayPlaceOn` (default: dirt tag or farmland)
fn may_place_on(s: BlockState) -> bool {
    tag(s, "minecraft:dirt") || s.block().name() == "minecraft:farmland"
}

impl BlockBehaviour for DoublePlant {
    fn class_name(&self) -> &'static str {
        "DoublePlantBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let max_y = ctx.level.dim.min_y + ctx.level.dim.height as i32 - 1;
        let up = ctx.block_state(above(pos));
        (pos.y < max_y && behaviour(up.block()).can_be_replaced(up, place)).then(|| b.default_state())
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _p: Option<usize>, _i: &crate::item::ItemStack) {
        let ap = above(pos);
        let upper = copy_waterlogged_from(ctx, ap, state.block().default_state().with_prop("half", "upper"));
        ctx.set_block_and_update(ap, upper);
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        if state.get("half") == Some("upper") {
            let bs = ctx.block_state(below(pos));
            return bs.block() == state.block() && bs.get("half") == Some("lower");
        }
        // vanilla VegetationBlock.canSurvive
        may_place_on(ctx.block_state(below(pos)))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        let half = state.get("half");
        let lower = half == Some("lower");
        if matches!(dir, Direction::Up | Direction::Down) && lower == (dir == Direction::Up) && (n.block() != state.block() || n.get("half") == half) {
            return BlockState::AIR;
        }
        if lower && dir == Direction::Down && !self.can_survive(state, ctx, pos) {
            return BlockState::AIR;
        }
        // vanilla VegetationBlock.updateShape: !canSurvive → air
        if !self.can_survive(state, ctx, pos) {
            return BlockState::AIR;
        }
        state
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        if ctx.players[player].prevents_block_drops() {
            prevent_drop_from_bottom_part(ctx, pos, state, player);
        } else {
            let tool = ctx.players[player].held_item().clone();
            super::drop_resources(ctx, state, pos, &tool);
        }
        block_player_will_destroy(ctx, pos, state, player)
    }
    /// vanilla playerDestroy passes AIR: drops already happened in `player_will_destroy`.
    fn drops(&self, state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _tool: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        super::default_drops(state)
    }
}
