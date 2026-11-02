//! vanilla `DoublePlantBlock` (tall grass, large fern, tall flowers) and its subclasses
//! `TallSeagrassBlock`, `SmallDripleafBlock` and `PitcherCropBlock`: two halves that keep each
//! other alive, placement of the upper half, drop handling when breaking either half, the
//! subclasses' ground / water / light rules, pitcher crop growth and bone meal.
//!
//! Not implemented: small dripleaf bone meal (`BigDripleafBlock.placeWithRandomHeight`; big
//! dripleaves are not ported), logged once.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::bonemeal::Source;
use super::super::{BlockBehaviour, PlaceContext, PosExt, behaviour, flags, ids as B, props};
use super::vegetation::{self, Kind};
use crate::fluid::FluidKind;
use crate::game::ctx::Ctx;

pub struct DoublePlant;
pub static DOUBLE_PLANT: DoublePlant = DoublePlant;

fn is_upper(s: BlockState) -> bool {
    props::HALF.str(s) == Some("upper")
}

/// vanilla `Block.playerWillDestroy` (the `super` call of overrides).
pub fn block_player_will_destroy(ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
    super::super::player_will_destroy_default(ctx, pos, state, player)
}

/// vanilla `DoublePlantBlock.preventDropFromBottomPart`
pub fn prevent_drop_from_bottom_part(ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) {
    if !is_upper(state) {
        return;
    }
    let bp = pos.below();
    let bs = ctx.block_state(bp);
    if bs.block() == state.block() && props::HALF.str(bs) == Some("lower") {
        let air = if ctx.fluid_state(bp).kind == FluidKind::Water { B::WATER.default_state() } else { BlockState::AIR };
        ctx.set_block(bp, air, flags::UPDATE_ALL | flags::UPDATE_SUPPRESS_DROPS);
        ctx.level_event(Some(player), 2001, bp, bs.0 as i32);
    }
}

/// vanilla `DoublePlantBlock.copyWaterloggedFrom` (`level.isWaterAt(pos)`: any water)
pub fn copy_waterlogged_from(ctx: &Ctx, pos: BlockPos, s: BlockState) -> BlockState {
    if props::WATERLOGGED.has(s) {
        return props::WATERLOGGED.with_bool(s, ctx.fluid_state(pos).is_water());
    }
    s
}

/// vanilla `DoublePlantBlock.placeAt`
pub fn place_at(ctx: &mut Ctx, state: BlockState, lower: BlockPos, update: i32) {
    let upper = lower.above();
    let l = copy_waterlogged_from(ctx, lower, props::HALF.with_str(state, "lower"));
    ctx.set_block(lower, l, update);
    let u = copy_waterlogged_from(ctx, upper, props::HALF.with_str(state, "upper"));
    ctx.set_block(upper, u, update);
}

/// `canSurvive` of the lower half (`VegetationBlock.canSurvive` + the subclasses' rules).
pub fn can_survive_lower(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let b = state.block();
    let below = pos.below();
    let ground_ok = vegetation::may_place_on(ctx, b, ctx.block_state(below), below);
    match vegetation::kind(b) {
        // TallSeagrassBlock: super && fluid here is full water
        Kind::TallSeagrass => {
            let f = ctx.fluid_state(pos);
            ground_ok && f.is_water() && f.is_full()
        }
        // PitcherCropBlock: lower half needs crop light
        Kind::PitcherCrop => ctx.raw_brightness(pos, 0) >= 8 && ground_ok,
        _ => ground_ok,
    }
}

fn can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    if is_upper(state) {
        let bs = ctx.block_state(pos.below());
        return bs.block() == state.block() && props::HALF.str(bs) == Some("lower");
    }
    can_survive_lower(ctx, state, pos)
}

/// vanilla `DoublePlantBlock.updateShape`
fn double_update_shape(ctx: &Ctx, state: BlockState, pos: BlockPos, dir: Direction, n: BlockState) -> BlockState {
    let upper = is_upper(state);
    if matches!(dir, Direction::Up | Direction::Down)
        && (!upper) == (dir == Direction::Up)
        && (n.block() != state.block() || is_upper(n) == upper)
    {
        return BlockState::AIR;
    }
    if !upper && dir == Direction::Down && !can_survive(ctx, state, pos) {
        return BlockState::AIR;
    }
    // VegetationBlock.updateShape
    if !can_survive(ctx, state, pos) { BlockState::AIR } else { state }
}

// ---- pitcher crops ----------------------------------------------------------------------------

fn pitcher_is_lower(s: BlockState) -> bool {
    s.block() == B::PITCHER_CROP && !is_upper(s)
}

/// `PitcherCropBlock.canGrow`
fn pitcher_can_grow(ctx: &Ctx, lower: BlockPos, s: BlockState, new_age: i32) -> bool {
    let above = ctx.block_state(lower.above());
    props::AGE.int(s) < 4
        && ctx.raw_brightness(lower, 0) >= 8
        && ctx.inside_build_height(lower.y + 1)
        && (new_age < 3 || above.is_air() || above.block() == B::PITCHER_CROP)
}

/// `PitcherCropBlock.grow`
fn pitcher_grow(ctx: &mut Ctx, s: BlockState, lower: BlockPos, increase: i32) {
    let age = (props::AGE.int(s) + increase).min(4);
    if !pitcher_can_grow(ctx, lower, s, age) {
        return;
    }
    let new = props::AGE.with_int(s, age);
    ctx.set_block(lower, new, flags::UPDATE_CLIENTS);
    if age >= 3 {
        ctx.set_block_and_update(lower.above(), props::HALF.with_str(new, "upper"));
    }
}

/// `PitcherCropBlock.getLowerHalf`
fn pitcher_lower_half(ctx: &Ctx, pos: BlockPos, s: BlockState) -> Option<(BlockPos, BlockState)> {
    if pitcher_is_lower(s) {
        return Some((pos, s));
    }
    let lp = pos.below();
    let ls = ctx.block_state(lp);
    pitcher_is_lower(ls).then_some((lp, ls))
}

impl BlockBehaviour for DoublePlant {
    fn class_name(&self) -> &'static str {
        "DoublePlantBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let k = vegetation::kind(b);
        if k == Kind::PitcherCrop {
            return Some(b.default_state());
        }
        let pos = place.clicked_pos();
        let max_y = ctx.level.dim.min_y + ctx.level.dim.height as i32 - 1;
        let up = ctx.block_state(pos.above());
        if pos.y >= max_y || !behaviour(up.block()).can_be_replaced(up, place) {
            return None;
        }
        let s = b.default_state();
        match k {
            Kind::TallSeagrass => {
                let f = ctx.fluid_state(pos.above());
                (f.is_water() && f.is_full()).then_some(s)
            }
            Kind::SmallDripleaf => {
                Some(copy_waterlogged_from(ctx, pos, props::FACING.with_dir(s, place.horizontal_direction().opposite())))
            }
            _ => Some(s),
        }
    }
    fn can_be_replaced(&self, state: BlockState, place: &PlaceContext) -> bool {
        if vegetation::kind(state.block()) == Kind::PitcherCrop {
            return false;
        }
        state.is_replaceable() && (place.item.is_empty() || super::super::place::item_block(&place.item) != Some(state.block()))
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _p: Option<usize>, _i: &crate::item::ItemStack) {
        let b = state.block();
        let ap = pos.above();
        match vegetation::kind(b) {
            Kind::PitcherCrop => {}
            Kind::SmallDripleaf => {
                let mut upper = props::HALF.with_str(b.default_state(), "upper");
                if let Some(d) = props::FACING.dir(state) {
                    upper = props::FACING.with_dir(upper, d);
                }
                let upper = copy_waterlogged_from(ctx, ap, upper);
                ctx.set_block_and_update(ap, upper);
            }
            _ => {
                let upper = copy_waterlogged_from(ctx, ap, props::HALF.with_str(b.default_state(), "upper"));
                ctx.set_block_and_update(ap, upper);
            }
        }
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        can_survive(ctx, state, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        match vegetation::kind(state.block()) {
            Kind::PitcherCrop if props::AGE.int(state) < 3 => {
                if can_survive(ctx, state, pos) {
                    state
                } else {
                    BlockState::AIR
                }
            }
            Kind::SmallDripleaf => {
                if props::WATERLOGGED.bool(state) {
                    ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
                }
                double_update_shape(ctx, state, pos, dir, n)
            }
            _ => double_update_shape(ctx, state, pos, dir, n),
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if vegetation::kind(state.block()) != Kind::PitcherCrop {
            return;
        }
        let speed = vegetation::growth_speed(ctx, state.block(), pos);
        let bound = ((25.0f32 / speed) as i32).wrapping_add(1);
        if bound > 0 && ctx.level.random.next_int_bound(bound) == 0 {
            pitcher_grow(ctx, state, pos, 1);
        }
    }
    fn entity_inside(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: super::super::EntityRef<'_>) {
        // PitcherCropBlock.entityInside: ravagers trample when mob griefing is on
        if vegetation::kind(state.block()) == Kind::PitcherCrop
            && let super::super::EntityRef::Entity(e) = entity
            && mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32) == Some("minecraft:ravager")
            && ctx.rule_bool("minecraft:mob_griefing")
        {
            ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
        }
    }
    fn is_valid_bonemeal_target(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) -> bool {
        match vegetation::kind(state.block()) {
            Kind::PitcherCrop => {
                pitcher_lower_half(ctx, pos, state).is_some_and(|(lp, ls)| pitcher_can_grow(ctx, lp, ls, props::AGE.int(ls) + 1))
            }
            Kind::SmallDripleaf => true,
            _ => false,
        }
    }
    fn is_bonemeal_success(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        true
    }
    fn perform_bonemeal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        match vegetation::kind(state.block()) {
            Kind::PitcherCrop => {
                if let Some((lp, ls)) = pitcher_lower_half(ctx, pos, state) {
                    pitcher_grow(ctx, ls, lp, 1);
                }
            }
            Kind::SmallDripleaf => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!("unimplemented: small dripleaf bone meal (BigDripleafBlock.placeWithRandomHeight)"));
            }
            _ => {}
        }
    }
    /// vanilla `DoublePlantBlock.playerDestroy` passes AIR: the drops happened in
    /// `player_will_destroy`.
    fn player_destroy(
        &self,
        _ctx: &mut Ctx,
        _player: usize,
        _pos: BlockPos,
        _state: BlockState,
        _be: Option<(String, mc_nbt::Compound)>,
        _tool: &crate::item::ItemStack,
    ) {
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        if ctx.players[player].prevents_block_drops() {
            prevent_drop_from_bottom_part(ctx, pos, state, player);
        } else {
            // vanilla dropResources(state, level, pos, null, player, mainHandItem)
            let tool = ctx.players[player].held_item().clone();
            super::drop_resources_with(ctx, state, pos, None, &tool, Some(player));
        }
        block_player_will_destroy(ctx, pos, state, player)
    }
}
