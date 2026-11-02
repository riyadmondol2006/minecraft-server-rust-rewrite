//! vanilla `LeverBlock` (`FaceAttachedHorizontalDirectionalBlock`): placement on faces, survival,
//! pulling, power (`own_signal` / `direct_signal`) and neighbour updates with 26.3 orientation.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::neighbor::initial_orientation;
use super::super::shapes::{DirExt, is_face_sturdy};
use super::super::{BlockBehaviour, BlockHit, InteractionResult, PlaceContext, StateExt};
use crate::game::ctx::{Ctx, sound_source};

pub struct Lever;
pub static LEVER: Lever = Lever;

/// vanilla `FaceAttachedHorizontalDirectionalBlock.getConnectedDirection`
pub fn connected_direction(s: BlockState) -> Direction {
    match s.get("face") {
        Some("ceiling") => Direction::Down,
        Some("floor") => Direction::Up,
        _ => super::facing(s).unwrap_or(Direction::North),
    }
}

/// vanilla `FaceAttachedHorizontalDirectionalBlock.canAttach`
pub fn can_attach(ctx: &Ctx, pos: BlockPos, dir: Direction) -> bool {
    let rel = pos.relative(dir);
    is_face_sturdy(ctx.block_state(rel), rel, dir.opposite())
}

fn update_neighbours(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let front = connected_direction(state).opposite();
    let up = if front.is_horizontal() { Direction::Up } else { super::facing(state).unwrap_or(Direction::North) };
    let o = initial_orientation(ctx, Some(front), Some(up));
    ctx.update_neighbors_at_except_from_facing(pos, state.block(), None, o);
    ctx.update_neighbors_at_except_from_facing(pos.relative(front), state.block(), None, o);
}

impl BlockBehaviour for Lever {
    fn class_name(&self) -> &'static str {
        "LeverBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        for d in place.nearest_looking_directions() {
            let s = if d.axis() == crate::physics::Axis::Y {
                b.default_state()
                    .with_prop("face", if d == Direction::Up { "ceiling" } else { "floor" })
                    .with_prop("facing", place.horizontal_direction().name())
            } else {
                b.default_state().with_prop("face", "wall").with_prop("facing", d.opposite().name())
            };
            if self.can_survive(s, ctx, pos) {
                return Some(s);
            }
        }
        None
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        can_attach(ctx, pos, connected_direction(state).opposite())
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if connected_direction(state).opposite() == dir && !self.can_survive(state, ctx, pos) {
            return BlockState::AIR;
        }
        state
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _player: usize, _hit: &BlockHit) -> InteractionResult {
        // vanilla pull(state, level, pos, null)
        let s = state.with_bool("powered", !state.bool_prop("powered"));
        ctx.set_block_and_update(pos, s);
        update_neighbours(ctx, s, pos);
        let pitch = if s.bool_prop("powered") { 0.6 } else { 0.5 };
        ctx.play_block_sound(None, pos, "minecraft:block.lever.click", sound_source::BLOCKS, 0.3, pitch);
        InteractionResult::Success
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if !moved_by_piston && state.bool_prop("powered") {
            update_neighbours(ctx, state, pos);
        }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        if state.bool_prop("powered") { 15 } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if state.bool_prop("powered") && connected_direction(state) == dir { 15 } else { 0 }
    }
}
