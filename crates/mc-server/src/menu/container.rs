//! Block-entity containers that open plain menus: barrel (`ChestMenu.threeRows`), shulker box
//! (`ShulkerBoxMenu`), hopper (`HopperMenu`), dispenser/dropper (`DispenserMenu`); writes into
//! block-entity containers (vanilla `Container.setItem` + `setChanged`).
//!
//! [`ItemsBlockEntity`] is the item list + opener count of those block entities while agent B
//! has no type of its own for them (hopper transfer and dispensing are B's block-side logic).
//!
//! OWNERSHIP: agent C.

use mc_data::BlockState;
use mc_nbt::Compound;
use mc_protocol::types::{BlockPos, Vec3};

use super::click::move_item_stack_to;
use super::{ContainerType, Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::block_entity::BlockEntityLogic;
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;

/// vanilla `BarrelBlockEntity` / `ShulkerBoxBlockEntity` / `HopperBlockEntity` /
/// `DispenserBlockEntity` item storage (`Items`) and `ContainerOpenersCounter.openCount`.
pub struct ItemsBlockEntity {
    pub items: Vec<ItemStack>,
    pub open_count: i32,
}

impl ItemsBlockEntity {
    pub fn with_size(n: usize) -> ItemsBlockEntity {
        ItemsBlockEntity { items: vec![ItemStack::EMPTY; n], open_count: 0 }
    }
    /// Container size of a block entity type this struct models.
    pub fn size_of(type_name: &str) -> Option<usize> {
        Some(match type_name {
            "minecraft:barrel" | "minecraft:shulker_box" => 27,
            "minecraft:dispenser" | "minecraft:dropper" => 9,
            "minecraft:hopper" => 5,
            _ => return None,
        })
    }
}

impl BlockEntityLogic for ItemsBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        let n = self.items.len();
        self.items = vec![ItemStack::EMPTY; n];
        crate::block_entity::chest::load_items(nbt, &mut self.items);
    }
    fn save(&self, out: &mut Compound) {
        crate::block_entity::chest::save_items(&self.items, out);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Items"]
    }
    fn container(&mut self) -> Option<&mut Vec<ItemStack>> {
        Some(&mut self.items)
    }
    fn container_ref(&self) -> Option<&Vec<ItemStack>> {
        Some(&self.items)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// vanilla `Container.setItem` + `setChanged` on the block entity at `pos` (furnaces reset
/// their cooking timer for a new ingredient, `AbstractFurnaceBlockEntity.setItem`).
pub fn set_block_entity_item(ctx: &mut Ctx, pos: BlockPos, s: usize, stack: ItemStack) {
    let mut stack = stack;
    stack.limit_size(stack.max_stack_size().min(99));
    if let Some(be) = ctx.level.block_entity_mut(pos) {
        if let Some(f) = be.logic_as_mut::<crate::recipe::furnace::FurnaceBlockEntity>() {
            if s < f.items.len() {
                let old = std::mem::replace(&mut f.items[s], stack.clone());
                crate::recipe::furnace::on_set_item(f, s, &old, &stack);
            }
        } else if let Some(c) = be.logic.container()
            && s < c.len()
        {
            c[s] = stack;
        }
    }
    // vanilla setChanged → chunk unsaved + comparator update
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    let state = ctx.block_state(pos);
    if !state.is_air() {
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
}

/// vanilla `Item.canFitInsideContainerItems` (shulker boxes cannot go into shulker boxes)
pub fn can_go_in_shulker_box(s: &ItemStack) -> bool {
    match crate::block::place::item_block(s) {
        Some(b) => !crate::block::registry::is_instance(b, "ShulkerBoxBlock"),
        None => true,
    }
}

/// The menu for a container block entity.
pub fn container_menu(container_id: i32, ty: ContainerType, pos: BlockPos) -> Menu {
    let (n, kind) = match ty {
        ContainerType::Barrel => (27, SlotKind::Normal),
        ContainerType::ShulkerBox => (27, SlotKind::Filter(Filter::ShulkerBox)),
        ContainerType::Hopper => (5, SlotKind::Normal),
        ContainerType::Dispenser => (9, SlotKind::Normal),
    };
    let mut slots: Vec<Slot> = (0..n).map(|i| Slot::be(pos, i, kind)).collect();
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Container { ty, pos }, slots)
}

fn items_be<'a>(ctx: &'a mut Ctx, pos: BlockPos) -> Option<&'a mut ItemsBlockEntity> {
    ctx.level.block_entity_mut(pos)?.logic_as_mut::<ItemsBlockEntity>()
}

/// vanilla barrel sound (`BarrelBlockEntity.playSound`: half a block towards the facing)
fn barrel_sound(ctx: &mut Ctx, pos: BlockPos, state: BlockState, sound: &str) {
    let (dx, dy, dz) = crate::block::behaviours::facing(state).map(|d| d.offset()).unwrap_or((0, 0, 0));
    let at = Vec3::new(pos.x as f64 + 0.5 + dx as f64 / 2.0, pos.y as f64 + 0.5 + dy as f64 / 2.0, pos.z as f64 + 0.5 + dz as f64 / 2.0);
    let pitch = ctx.level.random.next_float() * 0.1 + 0.9;
    ctx.play_sound(None, at, sound, sound_source::BLOCKS, 0.5, pitch);
}

/// vanilla `startOpen` of the container block entities (barrel: openers counter → `open`
/// property + sound; shulker box: block event 1 + sound; others: nothing).
pub fn start_open(ctx: &mut Ctx, pos: BlockPos, ty: ContainerType, player: usize) {
    if ctx.players[player].is_spectator() {
        return;
    }
    let Some(be) = items_be(ctx, pos) else { return };
    let prev = be.open_count;
    be.open_count += 1;
    let count = be.open_count;
    let state = ctx.block_state(pos);
    match ty {
        ContainerType::Barrel => {
            if prev == 0 {
                barrel_sound(ctx, pos, state, "minecraft:block.barrel.open");
                if let Some(s) = state.with("open", "true") {
                    ctx.set_block(pos, s, 3);
                }
                ctx.game_event(crate::block::game_event::CONTAINER_OPEN, pos, Some(crate::block::game_event::EventSource::Player(player)));
            }
        }
        ContainerType::ShulkerBox => {
            ctx.block_event(pos, state.block(), 1, count);
            if count == 1 {
                ctx.game_event(crate::block::game_event::CONTAINER_OPEN, pos, Some(crate::block::game_event::EventSource::Player(player)));
                let pitch = ctx.level.random.next_float() * 0.1 + 0.9;
                ctx.play_block_sound(None, pos, "minecraft:block.shulker_box.open", sound_source::BLOCKS, 0.5, pitch);
            }
        }
        ContainerType::Hopper | ContainerType::Dispenser => {}
    }
}

/// vanilla `stopOpen` (counterpart of [`start_open`])
pub fn stop_open(ctx: &mut Ctx, pos: BlockPos, ty: ContainerType, player: usize) {
    if ctx.players[player].is_spectator() {
        return;
    }
    let Some(be) = items_be(ctx, pos) else { return };
    be.open_count -= 1;
    let count = be.open_count;
    let state = ctx.block_state(pos);
    match ty {
        ContainerType::Barrel => {
            if count == 0 {
                barrel_sound(ctx, pos, state, "minecraft:block.barrel.close");
                if let Some(s) = state.with("open", "false") {
                    ctx.set_block(pos, s, 3);
                }
                ctx.game_event(crate::block::game_event::CONTAINER_CLOSE, pos, Some(crate::block::game_event::EventSource::Player(player)));
            }
        }
        ContainerType::ShulkerBox => {
            ctx.block_event(pos, state.block(), 1, count);
            if count <= 0 {
                ctx.game_event(crate::block::game_event::CONTAINER_CLOSE, pos, Some(crate::block::game_event::EventSource::Player(player)));
                let pitch = ctx.level.random.next_float() * 0.1 + 0.9;
                ctx.play_block_sound(None, pos, "minecraft:block.shulker_box.close", sound_source::BLOCKS, 0.5, pitch);
            }
        }
        ContainerType::Hopper | ContainerType::Dispenser => {}
    }
}

/// quickMoveStack of `ChestMenu` (barrel), `ShulkerBoxMenu`, `HopperMenu`, `DispenserMenu`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize, ty: ContainerType) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let n = match ty {
        ContainerType::Barrel | ContainerType::ShulkerBox => 27,
        ContainerType::Hopper => 5,
        ContainerType::Dispenser => 9,
    };
    let len = m.slots.len();
    let moved = if s < n {
        move_item_stack_to(m, ctx, player, &mut stack, n, len, true)
    } else {
        move_item_stack_to(m, ctx, player, &mut stack, 0, n, false)
    };
    if !moved {
        return ItemStack::EMPTY;
    }
    m.set(ctx, player, s, stack.clone());
    if ty == ContainerType::Dispenser {
        // vanilla DispenserMenu: nothing moved → EMPTY, else onTake
        if stack.count == clicked.count {
            return ItemStack::EMPTY;
        }
        super::click::on_take(m, ctx, player, s, &stack);
    }
    clicked
}

/// Block entity logic of the types modelled by agent C (`block_entity::logic_for` hook).
pub fn logic_for(type_name: &str) -> Option<Box<dyn BlockEntityLogic>> {
    if let Some(kind) = crate::recipe::furnace::FurnaceBlockEntity::kind_of(type_name) {
        return Some(Box::new(crate::recipe::furnace::FurnaceBlockEntity::new(kind)));
    }
    if type_name == "minecraft:hopper" {
        return Some(Box::new(crate::block_entity::hopper::HopperBlockEntity::default()));
    }
    if let Some(n) = ItemsBlockEntity::size_of(type_name) {
        return Some(Box::new(ItemsBlockEntity::with_size(n)));
    }
    Some(match type_name {
        "minecraft:brewing_stand" => Box::new(crate::recipe::brewing::BrewingStandBlockEntity::default()),
        "minecraft:beacon" => Box::new(super::beacon::BeaconBlockEntity::default()),
        "minecraft:crafter" => Box::new(super::crafter::CrafterBlockEntity::new()),
        "minecraft:lectern" => Box::new(super::lectern::LecternBlockEntity::new()),
        _ => return None,
    })
}

/// `preRemoveSideEffects` of agent C's block entities, before the generic container drop.
/// Returns `true` when the default (drop the contents) must not run.
pub fn pre_remove(ctx: &mut Ctx, pos: BlockPos) -> bool {
    let Some(be) = ctx.level.block_entity_mut(pos) else { return false };
    if be.type_name() == "minecraft:shulker_box" {
        // vanilla ShulkerBoxBlockEntity: contents leave with the item (loot table `contents`)
        return true;
    }
    if let Some(f) = be.logic_as_mut::<crate::recipe::furnace::FurnaceBlockEntity>() {
        // vanilla AbstractFurnaceBlockEntity.preRemoveSideEffects → getRecipesToAwardAndPopExperience
        let used = std::mem::take(&mut f.recipes_used);
        let at = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
        crate::recipe::furnace::pop_experience(ctx, &used, at);
    }
    false
}
