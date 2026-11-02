//! vanilla `BrewingStandMenu` (`PotionSlot`, `IngredientsSlot`, `FuelSlot`).
//!
//! Slots: bottles 0..3, ingredient 3, fuel 4 of the block entity; inventory 5..41. Data slots:
//! brew time, fuel, total brew time, total fuel.
//!
//! OWNERSHIP: agent C.

use mc_protocol::types::BlockPos;

use super::click::{move_item_stack_to, on_quick_craft};
use super::{Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::recipe::brewing::BrewingStandBlockEntity;

/// vanilla `BrewingStandMenu(containerId, inventory, brewingStand, data)`
pub fn brewing_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots: Vec<Slot> = (0..3).map(|i| Slot::be(pos, i, SlotKind::Filter(Filter::BrewingPotion))).collect();
    slots.push(Slot::be(pos, 3, SlotKind::Filter(Filter::BrewingIngredient)));
    slots.push(Slot::be(pos, 4, SlotKind::Filter(Filter::BrewingFuel)));
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Brewing { pos }, slots)
}

pub fn data(ctx: &Ctx, pos: BlockPos) -> [i32; 4] {
    ctx.level.block_entity(pos).and_then(|be| be.logic_as::<BrewingStandBlockEntity>()).map(|b| b.data()).unwrap_or([0; 4])
}

/// vanilla `PotionIngredient.isPotionInput` (brewing inputs or `#brewing_potion_inputs`)
pub fn may_place_potion(s: &ItemStack) -> bool {
    let res = crate::item::resources::get();
    res.recipes.property_set_contains("minecraft:brewing_input", s) || res.item_in_tag("minecraft:brewing_potion_inputs", s.item)
}
/// vanilla `IngredientsSlot.mayPlace` (brewing reagents)
pub fn is_ingredient(s: &ItemStack) -> bool {
    crate::item::resources::get().recipes.property_set_contains("minecraft:brewing_reagent", s)
}
/// vanilla `FuelSlot.mayPlaceItem` (`brewing_fuel` component)
pub fn is_fuel(s: &ItemStack) -> bool {
    s.has_component("minecraft:brewing_fuel")
}

/// vanilla `PotionSlot.onTake`: the `brewed_potion` trigger
pub fn potion_on_take(ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    if let Some(pc) = carried.component("minecraft:potion_contents") {
        let potion = match &*pc {
            mc_nbt::Tag::String(s) => Some(s.clone()),
            mc_nbt::Tag::Compound(c) => c.get("potion").and_then(|p| p.as_str()).map(str::to_owned),
            _ => None,
        };
        crate::advancement::triggers::brewed_potion(ctx, player, potion.as_deref());
    }
}

/// vanilla `BrewingStandMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    if s <= 4 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 5, 41, true) {
            return ItemStack::EMPTY;
        }
        on_quick_craft(m, ctx, player, s, &stack, &clicked);
    } else if is_fuel(&clicked) {
        // vanilla: `if (moveItemStackTo(fuel) || (ingredient.mayPlace && !moveItemStackTo(ingredient))) return EMPTY`
        if move_item_stack_to(m, ctx, player, &mut stack, 4, 5, false)
            || (is_ingredient(&stack) && !move_item_stack_to(m, ctx, player, &mut stack, 3, 4, false))
        {
            return ItemStack::EMPTY;
        }
    } else if is_ingredient(&stack) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 3, 4, false) {
            return ItemStack::EMPTY;
        }
    } else if may_place_potion(&clicked) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 0, 3, false) {
            return ItemStack::EMPTY;
        }
    } else if (5..32).contains(&s) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 32, 41, false) {
            return ItemStack::EMPTY;
        }
    } else if (32..41).contains(&s) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 5, 32, false) {
            return ItemStack::EMPTY;
        }
    } else if !move_item_stack_to(m, ctx, player, &mut stack, 5, 41, false) {
        return ItemStack::EMPTY;
    }
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    // vanilla: slot.onTake(player, clicked) — the original copy, not the remainder
    super::click::on_take(m, ctx, player, s, &clicked);
    clicked
}
