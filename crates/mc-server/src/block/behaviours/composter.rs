//! vanilla 26.3 `ComposterBlock`: composting items with the `compostable` component (`layers` =
//! a context int provider evaluated with the level random), ready after a 20-tick tick at level 7,
//! bone meal extraction, comparator output, and the hopper containers of
//! `WorldlyContainerHolder.getContainer` (input from above below level 7, bone meal below at 8).
//!
//! OWNERSHIP: gameplay (blocks).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::block::{BlockBehaviour, BlockHit, InteractionResult, props};
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;

pub struct Composter;
pub static COMPOSTER: Composter = Composter;

fn level_of(s: BlockState) -> i32 {
    props::LEVEL.int(s)
}

/// The `compostable` component's `layers` provider evaluated like `ComposterBlock.addLayer`
/// (`BLOCK_INTERACT` params: block state, origin, optional interacting entity).
fn layers_to_add(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: &ItemStack, player: Option<usize>) -> i32 {
    use crate::loot::number::IntProvider;
    let Some(tag) = stack.component("minecraft:compostable") else { return 0 };
    let json = crate::item::json_nbt::nbt_to_json(&tag);
    let res = crate::item::resources::get();
    let tags = crate::predicate::Tags::from_resources(&res);
    let Some(h) = json.get("layers").and_then(|v| IntProvider::parse_holder(v, &tags).ok()) else { return 0 };
    let mut p = crate::recipe::furnace::params(pos, state, None);
    p.interacting_entity = player.map(|i| std::sync::Arc::new(crate::loot::world::player_snapshot(&ctx.players[i], &ctx.level.name)));
    crate::recipe::furnace::with_context(ctx, &p, |lc| lc.int_provider(&h).map(|ip| ip.get_int(lc)).unwrap_or(0))
}

/// vanilla `ComposterBlock.addLayer`
fn add_layer(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: &ItemStack, player: Option<usize>) -> BlockState {
    let fill = level_of(state);
    let add = layers_to_add(ctx, pos, state, stack, player);
    if add > 0 {
        let new_level = (fill + add).clamp(0, 7);
        let new = props::LEVEL.with_int(state, new_level);
        ctx.set_block_and_update(pos, new);
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, player.map(crate::block::game_event::EventSource::Player));
        if new_level == 7 {
            ctx.schedule_tick(pos, state.block(), 20);
        }
        return new;
    }
    state
}

/// vanilla `InputContainer.setChanged` → `ComposterBlock.insertItem(null, …)` + the fill event.
pub fn insert_item(ctx: &mut Ctx, pos: BlockPos, stack: &ItemStack) {
    let state = ctx.block_state(pos);
    let mut new = state;
    if level_of(state) < 7 && stack.has_component("minecraft:compostable") {
        new = add_layer(ctx, pos, state, stack, None);
    }
    ctx.level_event(None, 1500, pos, if new != state { 1 } else { 0 });
}

/// `InputContainer.canPlaceItemThroughFace` (the face is checked by the caller)
pub fn can_accept(ctx: &Ctx, pos: BlockPos, stack: &ItemStack) -> bool {
    level_of(ctx.block_state(pos)) < 7 && stack.has_component("minecraft:compostable")
}

/// vanilla `ComposterBlock.empty`
pub fn empty(ctx: &mut Ctx, pos: BlockPos) {
    let state = ctx.block_state(pos);
    let new = props::LEVEL.with_int(state, 0);
    ctx.set_block_and_update(pos, new);
    ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, None);
}

/// vanilla `ComposterBlock.getContainer`
pub fn container(state: BlockState, pos: BlockPos) -> crate::block_entity::hopper::Loc {
    use crate::block_entity::hopper::Loc;
    match level_of(state) {
        8 => Loc::ComposterOut(pos),
        l if l < 7 => Loc::ComposterIn(pos),
        _ => Loc::ComposterEmpty,
    }
}

/// vanilla `ComposterBlock.extractProduce`
fn extract_produce(ctx: &mut Ctx, pos: BlockPos, player: Option<usize>) {
    // Vec3.atLowerCornerWithOffset(pos, 0.5, 1.01, 0.5).offsetRandomXZ(random, 0.7)
    let r = &mut ctx.level.random;
    let dx = (r.next_float() - 0.5) * 0.7;
    let dz = (r.next_float() - 0.5) * 0.7;
    let at = Vec3::new(pos.x as f64 + 0.5 + dx as f64, pos.y as f64 + 1.01, pos.z as f64 + 0.5 + dz as f64);
    let mut e = crate::entity::types::item::new_item_entity(ctx, at, ItemStack::of("minecraft:bone_meal", 1).unwrap_or(ItemStack::EMPTY));
    if let Some(it) = e.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
        it.pickup_delay = 10;
    }
    ctx.add_fresh_entity(e);
    let state = ctx.block_state(pos);
    ctx.set_block_and_update(pos, props::LEVEL.with_int(state, 0));
    ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, player.map(crate::block::game_event::EventSource::Player));
    ctx.play_block_sound(None, pos, "minecraft:block.composter.empty", sound_source::BLOCKS, 1.0, 1.0);
}

impl BlockBehaviour for Composter {
    fn class_name(&self) -> &'static str {
        "ComposterBlock"
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        if level_of(state) == 7 {
            ctx.schedule_tick(pos, state.block(), 20);
        }
    }
    fn use_item_on(
        &self,
        item: &ItemStack,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        player: usize,
        main_hand: bool,
        _hit: &BlockHit,
    ) -> InteractionResult {
        let fill = level_of(state);
        if fill < 8 && item.has_component("minecraft:compostable") {
            if fill < 7 {
                let new = add_layer(ctx, pos, state, item, Some(player));
                ctx.level_event(None, 1500, pos, if new != state { 1 } else { 0 });
                crate::advancement::stats::award(ctx, player, "minecraft:used", item.item_name(), 1);
                crate::item::use_on::consume_held(ctx, player, main_hand, 1);
            }
            return InteractionResult::Success;
        }
        InteractionResult::TryEmptyHandInteraction
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if level_of(state) == 8 {
            extract_produce(ctx, pos, Some(player));
            return InteractionResult::Success;
        }
        InteractionResult::Pass
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if level_of(state) == 7 {
            ctx.set_block_and_update(pos, props::LEVEL.with_int(state, 8));
            ctx.play_block_sound(None, pos, "minecraft:block.composter.ready", sound_source::BLOCKS, 1.0, 1.0);
        }
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, _dir: Direction) -> i32 {
        level_of(state)
    }
}
