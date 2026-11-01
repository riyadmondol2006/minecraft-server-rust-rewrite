//! vanilla `CampfireBlock` helpers (`douse`).
//!
//! OWNERSHIP: agent B.

use mc_data::BlockState;
use mc_protocol::types::BlockPos;

use crate::game::ctx::Ctx;

/// vanilla `CampfireBlock.douse(source, level, pos, state)` (particles are client-side).
pub fn douse(ctx: &mut Ctx, pos: BlockPos, _state: BlockState) {
    ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, None);
}
