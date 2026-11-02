//! vanilla `LiquidBlock` (the water and lava blocks).
//!
//! OWNERSHIP: agent B.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::{Family, FluidKind, LEVEL_EVENT_LAVA_FIZZ, fluid_state};
use crate::block::PosExt;
use crate::block::ids as B;
use crate::block::tags::keys;
use crate::block::{BlockBehaviour, Orientation};
use crate::game::ctx::Ctx;

pub struct Liquid;
pub static LIQUID: Liquid = Liquid;

/// vanilla `LiquidBlock.POSSIBLE_FLOW_DIRECTIONS`
const POSSIBLE_FLOW_DIRECTIONS: [Direction; 5] = [Direction::Down, Direction::South, Direction::North, Direction::East, Direction::West];

fn family(b: Block) -> Family {
    if b == B::LAVA { Family::Lava } else { Family::Water }
}

/// vanilla `LiquidBlock.shouldBubbleColumnOccupy`
fn should_bubble_column_occupy(state: BlockState) -> bool {
    let f = fluid_state(state);
    f.kind == FluidKind::Water && f.is_source() && f.is_full()
}

/// vanilla `LiquidBlock.tryScheduleBubbleBlockColumn`
fn try_schedule_bubble_column(ctx: &mut Ctx, pos: BlockPos, block: Block, below: BlockState) {
    if keys::ENABLES_BUBBLE_COLUMN_DRAG_DOWN.state(below) || keys::ENABLES_BUBBLE_COLUMN_PUSH_UP.state(below) {
        ctx.schedule_tick(pos, block, 20);
    }
}

/// vanilla `LiquidBlock.shouldSpreadLiquid`: lava next to water becomes obsidian (source) or
/// cobblestone; lava over soul soil next to blue ice becomes basalt.
fn should_spread_liquid(ctx: &mut Ctx, pos: BlockPos, block: Block) -> bool {
    if family(block) != Family::Lava {
        return true;
    }
    let over_soul_soil = ctx.block_state(pos.below()).block() == B::SOUL_SOIL;
    for d in POSSIBLE_FLOW_DIRECTIONS {
        let n = pos.relative(d.opposite());
        if ctx.fluid_state(n).is_water() {
            let to = if ctx.fluid_state(pos).is_source() { B::OBSIDIAN } else { B::COBBLESTONE };
            ctx.set_block_and_update(pos, to.default_state());
            ctx.level_event(None, LEVEL_EVENT_LAVA_FIZZ, pos, 0);
            return false;
        }
        if over_soul_soil && ctx.block_state(n).block() == B::BLUE_ICE {
            ctx.set_block_and_update(pos, B::BASALT.default_state());
            ctx.level_event(None, LEVEL_EVENT_LAVA_FIZZ, pos, 0);
            return false;
        }
    }
    true
}

impl BlockBehaviour for Liquid {
    fn class_name(&self) -> &'static str {
        "LiquidBlock"
    }
    fn is_randomly_ticking(&self, state: BlockState) -> bool {
        fluid_state(state).kind.is_randomly_ticking()
    }
    /// vanilla `LiquidBlock.randomTick` → `FluidState.randomTick` (lava fire). Note vanilla's
    /// `tickChunk` additionally calls the fluid's random tick for every randomly ticking fluid,
    /// so lava blocks run `LavaFluid.randomTick` twice per selection (reproduced there).
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if fluid_state(state).is_lava() {
            super::lava_random_tick(ctx, pos);
        }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        let block = state.block();
        if should_spread_liquid(ctx, pos, block) {
            let kind = fluid_state(state).kind;
            let delay = family(block).tick_delay(ctx);
            ctx.schedule_fluid_tick(pos, kind.tick_type(), delay);
        }
        if should_bubble_column_occupy(state) {
            let below = ctx.block_state(pos.below());
            try_schedule_bubble_column(ctx, pos, block, below);
        }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if should_bubble_column_occupy(state) {
            let below = ctx.block_state(pos.below());
            super::bubble_column::update_column(ctx, pos, below);
        }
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
        let f = fluid_state(state);
        if f.is_source() || fluid_state(neighbor).is_source() {
            let delay = family(state.block()).tick_delay(ctx);
            ctx.schedule_fluid_tick(pos, f.kind.tick_type(), delay);
        }
        if dir == Direction::Down && should_bubble_column_occupy(state) {
            try_schedule_bubble_column(ctx, pos, state.block(), neighbor);
        }
        state
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        let block = state.block();
        if should_spread_liquid(ctx, pos, block) {
            let kind = fluid_state(state).kind;
            let delay = family(block).tick_delay(ctx);
            ctx.schedule_fluid_tick(pos, kind.tick_type(), delay);
        }
        if should_bubble_column_occupy(state) {
            let below = ctx.block_state(pos.below());
            try_schedule_bubble_column(ctx, pos, block, below);
        }
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
}
