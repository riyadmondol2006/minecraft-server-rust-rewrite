//! vanilla corals: `CoralBlock` (coral blocks dying out of water), `BaseCoralPlantTypeBlock`
//! and its subclasses (coral plants and fans, live and dead), `BaseCoralWallFanBlock` /
//! `CoralWallFanBlock` (wall fans): survival, waterlogging, death ticks.
//!
//! Deviation: `CoralBlock.getStateForPlacement` schedules the death tick before the block is
//! placed (it needs the level random); mcrs schedules it in `set_placed_by` (same delay draw,
//! same tick), as `state_for_placement` cannot mutate the level.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, PlaceContext, PosExt, flags, props, shapes, vanilla};
use crate::fluid::FluidKind;
use crate::game::ctx::Ctx;

pub struct CoralBlock;
pub static CORAL_BLOCK: CoralBlock = CoralBlock;
pub struct CoralPlant;
pub static CORAL_PLANT: CoralPlant = CoralPlant;
pub struct CoralWallFan;
pub static CORAL_WALL_FAN: CoralWallFan = CoralWallFan;

/// The dead variant of a live coral block / plant / fan (`deadBlock`), `None` for dead ones.
fn dead_of(b: Block) -> Option<Block> {
    vanilla::DEAD_CORAL.iter().find(|(live, _)| *live == b.0).map(|(_, dead)| Block(*dead))
}

/// `CoralBlock.scanForWater`: water in any of the six neighbours
fn water_around(ctx: &Ctx, pos: BlockPos) -> bool {
    Direction::ALL.iter().any(|d| ctx.fluid_state(pos.relative(*d)).is_water())
}

/// `BaseCoralPlantTypeBlock.scanForWater`
fn plant_scan_for_water(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    props::WATERLOGGED.bool(state) || water_around(ctx, pos)
}

/// `BaseCoralPlantTypeBlock.tryScheduleDieTick`
fn try_schedule_die_tick(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if !plant_scan_for_water(ctx, state, pos) {
        let delay = 60 + ctx.level.random.next_int_bound(40);
        ctx.schedule_tick(pos, state.block(), delay);
    }
}

fn schedule_water(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if props::WATERLOGGED.bool(state) {
        ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
    }
}

/// `BaseCoralPlantTypeBlock.getStateForPlacement`: waterlogged in full water
fn plant_placement(ctx: &Ctx, b: Block, pos: BlockPos) -> BlockState {
    let f = ctx.fluid_state(pos);
    props::WATERLOGGED.with_bool(b.default_state(), f.is_water() && f.is_full())
}

impl BlockBehaviour for CoralBlock {
    fn class_name(&self) -> &'static str {
        "CoralBlock"
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _p: Option<usize>, _i: &crate::item::ItemStack) {
        if !water_around(ctx, pos) {
            let delay = 60 + ctx.level.random.next_int_bound(40);
            ctx.schedule_tick(pos, state.block(), delay);
        }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if !water_around(ctx, pos) {
            let delay = 60 + ctx.level.random.next_int_bound(40);
            ctx.schedule_tick(pos, state.block(), delay);
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !water_around(ctx, pos)
            && let Some(dead) = dead_of(state.block())
        {
            ctx.set_block(pos, dead.default_state(), flags::UPDATE_CLIENTS);
        }
    }
}

/// Coral plants and (floor) fans: `BaseCoralPlantTypeBlock`, `BaseCoralPlantBlock`,
/// `CoralPlantBlock`, `BaseCoralFanBlock`, `CoralFanBlock`.
impl BlockBehaviour for CoralPlant {
    fn class_name(&self) -> &'static str {
        "BaseCoralPlantTypeBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        Some(plant_placement(ctx, b, place.clicked_pos()))
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let below = pos.below();
        shapes::is_face_sturdy(ctx.block_state(below), below, Direction::Up)
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        if dead_of(state.block()).is_some() {
            try_schedule_die_tick(ctx, state, pos);
        }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        let live = dead_of(state.block()).is_some();
        if live {
            // CoralPlantBlock / CoralFanBlock: survival, die tick, water tick, then the base
            // class (water tick again, survival again)
            if dir == Direction::Down && !self.can_survive(state, ctx, pos) {
                return BlockState::AIR;
            }
            try_schedule_die_tick(ctx, state, pos);
            schedule_water(ctx, state, pos);
        }
        schedule_water(ctx, state, pos);
        if dir == Direction::Down && !self.can_survive(state, ctx, pos) {
            return BlockState::AIR;
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !plant_scan_for_water(ctx, state, pos)
            && let Some(dead) = dead_of(state.block())
        {
            ctx.set_block(pos, props::WATERLOGGED.with_bool(dead.default_state(), false), flags::UPDATE_CLIENTS);
        }
    }
}

fn wall_fan_can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let Some(facing) = props::FACING.dir(state) else { return false };
    let rp = pos.relative(facing.opposite());
    shapes::is_face_sturdy(ctx.block_state(rp), rp, facing)
}

/// `BaseCoralWallFanBlock` / `CoralWallFanBlock`
impl BlockBehaviour for CoralWallFan {
    fn class_name(&self) -> &'static str {
        "BaseCoralWallFanBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let mut s = plant_placement(ctx, b, pos);
        for d in place.nearest_looking_directions() {
            if matches!(d, Direction::Up | Direction::Down) {
                continue;
            }
            s = props::FACING.with_dir(s, d.opposite());
            if wall_fan_can_survive(ctx, s, pos) {
                return Some(s);
            }
        }
        None
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        wall_fan_can_survive(ctx, state, pos)
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        if dead_of(state.block()).is_some() {
            try_schedule_die_tick(ctx, state, pos);
        }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        let facing = props::FACING.dir(state);
        if dead_of(state.block()).is_some() {
            // CoralWallFanBlock: survival, water tick, die tick, then the base class
            if Some(dir.opposite()) == facing && !wall_fan_can_survive(ctx, state, pos) {
                return BlockState::AIR;
            }
            schedule_water(ctx, state, pos);
            try_schedule_die_tick(ctx, state, pos);
        }
        schedule_water(ctx, state, pos);
        if Some(dir.opposite()) == facing && !wall_fan_can_survive(ctx, state, pos) {
            return BlockState::AIR;
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !plant_scan_for_water(ctx, state, pos)
            && let Some(dead) = dead_of(state.block())
        {
            let mut s = props::WATERLOGGED.with_bool(dead.default_state(), false);
            if let Some(f) = props::FACING.dir(state) {
                s = props::FACING.with_dir(s, f);
            }
            ctx.set_block(pos, s, flags::UPDATE_CLIENTS);
        }
    }
}
