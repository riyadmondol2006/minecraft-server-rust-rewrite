//! Block behaviours, bound to vanilla classes in [`bindings`].
//!
//! OWNERSHIP: agent B. Add a file per vanilla class family, implement [`BlockBehaviour`] for a
//! unit struct, and add `(class name, &STATIC)` to [`bindings`]; every block whose class chain
//! contains that class (and no more specific bound class) gets the behaviour.

pub mod chest;
pub mod connect;
pub mod double_plant;
pub mod gravity;
pub mod lever;
pub mod openable;
pub mod sign;
pub mod spreading;

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use super::{BlockBehaviour, StateExt, block};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `Block` with no overrides.
pub struct Plain;

impl BlockBehaviour for Plain {
    fn class_name(&self) -> &'static str {
        "Block"
    }
    /// Unported classes keep the generic placement heuristic (see `place` module docs).
    fn state_for_placement(&self, ctx: &Ctx, place: &super::PlaceContext, block: mc_data::Block) -> Option<BlockState> {
        super::place::legacy_placement_state(ctx, place, block)
    }
}

pub static DEFAULT: Plain = Plain;

/// Vanilla class → behaviour. Most specific class wins (see `registry`).
pub fn bindings() -> Vec<(&'static str, &'static dyn BlockBehaviour)> {
    vec![
        ("FallingBlock", &gravity::FALLING),
        ("SpreadingSnowyBlock", &spreading::SPREADING),
        ("SnowyBlock", &spreading::SNOWY),
        ("FenceBlock", &connect::FENCE),
        ("IronBarsBlock", &connect::BARS),
        ("WallBlock", &connect::WALL),
        ("StairBlock", &connect::STAIRS),
        ("DoorBlock", &openable::DOOR),
        ("TrapDoorBlock", &openable::TRAPDOOR),
        ("FenceGateBlock", &openable::GATE),
        ("LeverBlock", &lever::LEVER),
        ("ChestBlock", &chest::CHEST),
        ("StandingSignBlock", &sign::STANDING),
        ("WallSignBlock", &sign::WALL),
        ("CeilingHangingSignBlock", &sign::CEILING_HANGING),
        ("WallHangingSignBlock", &sign::WALL_HANGING),
        ("DoublePlantBlock", &double_plant::DOUBLE_PLANT),
        ("TallFlowerBlock", &double_plant::DOUBLE_PLANT),
        // DoublePlantBlock subclasses with their own placement/survival rules (not ported yet):
        // keep them plain instead of inheriting the tall-grass rules.
        ("TallSeagrassBlock", &DEFAULT),
        ("SmallDripleafBlock", &DEFAULT),
        ("PitcherCropBlock", &DEFAULT),
    ]
}

/// vanilla `BlockState.is(TagKey)` (tags of the loaded data pack, see [`super::tags`]).
#[inline]
pub fn tag(state: BlockState, name: &str) -> bool {
    super::tags::state_has(state, name)
}

/// vanilla `FluidState.createLegacyBlock()` of the fluid at a state: liquid blocks stay as they
/// are, waterlogged blocks leave a water source, everything else air.
pub fn legacy_fluid_block(state: BlockState) -> BlockState {
    let f = state.fluid();
    if f.is_empty() {
        return BlockState::AIR;
    }
    if super::registry::is_instance(state.block(), "LiquidBlock") {
        return state;
    }
    // waterlogged (always a still source): Blocks.WATER level 0
    let water = if f.kind.contains("lava") { block("minecraft:lava") } else { block("minecraft:water") };
    water.default_state()
}

/// Placeholder drops while the loot-table engine (agent C) does not exist: the block's own item
/// (vanilla `Block.asItem()`), one per block, nothing for air/items-less blocks. **Not vanilla
/// loot** (stone drops stone, not cobblestone; glass drops glass; ...). Replace through
/// `BlockBehaviour::drops` once loot tables are implemented.
pub fn default_drops(state: BlockState) -> Vec<ItemStack> {
    // the vanilla loot tables of two-part blocks drop from one part only (door/plant `half=lower`,
    // bed `part=head`); keep that so breaking either half never duplicates the item
    if state.get("half") == Some("upper") || state.get("part") == Some("foot") {
        return Vec::new();
    }
    let item = super::registry::block_item(state.block());
    if item == 0 {
        return Vec::new();
    }
    vec![ItemStack::new(item, 1)]
}

/// vanilla `Block.dropResources(state, level, pos, blockEntity, breaker, tool)`: pops the drops
/// (`BlockBehaviour::drops`) as item entities. `spawnAfterBreak` (ore experience) is agent C's.
pub fn drop_resources(ctx: &mut Ctx, state: BlockState, pos: BlockPos, tool: &ItemStack) {
    let drops = super::behaviour(state.block()).drops(state, ctx, pos, tool);
    for s in drops {
        crate::entity::types::item::pop_resource(ctx, pos, s);
    }
}

/// vanilla `Fluids.WATER.getTickDelay(level)` = 5.
pub const WATER_TICK_DELAY: i32 = 5;

/// The `if (state.getValue(WATERLOGGED)) ticks.scheduleTick(pos, Fluids.WATER, ...)` preamble of
/// waterloggable blocks' `updateShape`.
pub fn tick_water_if_waterlogged(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if state.has_prop("waterlogged")
        && state.bool_prop("waterlogged")
        && let Some(water) = crate::ticks::FluidType::by_name("minecraft:water")
    {
        ctx.schedule_fluid_tick(pos, water, WATER_TICK_DELAY);
    }
}

/// `waterlogged` for a placement (vanilla `replacedFluidState.is(Fluids.WATER)`: source water).
pub fn placement_waterlogged(ctx: &Ctx, pos: BlockPos) -> bool {
    let f = ctx.block_state(pos).fluid();
    f.kind == "minecraft:water" && f.source
}

/// vanilla `Block.isExceptionForConnection`.
pub fn is_exception_for_connection(state: BlockState) -> bool {
    let b = state.block();
    super::registry::is_instance(b, "LeavesBlock")
        || [
            "minecraft:barrier",
            "minecraft:carved_pumpkin",
            "minecraft:jack_o_lantern",
            "minecraft:melon",
            "minecraft:pumpkin",
        ]
        .contains(&b.name())
        || tag(state, "minecraft:shulker_boxes")
}

/// Open/close sounds and hand-openability of doors, trapdoors, gates and chests (from the jar).
pub fn interaction_sounds(state: BlockState) -> Option<(&'static str, &'static str, bool)> {
    let id = state.block().0;
    super::classes::BLOCK_SOUNDS.iter().find(|e| e.0 == id).map(|e| (e.1, e.2, e.3))
}

/// The pitch `level.getRandom().nextFloat() * 0.1f + 0.9f` vanilla uses for block sounds.
pub fn random_pitch(ctx: &mut Ctx) -> f32 {
    ctx.level.random.next_float() * 0.1 + 0.9
}

/// Direction property helper.
pub fn facing(state: BlockState) -> Option<Direction> {
    state.get("facing").and_then(<Direction as super::shapes::DirExt>::from_name)
}
