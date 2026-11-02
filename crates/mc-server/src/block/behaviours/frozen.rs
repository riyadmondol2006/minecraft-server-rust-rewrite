//! vanilla `IceBlock` (melting by block light, breaking into water), `FrostedIceBlock`
//! (frost walker ice ageing and melting) and `SnowLayerBlock` (survival, layer stacking,
//! melting).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::tags::keys;
use super::super::{BlockBehaviour, PlaceContext, PosExt, flags, ids as B, props, shapes};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

pub struct Ice;
pub static ICE: Ice = Ice;
pub struct FrostedIce;
pub static FROSTED_ICE: FrostedIce = FrostedIce;
pub struct SnowLayer;
pub static SNOW_LAYER: SnowLayer = SnowLayer;

/// `state.getLightDampening()`
fn light_dampening(s: BlockState) -> i32 {
    s.physical().light_block as i32
}

/// vanilla `IceBlock.melt`
fn melt(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if crate::fluid::water_evaporates(ctx) {
        ctx.remove_block(pos, false);
        return;
    }
    let water = B::WATER.default_state();
    ctx.set_block_and_update(pos, water);
    ctx.neighbor_changed(pos, B::WATER, None);
    // GameEvent.Context.of(state): no listeners consume the context yet
    let _ = state;
    ctx.game_event(super::super::game_event::BLOCK_DESTROY, pos, None);
}

/// `EnchantmentHelper.hasTag(stack, tag)`
fn has_enchantment_tag(stack: &ItemStack, tag: &str) -> bool {
    let res = crate::item::resources::get();
    let Some(ids) = res.enchantment_tags.get(tag) else { return false };
    ids.iter().any(|id| crate::enchant::item_enchantment_level(id, stack) > 0)
}

/// vanilla `IceBlock.playerDestroy` after the default drops
fn ice_player_destroy(ctx: &mut Ctx, pos: BlockPos, tool: &ItemStack) {
    if has_enchantment_tag(tool, "minecraft:prevents_ice_melting") {
        return;
    }
    if crate::fluid::water_evaporates(ctx) {
        ctx.remove_block(pos, false);
        return;
    }
    let below = ctx.block_state(pos.below());
    // `belowState.liquid()`: the liquid blocks themselves (water, lava), not waterlogged blocks
    if keys::ICE_MELTS_WHEN_DESTROYED_ABOVE.state(below) || super::super::registry::is_instance(below.block(), "LiquidBlock") {
        ctx.set_block_and_update(pos, B::WATER.default_state());
    }
}

impl BlockBehaviour for Ice {
    fn class_name(&self) -> &'static str {
        "IceBlock"
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if ctx.block_brightness(pos) > 11 - light_dampening(state) {
            melt(ctx, state, pos);
        }
    }
    fn player_destroy(
        &self,
        ctx: &mut Ctx,
        player: usize,
        pos: BlockPos,
        state: BlockState,
        be: Option<(String, mc_nbt::Compound)>,
        tool: &ItemStack,
    ) {
        super::drop_resources_with(ctx, state, pos, be, tool, Some(player));
        ice_player_destroy(ctx, pos, tool);
    }
}

/// vanilla `FrostedIceBlock.fewerNeigboursThan`
fn fewer_neighbours_than(ctx: &Ctx, b: Block, pos: BlockPos, limit: i32) -> bool {
    let mut n = 0;
    for d in Direction::ALL {
        if ctx.block_state(pos.relative(d)).block() == b {
            n += 1;
            if n >= limit {
                return false;
            }
        }
    }
    true
}

/// vanilla `FrostedIceBlock.slightlyMelt`: `true` when it melted
fn slightly_melt(ctx: &mut Ctx, state: BlockState, pos: BlockPos) -> bool {
    let age = props::AGE.int(state);
    if age < 3 {
        ctx.set_block(pos, props::AGE.with_int(state, age + 1), flags::UPDATE_CLIENTS);
        return false;
    }
    melt(ctx, state, pos);
    true
}

impl BlockBehaviour for FrostedIce {
    fn class_name(&self) -> &'static str {
        "FrostedIceBlock"
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        let delay = super::vegetation::next_int_between(ctx, 60, 120);
        ctx.schedule_tick(pos, state.block(), delay);
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let b = state.block();
        if ctx.level.random.next_int_bound(3) == 0 || fewer_neighbours_than(ctx, b, pos, 4) {
            let brightness =
                if ctx.level.name == "minecraft:the_end" { ctx.block_brightness(pos) } else { ctx.max_local_raw_brightness(pos) };
            if brightness > 11 - props::AGE.int(state) - light_dampening(state) && slightly_melt(ctx, state, pos) {
                for d in Direction::ALL {
                    let np = pos.relative(d);
                    let n = ctx.block_state(np);
                    if n.block() == b && !slightly_melt(ctx, n, np) {
                        let delay = super::vegetation::next_int_between(ctx, 20, 40);
                        ctx.schedule_tick(np, b, delay);
                    }
                }
                return;
            }
        }
        let delay = super::vegetation::next_int_between(ctx, 20, 40);
        ctx.schedule_tick(pos, b, delay);
    }
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        changed: Block,
        _o: Option<super::super::Orientation>,
        _moved: bool,
    ) {
        if changed == state.block() && fewer_neighbours_than(ctx, state.block(), pos, 2) {
            melt(ctx, state, pos);
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        // inherited IceBlock.randomTick
        if ctx.block_brightness(pos) > 11 - light_dampening(state) {
            melt(ctx, state, pos);
        }
    }
    fn player_destroy(
        &self,
        ctx: &mut Ctx,
        player: usize,
        pos: BlockPos,
        state: BlockState,
        be: Option<(String, mc_nbt::Compound)>,
        tool: &ItemStack,
    ) {
        super::drop_resources_with(ctx, state, pos, be, tool, Some(player));
        ice_player_destroy(ctx, pos, tool);
    }
}

/// vanilla `SnowLayerBlock.canSurvive`
fn snow_can_survive(ctx: &Ctx, pos: BlockPos) -> bool {
    let bp = pos.below();
    let below = ctx.block_state(bp);
    if keys::CANNOT_SUPPORT_SNOW_LAYER.state(below) {
        return false;
    }
    keys::SUPPORT_OVERRIDE_SNOW_LAYER.state(below)
        || shapes::is_face_full(&shapes::local_collision_shape(below, bp), Direction::Up)
        || (below.block() == B::SNOW && props::LAYERS.int(below) == 8)
}

impl BlockBehaviour for SnowLayer {
    fn class_name(&self) -> &'static str {
        "SnowLayerBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let here = ctx.block_state(place.clicked_pos());
        if here.block() == b {
            return Some(props::LAYERS.with_int(here, 8.min(props::LAYERS.int(here) + 1)));
        }
        Some(b.default_state())
    }
    fn can_be_replaced(&self, state: BlockState, place: &PlaceContext) -> bool {
        let layers = props::LAYERS.int(state);
        if super::super::place::item_block(&place.item) != Some(state.block()) || layers >= 8 {
            return layers == 1;
        }
        !place.replacing_clicked_on_block() || place.clicked_face() == Direction::Up
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        snow_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if !snow_can_survive(ctx, pos) { BlockState::AIR } else { state }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if ctx.block_brightness(pos) > 11 {
            super::drop_resources(ctx, state, pos, &ItemStack::EMPTY);
            ctx.remove_block(pos, false);
            ctx.game_event(super::super::game_event::BLOCK_DESTROY, pos, None);
        }
    }
}
