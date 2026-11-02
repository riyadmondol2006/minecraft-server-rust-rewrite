//! Crafting in menus: vanilla `CraftingMenu.slotChangedCraftingGrid`, `ResultSlot` (`onTake`
//! remainders, `removeCount`), `ResultContainer.setRecipeUsed`, the crafting table menu
//! (`CraftingMenu`) and its block (`CraftingTableBlock.useWithoutItem`).
//!
//! The inventory menu's 2×2 grid lives in `Player.inventory[1..5]` with the result at `[0]`; the
//! crafting table's 3×3 grid and result are menu-local (`Source::Local(0..10)`).
//!
//! OWNERSHIP: agent C.

use mc_data::BlockState;
use mc_protocol::Component;
use mc_protocol::packets::play;
use mc_protocol::types::BlockPos;

use super::{Menu, MenuKind, Slot, SlotKind, Source};
use crate::block::{BlockBehaviour, BlockHit, InteractionResult};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::recipe::{CraftingInput, crafting_assemble, crafting_remaining};

impl Menu {
    /// (grid width, grid slot indices in row order) of a crafting menu
    pub fn crafting_grid(&self) -> Option<(usize, std::ops::Range<usize>)> {
        match self.kind {
            MenuKind::Inventory => Some((2, 1..5)),
            MenuKind::Crafting { .. } => Some((3, 1..10)),
            _ => None,
        }
    }
    pub fn is_crafting_grid_slot(&self, i: usize) -> bool {
        self.crafting_grid().is_some_and(|(_, r)| r.contains(&i))
    }
    fn grid_items(&self, ctx: &Ctx, player: usize) -> Option<(usize, Vec<ItemStack>)> {
        let (w, r) = self.crafting_grid()?;
        Some((w, r.map(|i| self.get(ctx, player, i)).collect()))
    }
    /// Write the result slot without triggering grid recomputation.
    fn set_result_raw(&self, ctx: &mut Ctx, player: usize, s: ItemStack) {
        match self.slots[0].source {
            Source::Player(i) => ctx.players[player].inventory[i] = s.normalized(),
            Source::Local(i) => self.local.borrow_mut()[i] = s.normalized(),
            Source::BlockEntity(..) => {}
        }
    }
}

/// vanilla `ResultContainer.setRecipeUsed(player, recipe)`: with `limitedCrafting`, only known
/// recipes (or special ones) may be used.
fn set_recipe_used(m: &Menu, ctx: &Ctx, player: usize, r: &crate::recipe::Recipe) -> bool {
    if !r.is_special()
        && ctx.rule_bool("minecraft:limited_crafting")
        && !crate::advancement::recipe_book::knows(&ctx.players[player].profile.id, &r.id)
    {
        return false;
    }
    *m.recipe_used.borrow_mut() = Some(r.id.clone());
    true
}

/// vanilla `CraftingMenu.slotChangedCraftingGrid` (also used by `InventoryMenu.slotsChanged`)
pub fn slot_changed_crafting_grid(m: &Menu, ctx: &mut Ctx, player: usize) {
    let Some((w, items)) = m.grid_items(ctx, player) else { return };
    let h = items.len() / w;
    let input = CraftingInput::of_positioned(w, h, &items).input;
    let res = crate::item::resources::get();
    let mut result = ItemStack::EMPTY;
    if let Some(r) = res.recipes.crafting_recipe_for(&input, None)
        && set_recipe_used(m, ctx, player, r)
    {
        result = crafting_assemble(r, &input, &res);
    }
    m.set_result_raw(ctx, player, result.clone());
    m.set_remote_slot(0, result.clone());
    let state_id = m.increment_state_id();
    let item = result.to_network(&*ctx.shared.data);
    ctx.players[player].send(&play::ContainerSetSlot { container_id: m.container_id, state_id, slot: 0, item });
}

/// vanilla `ResultSlot.checkTakeAchievements`
fn check_take_achievements(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    let n = m.result_remove_count.get();
    if n > 0 {
        // vanilla ItemStack.onCraftedBy → awardStat(CRAFTED) + item onCraftedBy hooks
        crate::advancement::stats::award_crafted(ctx, player, carried, n);
    }
    // vanilla RecipeCraftingHolder.awardUsedRecipes: unlock + recipe_crafted trigger
    if let Some(id) = m.recipe_used.borrow().clone() {
        let ingredients: Vec<ItemStack> = m.grid_items(ctx, player).map(|(_, v)| v).unwrap_or_default();
        crate::advancement::recipe_book::award_used_recipe(ctx, player, &id, &ingredients);
    }
    m.result_remove_count.set(0);
}

/// vanilla `ResultSlot.onQuickCraft(picked, count)`
pub fn on_quick_craft(m: &Menu, ctx: &mut Ctx, player: usize, picked: &ItemStack, count: i32) {
    m.result_remove_count.set(m.result_remove_count.get() + count);
    check_take_achievements(m, ctx, player, picked);
}

/// vanilla `ResultSlot.onSwapCraft(count)`
pub fn on_swap_craft(m: &Menu, count: i32) {
    m.result_remove_count.set(m.result_remove_count.get() + count);
}

/// vanilla `ResultSlot.remove(amount)` bookkeeping (the result container gives its whole stack)
pub fn on_result_remove(m: &Menu, amount: i32, current: &ItemStack) {
    if !current.is_empty() {
        m.result_remove_count.set(m.result_remove_count.get() + amount.min(current.count));
    }
}

/// vanilla `ResultSlot.onTake(player, carried)`
pub fn on_take_result(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    check_take_achievements(m, ctx, player, carried);
    let Some((w, items)) = m.grid_items(ctx, player) else { return };
    let h = items.len() / w;
    let pos = CraftingInput::of_positioned(w, h, &items);
    let input = &pos.input;
    let res = crate::item::resources::get();
    // vanilla getRemainingItems: the recipe's remainders, else copies of all inputs
    let remaining = match res.recipes.crafting_recipe_for(input, None) {
        Some(r) => crafting_remaining(r, input),
        None => input.items.clone(),
    };
    let (_, range) = m.crafting_grid().expect("crafting menu");
    for y in 0..input.height {
        for x in 0..input.width {
            let slot = range.start + x + pos.left + (y + pos.top) * w;
            let mut cur = m.get(ctx, player, slot);
            let mut replacement = remaining[x + y * input.width].clone();
            if !cur.is_empty() {
                // vanilla craftSlots.removeItem(slot, 1)
                cur.shrink(1);
                m.set(ctx, player, slot, cur);
                cur = m.get(ctx, player, slot);
            }
            if !replacement.is_empty() {
                if cur.is_empty() {
                    m.set(ctx, player, slot, replacement);
                } else if crate::item::same_item_same_components(&cur, &replacement) {
                    replacement.grow(cur.count);
                    m.set(ctx, player, slot, replacement);
                } else {
                    let mut rest = replacement;
                    if !super::inventory::add(&mut ctx.players[player], &mut rest) && !rest.is_empty() {
                        crate::entity::types::item::drop_from_player(ctx, player, rest, false, false);
                    }
                }
            }
        }
    }
}

/// vanilla `CraftingMenu(containerId, inventory, access)`: result, 3×3 grid, inventory, hotbar.
pub fn crafting_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = Vec::with_capacity(46);
    slots.push(Slot { source: Source::Local(0), kind: SlotKind::CraftResult });
    for i in 1..10 {
        slots.push(Slot { source: Source::Local(i), kind: SlotKind::Normal });
    }
    for i in 9..36 {
        slots.push(Slot { source: Source::Player(i), kind: SlotKind::Normal });
    }
    for i in 0..9 {
        slots.push(Slot { source: Source::Player(crate::game::player::HOTBAR_START + i), kind: SlotKind::Normal });
    }
    Menu::new(container_id, MenuKind::Crafting { pos }, slots)
}

/// vanilla `CraftingTableBlock.useWithoutItem` → `player.openMenu(getMenuProvider)`
pub fn open_crafting_table(ctx: &mut Ctx, player: usize, pos: BlockPos) {
    super::chest::open_menu(ctx, player, Component::translatable("container.crafting", vec![]), |_ctx, id| Some(crafting_menu(id, pos)));
}

/// vanilla `CraftingTableBlock`
pub struct CraftingTable;
pub static CRAFTING_TABLE: CraftingTable = CraftingTable;

impl BlockBehaviour for CraftingTable {
    fn class_name(&self) -> &'static str {
        "CraftingTableBlock"
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open_crafting_table(ctx, player, pos);
        // vanilla: player.awardStat(Stats.INTERACT_WITH_CRAFTING_TABLE)
        crate::advancement::stats::award_custom(ctx, player, "minecraft:interact_with_crafting_table", 1);
        InteractionResult::Success
    }
}
