//! Block behaviour framework (vanilla `BlockBehaviour`, `Block`, `BlockStateBase` methods).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).
//!
//! * [`BlockBehaviour`] — one stateless `&'static` object per vanilla block *class*; every
//!   method has vanilla's default. Bound to blocks through the vanilla class hierarchy dumped
//!   from the jar ([`classes`]): a block gets the behaviour of its most specific bound class,
//!   so binding `"FallingBlock"` covers sand, gravel, concrete powder, anvils, ...
//! * [`update`] — `Ctx::set_block` with vanilla update flags, block-change propagation to
//!   clients, neighbour/shape updates, `destroy_block`, scheduled ticks, block events.
//! * [`neighbor`] — vanilla `CollectingNeighborUpdater` (+ 26.3 `Orientation`).
//! * [`place`] — `BlockPlaceContext` and the block-item placement flow.
//! * [`behaviours`] — the behaviours themselves (add new files there).

pub mod behaviours;
#[cfg(test)]
mod bench;
pub mod bonemeal;
pub mod classes;
pub mod commands;
pub mod crafter;
#[cfg(test)]
pub mod difftest;
pub mod dispenser;
pub mod game_event;
pub mod ids;
pub mod neighbor;
pub mod orientation;
pub mod place;
#[cfg(test)]
mod plant_tests;
pub mod pos;
pub mod props;
pub mod registry;
pub mod shapes;
pub mod signal;
pub mod tags;
#[cfg(test)]
pub mod testkit;
pub mod tree;
pub mod update;
pub mod vanilla;
pub mod weather;

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::game::ctx::Ctx;
use crate::physics::collide::CollisionContext;
use crate::physics::shape::Placed;
pub use orientation::Orientation;
pub use place::PlaceContext;
pub use pos::PosExt;
pub use registry::{behaviour, has_custom_collision};

/// vanilla `Block.UPDATE_*` flags.
pub mod flags {
    pub const UPDATE_NEIGHBORS: i32 = 1;
    pub const UPDATE_CLIENTS: i32 = 2;
    pub const UPDATE_INVISIBLE: i32 = 4;
    pub const UPDATE_IMMEDIATE: i32 = 8;
    pub const UPDATE_KNOWN_SHAPE: i32 = 16;
    pub const UPDATE_SUPPRESS_DROPS: i32 = 32;
    pub const UPDATE_MOVE_BY_PISTON: i32 = 64;
    pub const UPDATE_SKIP_SHAPE_UPDATE_ON_WIRE: i32 = 128;
    pub const UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS: i32 = 256;
    pub const UPDATE_SKIP_ON_PLACE: i32 = 512;
    pub const UPDATE_NONE: i32 = 260;
    pub const UPDATE_ALL: i32 = 3;
    pub const UPDATE_ALL_IMMEDIATE: i32 = 11;
    pub const UPDATE_SKIP_ALL_SIDEEFFECTS: i32 = 816;
    /// vanilla: Block.UPDATE_LIMIT (shape update recursion budget)
    pub const UPDATE_LIMIT: i32 = 512;
}

/// vanilla `InteractionResult` (26.3 sealed interface, flattened).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionResult {
    /// `SUCCESS` (client swings) / `SUCCESS_SERVER` (server swings) — consumes the action.
    Success,
    SuccessServer,
    /// `CONSUME` — consumes the action without a swing.
    Consume,
    /// `FAIL` — consumes the action, nothing happened.
    Fail,
    /// `PASS` — not handled, try the next handler.
    Pass,
    /// `TRY_WITH_EMPTY_HAND` — item had no effect; vanilla then tries `use_without_item`.
    TryEmptyHandInteraction,
}

impl InteractionResult {
    /// vanilla: consumesAction (Success and Fail)
    pub fn consumes_action(self) -> bool {
        matches!(self, InteractionResult::Success | InteractionResult::SuccessServer | InteractionResult::Consume | InteractionResult::Fail)
    }
}

/// vanilla `BlockHitResult` as the server sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockHit {
    pub pos: BlockPos,
    pub face: Direction,
    /// absolute click location
    pub location: Vec3,
    pub inside: bool,
}

/// Who touches a block in entity hooks (`entity_inside`, `step_on`, `fall_on`).
pub enum EntityRef<'e> {
    /// An entity taken out of the store for its tick (its type is `base.kind`).
    Entity(&'e mut crate::entity::EntityBase),
    /// A player, by index into `ctx.players`.
    Player(usize),
}

/// vanilla `BlockBehaviour` + `Block` methods. Defaults are vanilla's defaults. Implementations
/// are stateless and shared by every block of a class; per-block data comes from `state`.
#[allow(unused_variables)]
pub trait BlockBehaviour: Send + Sync {
    /// Readable name for logs/tests (the vanilla class name).
    fn class_name(&self) -> &'static str;

    // ---- placement -------------------------------------------------------------------------
    /// vanilla: Block.getStateForPlacement (`None` = cannot be placed here)
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    /// vanilla: BlockBehaviour.canSurvive
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        true
    }
    /// vanilla: BlockBehaviour.canBeReplaced(state, BlockPlaceContext)
    fn can_be_replaced(&self, state: BlockState, place: &PlaceContext) -> bool {
        // vanilla default: replaceable && (item empty || not the same block item)
        state.is_replaceable() && (place.item.is_empty() || place::item_block(&place.item) != Some(state.block()))
    }
    /// vanilla: Block.setPlacedBy (after a player placed the block)
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: Option<usize>, item: &crate::item::ItemStack) {}

    // ---- updates -----------------------------------------------------------------------------
    /// vanilla: BlockBehaviour.updateShape — the new state given a neighbour change in `dir`.
    #[allow(clippy::too_many_arguments)]
    fn update_shape(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        dir: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        state
    }
    /// vanilla: BlockBehaviour.updateIndirectNeighbourShapes (redstone wire, ...)
    fn update_indirect_neighbour_shapes(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, flags: i32, limit: i32) {}
    /// vanilla: BlockBehaviour.neighborChanged
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        changed: Block,
        orientation: Option<Orientation>,
        moved_by_piston: bool,
    ) {
    }
    /// vanilla: BlockBehaviour.onPlace
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, moved_by_piston: bool) {}
    /// vanilla: BlockBehaviour.affectNeighborsAfterRemoval (26.3 replacement of onRemove)
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {}

    // ---- ticking -----------------------------------------------------------------------------
    /// vanilla: BlockBehaviour.tick (scheduled tick)
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {}
    /// vanilla: BlockBehaviour.randomTick (default: nothing; only called if randomly ticking)
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {}
    /// vanilla: BlockBehaviour.isRandomlyTicking (default: the block's `randomTicks()` property)
    fn is_randomly_ticking(&self, state: BlockState) -> bool {
        state.is_randomly_ticking()
    }
    /// vanilla: BlockBehaviour.triggerEvent (block events, e.g. chest lid, note block)
    fn trigger_event(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, b0: i32, b1: i32) -> bool {
        false
    }

    // ---- interaction -------------------------------------------------------------------------
    /// vanilla: BlockBehaviour.useWithoutItem
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, hit: &BlockHit) -> InteractionResult {
        InteractionResult::Pass
    }
    /// vanilla: BlockBehaviour.useItemOn
    #[allow(clippy::too_many_arguments)]
    fn use_item_on(
        &self,
        item: &crate::item::ItemStack,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        player: usize,
        main_hand: bool,
        hit: &BlockHit,
    ) -> InteractionResult {
        InteractionResult::TryEmptyHandInteraction
    }
    /// vanilla: BlockBehaviour.attack (left click start)
    fn attack(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize) {}
    /// vanilla: Block.playerWillDestroy — destroy particles/sound (level event 2001) for
    /// everyone but the breaker; returns the state actually destroyed. Overrides that add
    /// behaviour call [`player_will_destroy_default`] like vanilla's `super` call.
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        player_will_destroy_default(ctx, pos, state, player)
    }
    /// vanilla: Block.destroy (after a player removed it)
    fn destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {}
    /// vanilla: Block.playerDestroy — after a survival player broke the block with a tool that
    /// can harvest it (stats / exhaustion are agent A's): the drops, with the block entity as it
    /// was before removal.
    #[allow(clippy::too_many_arguments)]
    fn player_destroy(
        &self,
        ctx: &mut Ctx,
        player: usize,
        pos: BlockPos,
        state: BlockState,
        block_entity: Option<(String, mc_nbt::Compound)>,
        tool: &crate::item::ItemStack,
    ) {
        behaviours::drop_resources_with(ctx, state, pos, block_entity, tool, Some(player));
    }

    // ---- entities ------------------------------------------------------------------------------
    /// vanilla: BlockBehaviour.entityInside
    fn entity_inside(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: EntityRef<'_>) {}
    /// vanilla: Block.stepOn
    fn step_on(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, entity: EntityRef<'_>) {}
    /// vanilla: Block.fallOn — default `entity.causeFallDamage(fallDistance, 1.0, fall)` (agent A:
    /// `entity::living::cause_fall_damage_ref`; overrides call it with their own multiplier).
    fn fall_on(&self, ctx: &mut Ctx, state: BlockState, pos: BlockPos, entity: EntityRef<'_>, fall_distance: f64) {
        crate::entity::living::cause_fall_damage_ref(ctx, entity, fall_distance, 1.0);
    }

    // ---- shapes ----------------------------------------------------------------------------------
    /// Whether `collision_shape` is overridden (lets collision skip the virtual call).
    fn has_custom_collision(&self) -> bool {
        false
    }
    /// vanilla: BlockBehaviour.getCollisionShape(state, level, pos, context)
    fn collision_shape(&self, state: BlockState, pos: BlockPos, cctx: &CollisionContext) -> Placed {
        crate::physics::shape::default_collision(state, pos.x, pos.y, pos.z)
    }

    // ---- redstone / comparators ------------------------------------------------------------------
    /// vanilla: BlockBehaviour.isSignalSource
    fn is_signal_source(&self, state: BlockState) -> bool {
        false
    }
    /// vanilla (26.3): BlockBehaviour.ownSignal — the source's own power level
    fn own_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> i32 {
        0
    }
    /// vanilla: BlockBehaviour.getSignal(state, level, pos, direction) (default: own signal)
    fn signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        self.own_signal(state, ctx, pos)
    }
    /// vanilla: BlockBehaviour.getDirectSignal
    fn direct_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        0
    }
    /// vanilla: BlockBehaviour.shouldRedstoneWireConnectTo (`dir` = from the wire's side, `None`
    /// for the diagonal up/down checks)
    fn should_redstone_wire_connect_to(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Option<Direction>) -> bool {
        self.is_signal_source(state) && dir.is_some()
    }
    /// vanilla: BlockBehaviour.hasAnalogOutputSignal
    fn has_analog_output_signal(&self, state: BlockState) -> bool {
        false
    }
    /// vanilla: BlockBehaviour.getAnalogOutputSignal
    fn analog_output_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        0
    }

    // ---- bonemeal (vanilla `BonemealableBlock`; called only for blocks implementing it, see
    // [`bonemeal::is_bonemealable`]) ----------------------------------------------------------
    /// vanilla: BonemealableBlock.isValidBonemealTarget
    fn is_valid_bonemeal_target(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, source: bonemeal::Source) -> bool {
        false
    }
    /// vanilla: BonemealableBlock.isBonemealSuccess (draws from the level random)
    fn is_bonemeal_success(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, source: bonemeal::Source) -> bool {
        false
    }
    /// vanilla: BonemealableBlock.performBonemeal
    fn perform_bonemeal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, source: bonemeal::Source) {}

    // ---- drops -------------------------------------------------------------------------------------
    /// vanilla: Block.getDrops — the block's loot table (agent C's engine, `loot::world`), with
    /// the block entity still in the level if there is one.
    fn drops(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, tool: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        crate::loot::world::block_drops(ctx, pos, state, tool, None, None)
    }
    /// Whether `drops` is overridden with something other than the loot table (lets
    /// [`behaviours::drop_resources_with`] pass the breaker and a captured block entity to the
    /// loot table otherwise).
    fn custom_drops(&self) -> bool {
        false
    }
}

/// vanilla `Block.playerWillDestroy` body (piglin anger for `guarded_by_piglins` blocks and
/// the block-destroy game event are agent A's).
pub fn player_will_destroy_default(ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
    ctx.level_event(Some(player), 2001, pos, state.0 as i32);
    state
}

/// vanilla `ServerLevel.tickFluid` → `FluidState.tick` (`FlowingFluid.tick`), see [`crate::fluid`].
pub fn fluid_tick(ctx: &mut Ctx, pos: BlockPos, _state: BlockState, kind: crate::ticks::FluidType) {
    crate::fluid::tick_fluid(ctx, pos, kind);
}

/// vanilla `ServerLevel.tickChunk`: `FluidState.randomTick` after the block's random tick (lava
/// fire spread). Vanilla runs it for every randomly ticking fluid state, so lava *blocks* tick
/// their fluid twice per selection (once via `LiquidBlock.randomTick`).
pub fn fluid_random_tick(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    if crate::fluid::fluid_state(state).kind.is_randomly_ticking() {
        crate::fluid::lava_random_tick(ctx, pos);
    }
}

/// Collision shape of a state at a position (behaviour override or the mc-data shape).
pub fn collision_shape(state: BlockState, pos: BlockPos, cctx: &CollisionContext) -> Placed {
    if has_custom_collision(state) {
        behaviour(state.block()).collision_shape(state, pos, cctx)
    } else {
        crate::physics::shape::default_collision(state, pos.x, pos.y, pos.z)
    }
}

/// vanilla `Block.UPDATE_SHAPE_ORDER`.
pub const UPDATE_SHAPE_ORDER: [Direction; 6] =
    [Direction::West, Direction::East, Direction::North, Direction::South, Direction::Down, Direction::Up];

/// vanilla `Direction.Plane.HORIZONTAL` order (north, east, south, west).
pub const HORIZONTAL: [Direction; 4] = [Direction::North, Direction::East, Direction::South, Direction::West];

/// Property helpers on block states (vanilla `BlockState.getValue/setValue/hasProperty`).
pub trait StateExt {
    fn has_prop(self, name: &str) -> bool;
    fn bool_prop(self, name: &str) -> bool;
    fn with_bool(self, name: &str, v: bool) -> BlockState;
    fn with_prop(self, name: &str, v: &str) -> BlockState;
    fn int_prop(self, name: &str) -> Option<i32>;
    fn is(self, block: Block) -> bool;
}

impl StateExt for BlockState {
    fn has_prop(self, name: &str) -> bool {
        self.block().properties().any(|p| p.name == name)
    }
    fn bool_prop(self, name: &str) -> bool {
        self.get(name) == Some("true")
    }
    fn with_bool(self, name: &str, v: bool) -> BlockState {
        self.with(name, if v { "true" } else { "false" }).unwrap_or(self)
    }
    fn with_prop(self, name: &str, v: &str) -> BlockState {
        self.with(name, v).unwrap_or(self)
    }
    fn int_prop(self, name: &str) -> Option<i32> {
        self.get(name).and_then(|v| v.parse().ok())
    }
    fn is(self, block: Block) -> bool {
        self.block() == block
    }
}

/// `Block` by name, panicking only for typos in vanilla names (startup-time constants).
pub fn block(name: &str) -> Block {
    Block::from_name(name).unwrap_or_else(|| panic!("unknown vanilla block {name}"))
}
