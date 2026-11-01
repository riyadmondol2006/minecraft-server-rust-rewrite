//! vanilla `AbstractCandleBlock` / `CandleBlock` / `CandleCakeBlock` helpers.
//!
//! OWNERSHIP: agent B.

use mc_data::BlockState;
use mc_protocol::types::BlockPos;

use crate::block::props;
use crate::game::ctx::{Ctx, sound_source};

/// vanilla `AbstractCandleBlock.extinguish(player, state, level, pos)` (smoke particles are
/// client-side).
pub fn extinguish(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    ctx.set_block(pos, props::LIT.with_bool(state, false), crate::block::flags::UPDATE_ALL_IMMEDIATE);
    ctx.play_block_sound(None, pos, "minecraft:block.candle.extinguish", sound_source::BLOCKS, 1.0, 1.0);
    ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, None);
}
