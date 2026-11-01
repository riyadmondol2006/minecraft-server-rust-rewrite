//! vanilla cauldrons (`AbstractCauldronBlock`, `CauldronBlock`, `LayeredCauldronBlock`,
//! `LavaCauldronBlock`): precipitation filling and dripstone filling.
//!
//! OWNERSHIP: agent B (item interactions — buckets, bottles, dyed items — are agent C's
//! `CauldronInteraction`s).

use mc_data::BlockState;
use mc_protocol::types::BlockPos;

use crate::block::ids as B;
use crate::block::props;
use crate::block::weather::Precipitation;
use crate::game::ctx::Ctx;

/// vanilla `CauldronBlock.shouldHandlePrecipitation` (rain: 1/20 chance, snow: 1/7)
fn should_handle_precipitation(ctx: &mut Ctx, p: Precipitation) -> bool {
    match p {
        Precipitation::Rain => ctx.level.random.next_float() < 0.05,
        Precipitation::Snow => ctx.level.random.next_float() < 0.1,
        Precipitation::None => false,
    }
}

/// vanilla `Block.handlePrecipitation` for the blocks that override it (`CauldronBlock`,
/// `LayeredCauldronBlock`); others do nothing.
pub fn handle_precipitation(ctx: &mut Ctx, state: BlockState, pos: BlockPos, p: Precipitation) {
    let b = state.block();
    if b == B::CAULDRON {
        // vanilla CauldronBlock.handlePrecipitation
        if !should_handle_precipitation(ctx, p) {
            return;
        }
        match p {
            Precipitation::Rain => {
                ctx.set_block_and_update(pos, B::WATER_CAULDRON.default_state());
                ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, None);
            }
            Precipitation::Snow => {
                ctx.set_block_and_update(pos, B::POWDER_SNOW_CAULDRON.default_state());
                ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, None);
            }
            Precipitation::None => {}
        }
    } else if b == B::POWDER_SNOW_CAULDRON || b == B::WATER_CAULDRON {
        // vanilla LayeredCauldronBlock.handlePrecipitation (precipitationType: water RAIN,
        // powder snow SNOW); the random draw happens first
        let wants = if b == B::WATER_CAULDRON { Precipitation::Rain } else { Precipitation::Snow };
        if !should_handle_precipitation(ctx, p) || props::LEVEL.int(state) == 3 || p != wants {
            return;
        }
        let new = props::LEVEL.with_int(state, props::LEVEL.int(state) + 1);
        ctx.set_block_and_update(pos, new);
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, None);
    }
}

/// vanilla `AbstractCauldronBlock` (+ `LayeredCauldronBlock`, `LavaCauldronBlock`): comparator
/// output. Item interactions (`CauldronInteraction`) are agent C's.
pub struct Cauldron;
pub static CAULDRON: Cauldron = Cauldron;

impl crate::block::BlockBehaviour for Cauldron {
    fn class_name(&self) -> &'static str {
        "AbstractCauldronBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &crate::block::PlaceContext, block: mc_data::Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, _dir: mc_protocol::types::Direction) -> i32 {
        let b = state.block();
        if b == B::LAVA_CAULDRON {
            3
        } else if b == B::WATER_CAULDRON || b == B::POWDER_SNOW_CAULDRON {
            props::LEVEL.int(state)
        } else {
            0
        }
    }
}
