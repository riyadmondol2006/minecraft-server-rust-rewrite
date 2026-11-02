//! Block behaviours, bound to vanilla classes in [`bindings`].
//!
//! OWNERSHIP: agent B. Add a file per vanilla class family, implement [`BlockBehaviour`] for a
//! unit struct, and add `(class name, &STATIC)` to [`bindings`]; every block whose class chain
//! contains that class (and no more specific bound class) gets the behaviour.

pub mod bed;
pub mod campfire;
pub mod candle;
pub mod cauldron;
pub mod chest;
pub mod composter;
pub mod connect;
pub mod copper;
pub mod coral;
pub mod double_plant;
pub mod farmland;
pub mod fire;
pub mod frozen;
pub mod growing;
pub mod gravity;
pub mod heads;
pub mod leaves;
pub mod lever;
pub mod openable;
pub mod portal;
pub mod sign;
pub mod simple;
pub mod spreading;
pub mod vegetation;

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
    // the first entry fixes the element type of the literal (trait objects)
    let mut v: Vec<(&'static str, &'static dyn BlockBehaviour)> = vec![
        ("FallingBlock", &gravity::FALLING as &'static dyn BlockBehaviour),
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
        // agent C: menus opened by blocks (crate::menu)
        ("CraftingTableBlock", &crate::menu::crafting::CRAFTING_TABLE),
        ("StandingSignBlock", &sign::STANDING),
        ("WallSignBlock", &sign::WALL),
        ("CeilingHangingSignBlock", &sign::CEILING_HANGING),
        ("WallHangingSignBlock", &sign::WALL_HANGING),
        ("ConcretePowderBlock", &gravity::CONCRETE_POWDER),
        ("CoralBlock", &coral::CORAL_BLOCK),
        ("BaseCoralPlantTypeBlock", &coral::CORAL_PLANT),
        ("BaseCoralWallFanBlock", &coral::CORAL_WALL_FAN),
        ("RedStoneOreBlock", &simple::REDSTONE_ORE),
        ("SpongeBlock", &simple::SPONGE),
        ("WetSpongeBlock", &simple::WET_SPONGE),
        ("CarpetBlock", &simple::CARPET),
        ("LadderBlock", &simple::LADDER),
        ("LanternBlock", &simple::LANTERN),
        ("AbstractBedBlock", &bed::BED),
        ("BannerBlock", &heads::BANNER),
        ("WallBannerBlock", &heads::WALL_BANNER),
        ("SkullBlock", &heads::SKULL),
        ("WallSkullBlock", &heads::WALL_SKULL),
        ("CactusBlock", &growing::CACTUS),
        ("SugarCaneBlock", &growing::SUGAR_CANE),
        ("CocoaBlock", &growing::COCOA),
        ("GrowingPlantBlock", &growing::GROWING_PLANT),
        ("BambooStalkBlock", &growing::BAMBOO),
        ("BambooSaplingBlock", &growing::BAMBOO_SAPLING),
        ("LeavesBlock", &leaves::LEAVES),
        ("FarmlandBlock", &farmland::FARMLAND),
        ("IceBlock", &frozen::ICE),
        ("FrostedIceBlock", &frozen::FROSTED_ICE),
        ("SnowLayerBlock", &frozen::SNOW_LAYER),
        // VegetationBlock and its subclasses (survival, crops, saplings, bone meal, ...)
        ("VegetationBlock", &vegetation::VEGETATION),
        // DoublePlantBlock + TallFlowerBlock / TallSeagrassBlock / SmallDripleafBlock /
        // PitcherCropBlock (their rules are switched on the class inside)
        ("DoublePlantBlock", &double_plant::DOUBLE_PLANT),
        // fluids (crate::fluid)
        ("LiquidBlock", &crate::fluid::liquid_block::LIQUID),
        ("BubbleColumnBlock", &crate::fluid::bubble_column::BUBBLE_COLUMN),
        // fire and portals
        ("FireBlock", &fire::FIRE),
        ("SoulFireBlock", &fire::SOUL_FIRE),
        ("NetherPortalBlock", &portal::NETHER_PORTAL),
        ("ComposterBlock", &composter::COMPOSTER),
        ("EndPortalBlock", &portal::END_PORTAL),
        ("AbstractCauldronBlock", &cauldron::CAULDRON),
        // redstone (crate::redstone)
        ("TntBlock", &crate::redstone::tnt::TNT),
        ("RedstoneWireBlock", &crate::redstone::wire::WIRE),
        ("DiodeBlock", &crate::redstone::diode::DIODE),
        ("BaseTorchBlock", &crate::redstone::torch::TORCH),
        ("WallTorchBlock", &crate::redstone::torch::WALL_TORCH),
        ("RedstoneTorchBlock", &crate::redstone::torch::REDSTONE_TORCH),
        ("RedstoneWallTorchBlock", &crate::redstone::torch::REDSTONE_WALL_TORCH),
        ("ObserverBlock", &crate::redstone::observer::OBSERVER),
        ("ButtonBlock", &crate::redstone::button::BUTTON),
        ("BasePressurePlateBlock", &crate::redstone::plate::PLATE),
        ("RedstoneLampBlock", &crate::redstone::misc::LAMP),
        ("PoweredBlock", &crate::redstone::misc::POWERED_BLOCK),
        ("TargetBlock", &crate::redstone::misc::TARGET),
        ("CopperBulbBlock", &crate::redstone::misc::COPPER_BULB),
        ("NoteBlock", &crate::redstone::misc::NOTE_BLOCK),
        ("LightningRodBlock", &crate::redstone::misc::LIGHTNING_ROD),
        ("BaseRailBlock", &crate::redstone::rail::RAIL),
        ("PistonBaseBlock", &crate::redstone::piston::PISTON_BASE),
        ("PistonHeadBlock", &crate::redstone::piston::PISTON_HEAD),
        ("MovingPistonBlock", &crate::redstone::piston::MOVING_PISTON),
    ];
    // agent C: menu blocks (anvil, workstations, furnaces, brewing stand, beacon, barrel,
    // shulker box, hopper, dispenser/dropper, crafter, lectern) — crate::menu::blocks
    v.extend(crate::menu::blocks::bindings());
    v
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

/// vanilla `Block.dropResources(state, level, pos, blockEntity, null, tool)`: pops the drops
/// ([`BlockBehaviour::drops`], the loot table by default) as item entities, reading the block
/// entity from the level. `spawnAfterBreak` (ore experience, silverfish) is agent C's.
pub fn drop_resources(ctx: &mut Ctx, state: BlockState, pos: BlockPos, tool: &ItemStack) {
    let drops = super::behaviour(state.block()).drops(state, ctx, pos, tool);
    for s in drops {
        crate::entity::types::item::pop_resource(ctx, pos, s);
    }
}

/// vanilla `Block.dropResources(state, level, pos, blockEntity, breaker, tool)` with the breaking
/// player and the block entity captured before the block was removed (the player break path
/// removes the block first). Blocks with their own `drops` keep them; the loot table otherwise.
pub fn drop_resources_with(
    ctx: &mut Ctx,
    state: BlockState,
    pos: BlockPos,
    block_entity: Option<(String, mc_nbt::Compound)>,
    tool: &ItemStack,
    breaker: Option<usize>,
) {
    let drops = if super::behaviour(state.block()).custom_drops() {
        super::behaviour(state.block()).drops(state, ctx, pos, tool)
    } else {
        crate::loot::world::block_drops_with(ctx, pos, state, block_entity, tool, breaker, None)
    };
    for s in drops {
        crate::entity::types::item::pop_resource(ctx, pos, s);
    }
}

/// The block entity at `pos` as `(type, saveWithFullMetadata)` for [`drop_resources_with`].
pub fn capture_block_entity(ctx: &Ctx, pos: BlockPos) -> Option<(String, mc_nbt::Compound)> {
    ctx.level.block_entity(pos).map(|b| (b.type_name().to_owned(), b.save_full()))
}

/// vanilla `Block.dropFromBlockInteractLootTable` (`LootContextParamSets.BLOCK_INTERACT`), each
/// stack popped at `pos` (vanilla `Block.popResource`). Returns whether anything dropped.
pub fn drop_from_block_interact_loot_table(ctx: &mut Ctx, table: &str, pos: BlockPos, state: BlockState, tool: Option<&ItemStack>, player: Option<usize>) -> bool {
    let res = crate::item::resources::get();
    let Some(t) = res.loot.tables.get(table).cloned() else {
        tracing::warn!("missing loot table {table}");
        return false;
    };
    let params = crate::loot::LootParams {
        origin: Some(mc_protocol::types::Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
        block_state: Some(state),
        block_entity: capture_block_entity(ctx, pos),
        interacting_entity: player.map(|i| std::sync::Arc::new(crate::loot::world::player_snapshot(&ctx.players[i], &ctx.level.name))),
        tool: tool.cloned(),
        ..Default::default()
    };
    let items = crate::loot::world::run_table(ctx, &t, &params, 0);
    let any = !items.is_empty();
    for s in items {
        crate::entity::types::item::pop_resource(ctx, pos, s);
    }
    any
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
