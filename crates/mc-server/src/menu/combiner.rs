//! vanilla `ItemCombinerMenu` and its two subclasses: `AnvilMenu` (repair, combine, rename,
//! costs) and `SmithingMenu` (smithing recipes, `hasRecipeError`).
//!
//! Layout (both): input slots (menu-local `0..n`), the result slot (local `n`, a
//! `ResultContainer`), then the 27 + 9 inventory slots.
//!
//! OWNERSHIP: agent C.

use mc_nbt::Tag;
use mc_protocol::Component;
use mc_protocol::types::BlockPos;

use super::click::{move_item_stack_to, on_quick_craft, quick_move_finish};
use super::{Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::enchant;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `AnvilMenu(containerId, inventory, access)`
pub fn anvil_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![Slot::local(0, SlotKind::Normal), Slot::local(1, SlotKind::Normal), Slot::local(2, SlotKind::Result)];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Anvil { pos }, slots)
}

/// vanilla `SmithingMenu(containerId, inventory, access)`
pub fn smithing_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![
        Slot::local(0, SlotKind::Filter(Filter::SmithingTemplate)),
        Slot::local(1, SlotKind::Filter(Filter::SmithingBase)),
        Slot::local(2, SlotKind::Filter(Filter::SmithingAddition)),
        Slot::local(3, SlotKind::Result),
    ];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Smithing { pos }, slots)
}

fn result_index(m: &Menu) -> usize {
    match m.kind {
        MenuKind::Smithing { .. } => 3,
        _ => 2,
    }
}

/// `repair_cost` component (default 0)
fn repair_cost(s: &ItemStack) -> i32 {
    s.component("minecraft:repair_cost").and_then(|t| t.as_i32()).unwrap_or(0)
}

/// vanilla `ItemStack.getHoverName().getString()` (custom name, else the item name, translated
/// with the server's `en_us` table like vanilla's `Language`).
pub fn hover_name_string(s: &ItemStack) -> String {
    hover_name(s).to_plain()
}

/// vanilla `ItemStack.getHoverName()`
pub fn hover_name(s: &ItemStack) -> Component {
    if let Some(t) = s.component("minecraft:custom_name")
        && let Ok(c) = Component::from_nbt(&t)
    {
        return c;
    }
    if let Some(t) = s.component("minecraft:item_name")
        && let Ok(c) = Component::from_nbt(&t)
    {
        return c;
    }
    Component::text(s.item_name())
}

/// vanilla `StringUtil.filterText(name)` (UTF-16 units; `§`, controls and DEL removed)
pub fn filter_text(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().filter(|&c| !(c == 167 || c < 32 || c == 127)).collect();
    String::from_utf16_lossy(&units)
}

/// vanilla `StringUtil.isBlank`
pub fn is_blank(s: Option<&str>) -> bool {
    s.is_none_or(|s| s.chars().all(|c| c.is_whitespace()))
}

/// vanilla `AnvilMenu.calculateIncreasedRepairCost`
pub fn increased_repair_cost(base: i32) -> i32 {
    (base as i64 * 2 + 1).min(i32::MAX as i64) as i32
}

/// vanilla `Repairable.isValidRepairItem` (`repairable` component: an item holder set)
fn is_valid_repair_item(input: &ItemStack, repair: &ItemStack) -> bool {
    let Some(t) = input.component("minecraft:repairable") else { return false };
    let Some(items) = t.as_compound().and_then(|c| c.get("items")) else { return false };
    crate::predicate::item_holder_set_contains(items, repair.item)
}

/// vanilla `AnvilMenu.mayPickup`
pub fn anvil_may_pickup(m: &Menu, ctx: &Ctx, player: usize) -> bool {
    let cost = m.state.borrow().cost;
    let p = &ctx.players[player];
    (p.has_infinite_materials() || p.experience_level >= cost) && cost > 0
}

/// Outcome of `AnvilMenu.createResult` (result slot and the menu fields it sets).
#[derive(Clone, Debug, PartialEq)]
pub struct AnvilOutcome {
    pub result: ItemStack,
    pub cost: i32,
    pub repair_item_count_cost: i32,
    pub only_renaming: bool,
}

/// vanilla `AnvilMenu.createResult` as a pure function of the inputs, the requested name and
/// `player.hasInfiniteMaterials()`.
pub fn anvil_compute(input: &ItemStack, addition: &ItemStack, item_name: Option<&str>, infinite: bool) -> AnvilOutcome {
    let res = crate::item::resources::get();
    let fail = |repair: i32| AnvilOutcome { result: ItemStack::EMPTY, cost: 0, repair_item_count_cost: repair, only_renaming: false };
    let mut price: i64 = 0;
    let mut naming_cost: i64 = 0;
    if input.is_empty() || !enchant::can_store_enchantments(input) {
        // vanilla returns before resetting repairItemCountCost
        return AnvilOutcome { result: ItemStack::EMPTY, cost: 0, repair_item_count_cost: -1, only_renaming: false };
    }
    let mut result = input.clone();
    let mut enchantments = enchant::enchantments_for_crafting(&result);
    let tax: i64 = repair_cost(input) as i64 + repair_cost(addition) as i64;
    let mut repair_count = 0;
    if !addition.is_empty() {
        let using_book = addition.has_component("minecraft:stored_enchantments");
        if result.is_damageable_item() && is_valid_repair_item(input, addition) {
            let mut repair_amount = result.damage_value().min(result.max_damage() / 4);
            if repair_amount <= 0 {
                return fail(0);
            }
            let mut count = 0;
            while repair_amount > 0 && count < addition.count {
                let d = result.damage_value() - repair_amount;
                result.set_damage_value(d);
                price += 1;
                repair_amount = result.damage_value().min(result.max_damage() / 4);
                count += 1;
            }
            repair_count = count;
        } else {
            if !using_book && (result.item != addition.item || !result.is_damageable_item()) {
                return fail(0);
            }
            if result.is_damageable_item() && !using_book {
                let remaining1 = input.max_damage() - input.damage_value();
                let remaining2 = addition.max_damage() - addition.damage_value();
                let additional = remaining2.wrapping_add(result.max_damage().wrapping_mul(12) / 100);
                let remaining = remaining1.wrapping_add(additional);
                let result_damage = (result.max_damage().wrapping_sub(remaining)).max(0);
                if result_damage < result.damage_value() {
                    result.set_damage_value(result_damage);
                    price += 2;
                }
            }
            let additional_enchantments = enchant::enchantments_for_crafting(addition);
            let mut any_compatible = false;
            let mut any_not_compatible = false;
            for (id, level) in &additional_enchantments {
                let Some(e) = res.enchantments.get(id) else { continue };
                let current = enchantments.iter().find(|(k, _)| k == id).map(|(_, l)| *l).unwrap_or(0);
                let mut level2 = if current == *level { level + 1 } else { (*level).max(current) };
                let mut compatible = e.can_enchant(input);
                if infinite || input.is("minecraft:enchanted_book") {
                    compatible = true;
                }
                for (other, _) in &enchantments {
                    if other != id && res.enchantments.get(other).is_some_and(|o| !enchant::are_compatible(e, o)) {
                        compatible = false;
                        price += 1;
                    }
                }
                if !compatible {
                    any_not_compatible = true;
                } else {
                    any_compatible = true;
                    if level2 > e.max_level {
                        level2 = e.max_level;
                    }
                    enchant::set_level(&mut enchantments, id, level2);
                    let mut fee = e.anvil_cost;
                    if using_book {
                        fee = (fee / 2).max(1);
                    }
                    price += fee as i64 * level2 as i64;
                    if input.count > 1 {
                        price = 40;
                    }
                }
            }
            if any_not_compatible && !any_compatible {
                return fail(0);
            }
        }
    }
    if is_blank(item_name) {
        if input.has_component("minecraft:custom_name") {
            naming_cost = 1;
            price += 1;
            result.remove_component("minecraft:custom_name");
        }
    } else if let Some(name) = item_name
        && name != hover_name_string(input)
    {
        naming_cost = 1;
        price += 1;
        result.set_component("minecraft:custom_name", Component::text(name.to_owned()).to_nbt());
    }
    // vanilla `price` is an int (wrapping), `tax + price` a long clamped to int
    let price = price as i32 as i64;
    let mut cost = if price <= 0 { 0 } else { (tax + price).clamp(0, i32::MAX as i64) as i32 };
    if price <= 0 {
        result = ItemStack::EMPTY;
    }
    let mut only_renaming = false;
    if naming_cost == price && naming_cost > 0 {
        if cost >= 40 {
            cost = 39;
        }
        only_renaming = true;
    }
    if cost >= 40 && !infinite {
        result = ItemStack::EMPTY;
    }
    if !result.is_empty() {
        let mut base_cost = repair_cost(&result);
        if base_cost < repair_cost(addition) {
            base_cost = repair_cost(addition);
        }
        if naming_cost != price || naming_cost == 0 {
            base_cost = increased_repair_cost(base_cost);
        }
        result.set_component("minecraft:repair_cost", Tag::Int(base_cost));
        enchant::set_enchantments(&mut result, &enchantments);
    }
    AnvilOutcome { result, cost, repair_item_count_cost: repair_count, only_renaming }
}

/// vanilla `AnvilMenu.createResult`
pub fn anvil_create_result(m: &Menu, ctx: &mut Ctx, player: usize) {
    let infinite = ctx.players[player].has_infinite_materials();
    let name = m.state.borrow().item_name.clone();
    let out = anvil_compute(&m.local_item(0), &m.local_item(1), name.as_deref(), infinite);
    {
        let mut st = m.state.borrow_mut();
        st.cost = out.cost;
        st.only_renaming = out.only_renaming;
        if out.repair_item_count_cost >= 0 {
            st.repair_item_count_cost = out.repair_item_count_cost;
        }
    }
    m.set_local_raw(2, out.result);
    m.broadcast_ref(ctx, player);
}

/// vanilla `AnvilMenu.onTake`
pub fn anvil_on_take(m: &Menu, ctx: &mut Ctx, player: usize, _carried: &ItemStack) {
    let MenuKind::Anvil { pos } = m.kind else { return };
    let infinite = ctx.players[player].has_infinite_materials();
    let cost = m.state.borrow().cost;
    if !infinite {
        ctx.players[player].give_experience_levels(-cost);
    }
    let (repair_count, only_renaming) = {
        let st = m.state.borrow();
        (st.repair_item_count_cost, st.only_renaming)
    };
    if repair_count > 0 {
        let mut addition = m.local_item(1);
        if !addition.is_empty() && addition.count > repair_count {
            addition.shrink(repair_count);
            m.set(ctx, player, 1, addition);
        } else {
            m.set(ctx, player, 1, ItemStack::EMPTY);
        }
    } else if !only_renaming {
        m.set(ctx, player, 1, ItemStack::EMPTY);
    }
    m.state.borrow_mut().cost = 0;
    m.set(ctx, player, 0, ItemStack::EMPTY);
    // vanilla access.execute: anvil damage (12% unless infinite materials)
    let state = ctx.block_state(pos);
    if !infinite && ctx.block_in_tag("minecraft:anvil", state.block()) && ctx.players[player].random.next_float() < 0.12 {
        match damaged_anvil(state) {
            None => {
                ctx.remove_block(pos, false);
                ctx.level_event(None, 1029, pos, 0);
            }
            Some(s) => {
                ctx.set_block(pos, s, 2);
                ctx.level_event(None, 1030, pos, 0);
            }
        }
        return;
    }
    ctx.level_event(None, 1030, pos, 0);
}

/// vanilla `AnvilBlock.damage`
pub fn damaged_anvil(s: mc_data::BlockState) -> Option<mc_data::BlockState> {
    let next = match s.block().name() {
        "minecraft:anvil" => "minecraft:chipped_anvil",
        "minecraft:chipped_anvil" => "minecraft:damaged_anvil",
        _ => return None,
    };
    let b = mc_data::Block::from_name(next)?;
    let facing = s.get("facing").unwrap_or("north");
    Some(b.default_state().with("facing", facing).unwrap_or(b.default_state()))
}

/// vanilla `AnvilMenu.setItemName` (ServerboundRenameItemPacket); returns whether it changed.
pub fn set_item_name(m: &Menu, ctx: &mut Ctx, player: usize, name: &str) -> bool {
    let validated = filter_text(name);
    if validated.encode_utf16().count() > 50 {
        return false;
    }
    if m.state.borrow().item_name.as_deref() == Some(validated.as_str()) {
        return false;
    }
    let blank = is_blank(Some(&validated));
    m.state.borrow_mut().item_name = Some(validated.clone());
    let mut out = m.local_item(2);
    if !out.is_empty() {
        if blank {
            out.remove_component("minecraft:custom_name");
        } else {
            out.set_component("minecraft:custom_name", Component::text(validated).to_nbt());
        }
        m.set_local_raw(2, out);
    }
    anvil_create_result(m, ctx, player);
    true
}

// ---- smithing --------------------------------------------------------------------------------

/// vanilla `SmithingMenu.slotsChanged` (createResult, then `hasRecipeError`)
pub fn smithing_slots_changed(m: &Menu, ctx: &mut Ctx, _player: usize) {
    smithing_create_result(m);
    let err = !m.local_item(0).is_empty() && !m.local_item(1).is_empty() && !m.local_item(2).is_empty() && m.local_item(3).is_empty();
    m.state.borrow_mut().has_recipe_error = err as i32;
    let _ = ctx;
}

/// vanilla `SmithingMenu.createResult`
fn smithing_create_result(m: &Menu) {
    let res = crate::item::resources::get();
    let (t, b, a) = (m.local_item(0), m.local_item(1), m.local_item(2));
    match res.recipes.smithing_recipe_for(&t, &b, &a) {
        Some(r) => {
            let out = crate::recipe::smithing_assemble(r, &t, &b, &a);
            m.state.borrow_mut().result_recipe = Some(r.id.clone());
            m.set_local_raw(3, out);
        }
        None => {
            m.state.borrow_mut().result_recipe = None;
            m.set_local_raw(3, ItemStack::EMPTY);
        }
    }
}

/// vanilla `SmithingMenu.onTake`
pub fn smithing_on_take(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    crate::advancement::stats::award_crafted(ctx, player, carried, carried.count);
    award_result_recipe(m, ctx, player, &[m.local_item(0), m.local_item(1), m.local_item(2)]);
    for i in 0..3 {
        let mut s = m.local_item(i);
        if !s.is_empty() {
            s.shrink(1);
            m.set(ctx, player, i, s);
        }
    }
    if let MenuKind::Smithing { pos } = m.kind {
        ctx.level_event(None, 1044, pos, 0);
    }
}

/// vanilla `RecipeCraftingHolder.awardUsedRecipes` for menus with a `ResultContainer`
pub fn award_result_recipe(m: &Menu, ctx: &mut Ctx, player: usize, items: &[ItemStack]) {
    let Some(id) = m.state.borrow().result_recipe.clone() else { return };
    let res = crate::item::resources::get();
    let special = res.recipes.by_id(&id).is_some_and(|r| r.is_special());
    crate::advancement::recipe_book::award_used_recipe(ctx, player, &id, items);
    if !special {
        m.state.borrow_mut().result_recipe = None;
    }
}

/// vanilla `SmithingMenu.canMoveIntoInputSlots`
fn can_move_into_inputs(m: &Menu, stack: &ItemStack) -> bool {
    if !matches!(m.kind, MenuKind::Smithing { .. }) {
        return true;
    }
    let res = crate::item::resources::get();
    let set = |n: &str| res.recipes.property_set_contains(n, stack);
    (set("minecraft:smithing_template") && m.local_item(0).is_empty())
        || (set("minecraft:smithing_base") && m.local_item(1).is_empty())
        || (set("minecraft:smithing_addition") && m.local_item(2).is_empty())
}

/// vanilla `ItemCombinerMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let result = result_index(m);
    let inv_start = result + 1;
    let inv_end = inv_start + 27;
    let use_start = inv_end;
    let use_end = use_start + 9;
    if s == result {
        if !move_item_stack_to(m, ctx, player, &mut stack, inv_start, use_end, true) {
            return ItemStack::EMPTY;
        }
        on_quick_craft(m, ctx, player, s, &stack, &clicked);
    } else if s < result {
        if !move_item_stack_to(m, ctx, player, &mut stack, inv_start, use_end, false) {
            return ItemStack::EMPTY;
        }
    } else if can_move_into_inputs(m, &stack) && s >= inv_start && s < use_end {
        if !move_item_stack_to(m, ctx, player, &mut stack, 0, result, false) {
            return ItemStack::EMPTY;
        }
    } else if s >= inv_start && s < inv_end {
        if !move_item_stack_to(m, ctx, player, &mut stack, use_start, use_end, false) {
            return ItemStack::EMPTY;
        }
    } else if s >= use_start && s < use_end && !move_item_stack_to(m, ctx, player, &mut stack, inv_start, inv_end, false) {
        return ItemStack::EMPTY;
    }
    quick_move_finish(m, ctx, player, s, stack, clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_cost_progression() {
        let mut c = 0;
        let seq: Vec<i32> = (0..6)
            .map(|_| {
                c = increased_repair_cost(c);
                c
            })
            .collect();
        assert_eq!(seq, vec![1, 3, 7, 15, 31, 63]);
        assert_eq!(increased_repair_cost(i32::MAX), i32::MAX);
    }

    #[test]
    fn name_filtering() {
        assert_eq!(filter_text("a§b\u{7f}c\nd"), "abcd");
        assert!(is_blank(Some("  \t")));
        assert!(is_blank(None));
        assert!(!is_blank(Some(" x ")));
    }
}
