//! vanilla `CrafterMenu` (`CrafterSlot`, `NonInteractiveResultSlot` preview) over the
//! `CrafterBlockEntity` storage (items, `disabled_slots`, `triggered`,
//! `crafting_ticks_remaining`). The redstone crafting itself (`CrafterBlock.dispenseFrom`) is
//! block-side and not implemented yet.
//!
//! Slots: crafter 0..9, inventory 9..45, preview 45 (menu-local). Data: 9 slot states + triggered.
//!
//! OWNERSHIP: agent C.

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::BlockPos;

use super::click::move_item_stack_to;
use super::{Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::block_entity::BlockEntityLogic;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `CrafterBlockEntity` data
#[derive(Default)]
pub struct CrafterBlockEntity {
    pub items: Vec<ItemStack>,
    pub disabled: [bool; 9],
    pub triggered: bool,
    pub crafting_ticks_remaining: i32,
}

impl CrafterBlockEntity {
    pub fn new() -> CrafterBlockEntity {
        CrafterBlockEntity { items: vec![ItemStack::EMPTY; 9], ..Default::default() }
    }
    /// vanilla `slotCanBeDisabled`
    fn slot_can_be_disabled(&self, slot: i32) -> bool {
        (0..9).contains(&slot) && self.items[slot as usize].is_empty()
    }
    /// vanilla `CrafterBlockEntity.setSlotState`
    pub fn set_slot_state(&mut self, slot: i32, enabled: bool) -> bool {
        if !self.slot_can_be_disabled(slot) {
            return false;
        }
        self.disabled[slot as usize] = !enabled;
        true
    }
    pub fn data(&self) -> [i32; 10] {
        let mut d = [0; 10];
        for (i, v) in self.disabled.iter().enumerate() {
            d[i] = *v as i32;
        }
        d[9] = self.triggered as i32;
        d
    }
}

impl BlockEntityLogic for CrafterBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.crafting_ticks_remaining = nbt.get("crafting_ticks_remaining").and_then(|v| v.as_i32()).unwrap_or(0);
        self.items = vec![ItemStack::EMPTY; 9];
        crate::block_entity::chest::load_items(nbt, &mut self.items);
        self.disabled = [false; 9];
        if let Some(Tag::IntArray(v)) = nbt.get("disabled_slots") {
            for &i in v {
                if self.slot_can_be_disabled(i) {
                    self.disabled[i as usize] = true;
                }
            }
        }
        self.triggered = nbt.get("triggered").and_then(|v| v.as_i32()).unwrap_or(0) == 1;
    }
    fn save(&self, out: &mut Compound) {
        out.insert("crafting_ticks_remaining".into(), Tag::Int(self.crafting_ticks_remaining));
        crate::block_entity::chest::save_items(&self.items, out);
        let d: Vec<i32> = (0..9).filter(|&i| self.disabled[i as usize]).collect();
        out.insert("disabled_slots".into(), Tag::IntArray(d));
        out.insert("triggered".into(), Tag::Int(self.triggered as i32));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["crafting_ticks_remaining", "Items", "disabled_slots", "triggered"]
    }
    fn ticks(&self, _state: BlockState) -> bool {
        true
    }
    /// vanilla `CrafterBlockEntity.serverTick`
    fn tick(&mut self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
        let remaining = self.crafting_ticks_remaining - 1;
        if remaining < 0 {
            return;
        }
        self.crafting_ticks_remaining = remaining;
        if remaining == 0
            && let Some(s) = state.with("crafting", "false")
        {
            ctx.set_block(pos, s, 3);
        }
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

fn crafter<'a>(ctx: &'a Ctx, pos: BlockPos) -> Option<&'a CrafterBlockEntity> {
    ctx.level.block_entity(pos)?.logic_as::<CrafterBlockEntity>()
}

pub fn data(ctx: &Ctx, pos: BlockPos) -> [i32; 10] {
    crafter(ctx, pos).map(|c| c.data()).unwrap_or([0; 10])
}

/// vanilla `CrafterMenu(containerId, inventory, container, data)`
pub fn crafter_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots: Vec<Slot> = (0..9).map(|i| Slot::be(pos, i, SlotKind::Filter(Filter::Crafter))).collect();
    standard_inventory_slots(&mut slots);
    slots.push(Slot::local(0, SlotKind::Display));
    Menu::new(container_id, MenuKind::Crafter { pos }, slots)
}

/// Mirror the block entity's disabled slots into the menu (vanilla reads the live data).
pub fn sync_disabled(m: &Menu, ctx: &Ctx) {
    if let MenuKind::Crafter { pos } = m.kind {
        m.state.borrow_mut().crafter_disabled = crafter(ctx, pos).map(|c| c.disabled).unwrap_or([false; 9]);
    }
}

/// vanilla `CrafterMenu.refreshRecipeResult` (the preview slot; also its `slotChanged` listener)
pub fn refresh_recipe_result(m: &Menu, ctx: &Ctx) {
    let MenuKind::Crafter { pos } = m.kind else { return };
    let items: Vec<ItemStack> = crafter(ctx, pos).map(|c| c.items.clone()).unwrap_or_default();
    if items.len() != 9 {
        return;
    }
    let input = crate::recipe::CraftingInput::of_positioned(3, 3, &items).input;
    let res = crate::item::resources::get();
    let out = res
        .recipes
        .crafting_recipe_for(&input, None)
        .map(|r| crate::recipe::crafting_assemble(r, &input, &res))
        .unwrap_or(ItemStack::EMPTY);
    m.set_local_raw(0, out);
}

/// ServerboundContainerSlotStateChangedPacket → `CrafterBlockEntity.setSlotState` (+ setChanged)
pub fn set_slot_state(m: &Menu, ctx: &mut Ctx, player: usize, slot: i32, enabled: bool) {
    let MenuKind::Crafter { pos } = m.kind else { return };
    let changed = ctx
        .level
        .block_entity_mut(pos)
        .and_then(|be| be.logic_as_mut::<CrafterBlockEntity>())
        .is_some_and(|c| c.set_slot_state(slot, enabled));
    if changed {
        ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
        let state = ctx.block_state(pos);
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    sync_disabled(m, ctx);
    let _ = player;
}

/// vanilla `CrafterBlockEntity.getRedstoneSignal` (filled or disabled slots)
pub fn redstone_signal(ctx: &Ctx, pos: BlockPos) -> i32 {
    crafter(ctx, pos).map(|c| (0..9).filter(|&i| !c.items[i].is_empty() || c.disabled[i]).count() as i32).unwrap_or(0)
}

/// vanilla `CrafterMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    if s >= 45 {
        return ItemStack::EMPTY;
    }
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let ok = if s < 9 {
        move_item_stack_to(m, ctx, player, &mut stack, 9, 45, true)
    } else {
        move_item_stack_to(m, ctx, player, &mut stack, 0, 9, false)
    };
    if !ok {
        return ItemStack::EMPTY;
    }
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    super::click::on_take(m, ctx, player, s, &stack);
    clicked
}
