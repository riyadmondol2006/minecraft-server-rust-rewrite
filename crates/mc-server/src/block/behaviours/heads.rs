//! vanilla banners and heads, block side: `BannerBlock` / `WallBannerBlock` (rotation from the
//! placer's yaw, survival on solid blocks) and `SkullBlock` / `WallSkullBlock` /
//! `AbstractSkullBlock` (rotation / facing, `powered` from redstone for note blocks).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, Orientation, PlaceContext, PosExt, behaviour, flags, props};
use super::sign::rotation_segment;
use crate::game::ctx::Ctx;

pub struct Banner;
pub static BANNER: Banner = Banner;
pub struct WallBanner;
pub static WALL_BANNER: WallBanner = WallBanner;
pub struct Skull;
pub static SKULL: Skull = Skull;
pub struct WallSkull;
pub static WALL_SKULL: WallSkull = WallSkull;

impl BlockBehaviour for Banner {
    fn class_name(&self) -> &'static str {
        "BannerBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        Some(props::ROTATION.with_int(b.default_state(), rotation_segment(place.rotation() + 180.0)))
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        ctx.block_state(pos.below()).physical().solid
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if dir == Direction::Down && !ctx.block_state(pos.below()).physical().solid {
            return BlockState::AIR;
        }
        state
    }
}

fn wall_banner_can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    props::FACING.dir(state).is_some_and(|f| ctx.block_state(pos.relative(f.opposite())).physical().solid)
}

impl BlockBehaviour for WallBanner {
    fn class_name(&self) -> &'static str {
        "WallBannerBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let mut s = b.default_state();
        for d in place.nearest_looking_directions() {
            if matches!(d, Direction::Up | Direction::Down) {
                continue;
            }
            s = props::FACING.with_dir(s, d.opposite());
            if wall_banner_can_survive(ctx, s, pos) {
                return Some(s);
            }
        }
        None
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        wall_banner_can_survive(ctx, state, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if props::FACING.dir(state).map(|f| f.opposite()) == Some(dir) && !wall_banner_can_survive(ctx, state, pos) {
            return BlockState::AIR;
        }
        state
    }
}

/// `AbstractSkullBlock.getStateForPlacement`: powered from the neighbours' signal
fn skull_base(ctx: &Ctx, b: Block, pos: BlockPos) -> BlockState {
    props::POWERED.with_bool(b.default_state(), ctx.has_neighbor_signal(pos))
}

/// `AbstractSkullBlock.neighborChanged`
fn skull_neighbor_changed(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let signal = ctx.has_neighbor_signal(pos);
    if signal != props::POWERED.bool(state) {
        ctx.set_block(pos, props::POWERED.with_bool(state, signal), flags::UPDATE_CLIENTS);
    }
}

impl BlockBehaviour for Skull {
    fn class_name(&self) -> &'static str {
        "SkullBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let s = skull_base(ctx, b, place.clicked_pos());
        Some(props::ROTATION.with_int(s, rotation_segment(place.rotation())))
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        skull_neighbor_changed(ctx, state, pos);
    }
}

impl BlockBehaviour for WallSkull {
    fn class_name(&self) -> &'static str {
        "WallSkullBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let mut s = skull_base(ctx, b, pos);
        for d in place.nearest_looking_directions() {
            if matches!(d, Direction::Up | Direction::Down) {
                continue;
            }
            s = props::FACING.with_dir(s, d.opposite());
            let behind = ctx.block_state(pos.relative(d));
            if !behaviour(behind.block()).can_be_replaced(behind, place) {
                return Some(s);
            }
        }
        None
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        skull_neighbor_changed(ctx, state, pos);
    }
}
