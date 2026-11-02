//! Block behaviours of the menu blocks (vanilla `AnvilBlock`, `EnchantingTableBlock`,
//! `GrindstoneBlock`, `StonecutterBlock`, `LoomBlock`, `CartographyTableBlock`,
//! `SmithingTableBlock`, `AbstractFurnaceBlock`, `BrewingStandBlock`, `BeaconBlock`,
//! `BarrelBlock`, `ShulkerBoxBlock`, `HopperBlock`, `DispenserBlock`, `CrafterBlock`,
//! `LecternBlock`): placement state, `useWithoutItem` (open the menu + interaction stat),
//! comparator output. Bound in `block::behaviours::bindings` (agent C entries).
//!
//! Block-side mechanics that are agent B's (hopper transfer, dispensing, crafter crafting,
//! shulker lid animation) are not implemented here.
//!
//! OWNERSHIP: agent C.

use mc_data::{Block, BlockState};
use mc_protocol::Component;
use mc_protocol::types::{BlockPos, Direction};

use super::chest::{container_title, open_menu};
use super::{ContainerType, Menu};
use crate::block::shapes::DirExt as _;
use crate::block::{BlockBehaviour, BlockHit, InteractionResult, PlaceContext};
use crate::game::ctx::Ctx;
use crate::recipe::CookingKind;

fn with_facing(b: Block, d: Direction) -> Option<BlockState> {
    Some(b.default_state().with("facing", d.name()).unwrap_or(b.default_state()))
}

fn stat(ctx: &mut Ctx, player: usize, id: &str) {
    crate::advancement::stats::award_custom(ctx, player, id, 1);
}

/// Open a menu bound to `pos` (vanilla `player.openMenu(state.getMenuProvider(level, pos))`).
fn open(ctx: &mut Ctx, player: usize, title: Component, make: impl FnOnce(&mut Ctx, i32) -> Menu) -> bool {
    open_menu(ctx, player, title, |ctx, id| Some(make(ctx, id))).is_some()
}

fn analog_container(ctx: &Ctx, pos: BlockPos) -> i32 {
    super::redstone_signal_from_block_entity(ctx, pos)
}

// ---- anvil ---------------------------------------------------------------------------------------

/// vanilla `AnvilBlock` (a `FallingBlock`)
pub struct Anvil;
pub static ANVIL: Anvil = Anvil;
impl BlockBehaviour for Anvil {
    fn class_name(&self) -> &'static str {
        "AnvilBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.horizontal_direction().clock_wise())
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, moved: bool) {
        crate::block::behaviours::gravity::FALLING.on_place(state, ctx, pos, old, moved);
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, np: BlockPos, n: BlockState) -> BlockState {
        crate::block::behaviours::gravity::FALLING.update_shape(state, ctx, pos, dir, np, n)
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        crate::block::behaviours::gravity::FALLING.tick(state, ctx, pos);
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, Component::translatable("container.repair", vec![]), |_, id| super::combiner::anvil_menu(id, pos));
        stat(ctx, player, "minecraft:interact_with_anvil");
        InteractionResult::Success
    }
}

// ---- simple work stations ---------------------------------------------------------------------------

/// vanilla `EnchantingTableBlock`
pub struct EnchantingTable;
pub static ENCHANTING_TABLE: EnchantingTable = EnchantingTable;
impl BlockBehaviour for EnchantingTable {
    fn class_name(&self) -> &'static str {
        "EnchantingTableBlock"
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        let title = container_title(ctx, pos, "container.enchant");
        let seed = super::enchanting::player_seed(ctx, player);
        open(ctx, player, title, |_, id| super::enchanting::enchanting_menu(id, pos, seed));
        InteractionResult::Success
    }
}

/// vanilla `GrindstoneBlock` (`FaceAttachedHorizontalDirectionalBlock` placement; survives anywhere)
pub struct Grindstone;
pub static GRINDSTONE: Grindstone = Grindstone;
impl BlockBehaviour for Grindstone {
    fn class_name(&self) -> &'static str {
        "GrindstoneBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        // vanilla FaceAttachedHorizontalDirectionalBlock.getStateForPlacement: the first nearest
        // looking direction whose state survives (GrindstoneBlock.canSurvive is always true)
        let d = place.nearest_looking_directions()[0];
        let s = b.default_state();
        Some(match d {
            Direction::Up => s.with("face", "ceiling").and_then(|s| s.with("facing", place.horizontal_direction().name())).unwrap_or(s),
            Direction::Down => s.with("face", "floor").and_then(|s| s.with("facing", place.horizontal_direction().name())).unwrap_or(s),
            _ => s.with("face", "wall").and_then(|s| s.with("facing", d.opposite().name())).unwrap_or(s),
        })
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, Component::translatable("container.grindstone_title", vec![]), |_, id| super::station::grindstone_menu(id, pos));
        stat(ctx, player, "minecraft:interact_with_grindstone");
        InteractionResult::Success
    }
}

/// vanilla `StonecutterBlock`
pub struct Stonecutter;
pub static STONECUTTER: Stonecutter = Stonecutter;
impl BlockBehaviour for Stonecutter {
    fn class_name(&self) -> &'static str {
        "StonecutterBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.horizontal_direction().opposite())
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, Component::translatable("container.stonecutter", vec![]), |_, id| super::station::stonecutter_menu(id, pos));
        stat(ctx, player, "minecraft:interact_with_stonecutter");
        InteractionResult::Success
    }
}

/// vanilla `LoomBlock`
pub struct Loom;
pub static LOOM: Loom = Loom;
impl BlockBehaviour for Loom {
    fn class_name(&self) -> &'static str {
        "LoomBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.horizontal_direction().opposite())
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, Component::translatable("container.loom", vec![]), |_, id| super::station::loom_menu(id, pos));
        stat(ctx, player, "minecraft:interact_with_loom");
        InteractionResult::Success
    }
}

/// vanilla `CartographyTableBlock`
pub struct CartographyTable;
pub static CARTOGRAPHY_TABLE: CartographyTable = CartographyTable;
impl BlockBehaviour for CartographyTable {
    fn class_name(&self) -> &'static str {
        "CartographyTableBlock"
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, Component::translatable("container.cartography_table", vec![]), |_, id| {
            super::station::cartography_menu(id, pos)
        });
        stat(ctx, player, "minecraft:interact_with_cartography_table");
        InteractionResult::Success
    }
}

/// vanilla `SmithingTableBlock` (a `CraftingTableBlock` with its own menu)
pub struct SmithingTable;
pub static SMITHING_TABLE: SmithingTable = SmithingTable;
impl BlockBehaviour for SmithingTable {
    fn class_name(&self) -> &'static str {
        "SmithingTableBlock"
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, Component::translatable("container.upgrade", vec![]), |_, id| super::combiner::smithing_menu(id, pos));
        stat(ctx, player, "minecraft:interact_with_smithing_table");
        InteractionResult::Success
    }
}

/// vanilla `BeaconBlock`
pub struct Beacon;
pub static BEACON: Beacon = Beacon;
impl BlockBehaviour for Beacon {
    fn class_name(&self) -> &'static str {
        "BeaconBlock"
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if ctx.level.block_entity(pos).and_then(|be| be.logic_as::<super::beacon::BeaconBlockEntity>()).is_some() {
            let title = container_title(ctx, pos, "container.beacon");
            if super::chest::can_unlock(ctx, player, pos, &title) {
                open(ctx, player, title, |_, id| super::beacon::beacon_menu(id, pos));
                stat(ctx, player, "minecraft:interact_with_beacon");
            }
        }
        InteractionResult::Success
    }
}

// ---- block-entity containers ---------------------------------------------------------------------

fn furnace_kind(b: Block) -> CookingKind {
    match b.name() {
        "minecraft:blast_furnace" => CookingKind::Blasting,
        "minecraft:smoker" => CookingKind::Smoking,
        _ => CookingKind::Smelting,
    }
}

/// vanilla `AbstractFurnaceBlock` (`FurnaceBlock`, `SmokerBlock`, `BlastFurnaceBlock`)
pub struct Furnace;
pub static FURNACE: Furnace = Furnace;
impl BlockBehaviour for Furnace {
    fn class_name(&self) -> &'static str {
        "AbstractFurnaceBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.horizontal_direction().opposite())
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        let kind = furnace_kind(state.block());
        if ctx.level.block_entity(pos).and_then(|be| be.logic_as::<crate::recipe::furnace::FurnaceBlockEntity>()).is_some() {
            let (key, s) = match kind {
                CookingKind::Blasting => ("container.blast_furnace", "minecraft:interact_with_blast_furnace"),
                CookingKind::Smoking => ("container.smoker", "minecraft:interact_with_smoker"),
                _ => ("container.furnace", "minecraft:interact_with_furnace"),
            };
            let title = container_title(ctx, pos, key);
            if super::chest::can_unlock(ctx, player, pos, &title) {
                open(ctx, player, title, |_, id| super::furnace::furnace_menu(id, kind, pos));
                stat(ctx, player, s);
            }
        }
        InteractionResult::Success
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        analog_container(ctx, pos)
    }
}

/// vanilla `BrewingStandBlock`
pub struct BrewingStand;
pub static BREWING_STAND: BrewingStand = BrewingStand;
impl BlockBehaviour for BrewingStand {
    fn class_name(&self) -> &'static str {
        "BrewingStandBlock"
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if ctx.level.block_entity(pos).and_then(|be| be.logic_as::<crate::recipe::brewing::BrewingStandBlockEntity>()).is_some() {
            let title = container_title(ctx, pos, "container.brewing");
            if super::chest::can_unlock(ctx, player, pos, &title) {
                open(ctx, player, title, |_, id| super::brewing::brewing_menu(id, pos));
                stat(ctx, player, "minecraft:interact_with_brewingstand");
            }
        }
        InteractionResult::Success
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        analog_container(ctx, pos)
    }
}

/// Open a [`super::container::ItemsBlockEntity`] container (vanilla `BaseContainerBlockEntity`
/// menu provider + `startOpen`).
fn open_items_container(ctx: &mut Ctx, player: usize, pos: BlockPos, ty: ContainerType, title_key: &str, stat_id: &str) {
    if ctx.level.block_entity(pos).and_then(|be| be.logic_as::<super::container::ItemsBlockEntity>()).is_none() {
        return;
    }
    let title = container_title(ctx, pos, title_key);
    if !super::chest::can_unlock(ctx, player, pos, &title) {
        return;
    }
    let opened = open_menu(ctx, player, title, |ctx, id| {
        super::container::start_open(ctx, pos, ty, player);
        Some(super::container::container_menu(id, ty, pos))
    });
    if opened.is_some() {
        stat(ctx, player, stat_id);
    }
}

/// vanilla `BarrelBlock`
pub struct Barrel;
pub static BARREL: Barrel = Barrel;
impl BlockBehaviour for Barrel {
    fn class_name(&self) -> &'static str {
        "BarrelBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.nearest_looking_direction().opposite())
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open_items_container(ctx, player, pos, ContainerType::Barrel, "container.barrel", "minecraft:open_barrel");
        // vanilla PiglinAi.angerNearbyPiglins (piglins are agent A's)
        InteractionResult::Success
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        analog_container(ctx, pos)
    }
}

/// vanilla `ShulkerBoxBlock` (lid obstruction check of `canOpen` is not modelled: the lid
/// animation and its collision box are block-side and not implemented)
pub struct ShulkerBox;
pub static SHULKER_BOX: ShulkerBox = ShulkerBox;
impl BlockBehaviour for ShulkerBox {
    fn class_name(&self) -> &'static str {
        "ShulkerBoxBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.clicked_face())
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open_items_container(ctx, player, pos, ContainerType::ShulkerBox, "container.shulkerBox", "minecraft:open_shulker_box");
        InteractionResult::Success
    }
    /// vanilla `ShulkerBoxBlock.triggerEvent` → block entity `triggerEvent(1, openCount)`
    fn trigger_event(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, b0: i32, _b1: i32) -> bool {
        b0 == 1 && ctx.level.block_entity(pos).is_some()
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        analog_container(ctx, pos)
    }
}

/// vanilla `HopperBlock` (placement, menu, comparator; item transfer is block-side)
pub struct Hopper;
pub static HOPPER: Hopper = Hopper;
impl BlockBehaviour for Hopper {
    fn class_name(&self) -> &'static str {
        "HopperBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let d = place.clicked_face().opposite();
        let d = if matches!(d, Direction::Up | Direction::Down) { Direction::Down } else { d };
        let s = b.default_state();
        Some(s.with("facing", d.name()).and_then(|s| s.with("enabled", "true")).unwrap_or(s))
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open_items_container(ctx, player, pos, ContainerType::Hopper, "container.hopper", "minecraft:inspect_hopper");
        InteractionResult::Success
    }
    /// vanilla HopperBlock.onPlace: checkPoweredState
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if old.block() != state.block() {
            hopper_check_powered(ctx, pos, state);
        }
    }
    /// vanilla HopperBlock.entityInside → HopperBlockEntity.entityInside (item entities only;
    /// runs from the entity's pending queue with access to its stack)
    fn entity_inside(&self, _state: BlockState, _ctx: &mut Ctx, pos: BlockPos, entity: crate::block::EntityRef<'_>) {
        if let crate::block::EntityRef::Entity(e) = entity
            && e.kind == crate::entity::types::kind("minecraft:item")
        {
            e.pending.push(crate::entity::Pending::HopperInside(pos));
        }
    }
    /// vanilla HopperBlock.neighborChanged: checkPoweredState
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        _changed: Block,
        _o: Option<crate::block::Orientation>,
        _moved: bool,
    ) {
        hopper_check_powered(ctx, pos, state);
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        analog_container(ctx, pos)
    }
}

/// vanilla `HopperBlock.checkPoweredState`: enabled unless powered.
fn hopper_check_powered(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let on = !ctx.has_neighbor_signal(pos);
    if on != crate::block::props::ENABLED.bool(state) {
        ctx.set_block(pos, crate::block::props::ENABLED.with_bool(state, on), crate::block::flags::UPDATE_CLIENTS);
    }
}

/// vanilla `DispenserBlock` / `DropperBlock` (placement, menu, comparator; dispensing is block-side)
pub struct Dispenser;
pub static DISPENSER: Dispenser = Dispenser;
impl BlockBehaviour for Dispenser {
    fn class_name(&self) -> &'static str {
        "DispenserBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        with_facing(b, place.nearest_looking_direction().opposite())
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        let (key, s) = if state.block().name() == "minecraft:dropper" {
            ("container.dropper", "minecraft:inspect_dropper")
        } else {
            ("container.dispenser", "minecraft:inspect_dispenser")
        };
        open_items_container(ctx, player, pos, ContainerType::Dispenser, key, s);
        InteractionResult::Success
    }
    /// vanilla DispenserBlock.neighborChanged (trigger → 4-tick scheduled tick)
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        _changed: Block,
        _o: Option<crate::block::Orientation>,
        _moved: bool,
    ) {
        crate::block::dispenser::neighbor_changed(ctx, pos, state);
    }
    /// vanilla DispenserBlock.tick → dispenseFrom (DropperBlock.dispenseFrom for droppers)
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        crate::block::dispenser::tick(ctx, pos, state);
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        analog_container(ctx, pos)
    }
}

/// vanilla `CrafterBlock` (placement, menu, comparator; redstone crafting is block-side)
pub struct Crafter;
pub static CRAFTER: Crafter = Crafter;
impl BlockBehaviour for Crafter {
    fn class_name(&self) -> &'static str {
        "CrafterBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        // vanilla CrafterBlock.getStateForPlacement: FrontAndTop orientation, TRIGGERED from power
        let front = place.nearest_looking_direction().opposite();
        let top = match front {
            Direction::Down => place.horizontal_direction().opposite(),
            Direction::Up => place.horizontal_direction(),
            _ => Direction::Up,
        };
        let s = b.default_state();
        let name = format!("{}_{}", front.name(), top.name());
        let s = s.with("orientation", &name).unwrap_or(s);
        let triggered = ctx.has_neighbor_signal(place.clicked_pos());
        Some(crate::block::props::TRIGGERED.with_bool(s, triggered))
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _player: Option<usize>, _item: &crate::item::ItemStack) {
        crate::block::crafter::set_placed_by(ctx, pos, state);
    }
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        _changed: Block,
        _o: Option<crate::block::Orientation>,
        _moved: bool,
    ) {
        crate::block::crafter::neighbor_changed(ctx, pos, state);
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        crate::block::crafter::dispense_from(ctx, pos, state);
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if ctx.level.block_entity(pos).and_then(|be| be.logic_as::<super::crafter::CrafterBlockEntity>()).is_some() {
            let title = container_title(ctx, pos, "container.crafter");
            if super::chest::can_unlock(ctx, player, pos, &title) {
                open_menu(ctx, player, title, |ctx, id| {
                    let m = super::crafter::crafter_menu(id, pos);
                    super::crafter::sync_disabled(&m, ctx);
                    super::crafter::refresh_recipe_result(&m, ctx);
                    Some(m)
                });
            }
        }
        InteractionResult::Success
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        super::crafter::redstone_signal(ctx, pos)
    }
}

/// vanilla `LecternBlock` (placement, menu with a book, page signal; placing books from the
/// hand, `LecternBlock.tryPlaceBook`, is item use)
pub struct Lectern;
pub static LECTERN: Lectern = Lectern;
impl BlockBehaviour for Lectern {
    fn class_name(&self) -> &'static str {
        "LecternBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        // vanilla: HAS_BOOK only for game-master players placing an item with block entity data
        let s = with_facing(b, place.horizontal_direction().opposite())?;
        Some(s.with("has_book", "false").unwrap_or(s))
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if state.get("has_book") == Some("true") {
            let title = Component::translatable("container.lectern", vec![]);
            open(ctx, player, title, |_, id| super::lectern::lectern_menu(id, pos));
            stat(ctx, player, "minecraft:interact_with_lectern");
        }
        InteractionResult::Success
    }
    fn use_item_on(
        &self,
        item: &crate::item::ItemStack,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        player: usize,
        main_hand: bool,
        _hit: &BlockHit,
    ) -> InteractionResult {
        if state.get("has_book") == Some("true") {
            return InteractionResult::TryEmptyHandInteraction;
        }
        if crate::item::resources::get().item_in_tag("minecraft:lectern_books", item.item) {
            // vanilla LecternBlock.tryPlaceBook
            let mut book = item.copy_with_count(1);
            if let Some(be) = ctx.level.block_entity_mut(pos).and_then(|be| be.logic_as_mut::<super::lectern::LecternBlockEntity>()) {
                be.set_book(std::mem::take(&mut book));
            }
            if let Some(s) = state.with("has_book", "true") {
                ctx.set_block(pos, s, 3);
                ctx.update_neighbors_at(BlockPos::new(pos.x, pos.y - 1, pos.z), s.block());
            }
            ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
            ctx.play_block_sound(None, pos, "minecraft:item.book.put", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
            crate::item::use_item::consume_held(ctx, player, main_hand, 1);
            stat(ctx, player, "minecraft:interact_with_lectern");
            return InteractionResult::Success;
        }
        InteractionResult::TryEmptyHandInteraction
    }
    /// vanilla `LecternBlock.tick`: end of the page-turn pulse
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if let Some(s) = state.with("powered", "false") {
            ctx.set_block(pos, s, 3);
            ctx.update_neighbors_at(BlockPos::new(pos.x, pos.y - 1, pos.z), s.block());
        }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, _dir: Direction) -> i32 {
        if state.get("powered") == Some("true") { 15 } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if dir == Direction::Up && state.get("powered") == Some("true") { 15 } else { 0 }
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        if state.get("has_book") != Some("true") {
            return 0;
        }
        ctx.level
            .block_entity(pos)
            .and_then(|be| be.logic_as::<super::lectern::LecternBlockEntity>())
            .map(|l| l.redstone_signal())
            .unwrap_or(0)
    }
}

/// The agent C entries for `block::behaviours::bindings`.
pub fn bindings() -> Vec<(&'static str, &'static dyn BlockBehaviour)> {
    vec![
        ("AnvilBlock", &ANVIL),
        ("EnchantingTableBlock", &ENCHANTING_TABLE),
        ("GrindstoneBlock", &GRINDSTONE),
        ("StonecutterBlock", &STONECUTTER),
        ("LoomBlock", &LOOM),
        ("CartographyTableBlock", &CARTOGRAPHY_TABLE),
        ("SmithingTableBlock", &SMITHING_TABLE),
        ("BeaconBlock", &BEACON),
        ("AbstractFurnaceBlock", &FURNACE),
        ("BrewingStandBlock", &BREWING_STAND),
        ("BarrelBlock", &BARREL),
        ("ShulkerBoxBlock", &SHULKER_BOX),
        ("HopperBlock", &HOPPER),
        ("DispenserBlock", &DISPENSER),
        ("CrafterBlock", &CRAFTER),
        ("LecternBlock", &LECTERN),
    ]
}
