//! vanilla `Inventory` operations over the player's storage.
//!
//! `Player.inventory` is indexed by `InventoryMenu` slot (0 result, 1-4 crafting grid, 5-8 armor
//! head..feet, 9-35 main, 36-44 hotbar, 45 offhand), i.e. it stores every container backing the
//! player's own menu. vanilla `Inventory` indices (0-8 hotbar, 9-35 main, 36 feet .. 39 head,
//! 40 offhand) map onto it with [`inv_to_storage`].
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot / commands / advancements).

use crate::game::player::{HOTBAR_START, OFFHAND_SLOT, Player};
use crate::item::{ItemStack, same_item_same_components};

/// vanilla Inventory index → storage (menu) index
pub fn inv_to_storage(i: usize) -> Option<usize> {
    Some(match i {
        0..=8 => HOTBAR_START + i,
        9..=35 => i,
        36..=39 => 8 - (i - 36), // feet 36 → 8, head 39 → 5
        40 => OFFHAND_SLOT,
        _ => return None,
    })
}

/// vanilla Inventory.getMaxStackSize(stack) = min(99, stack max)
fn max_for(s: &ItemStack) -> i32 {
    s.max_stack_size().min(99)
}

/// vanilla Inventory.hasRemainingSpaceForItem
fn has_remaining_space(slot: &ItemStack, new: &ItemStack) -> bool {
    !slot.is_empty() && same_item_same_components(slot, new) && slot.is_stackable() && slot.count < max_for(slot)
}

/// vanilla Inventory.getSlotWithRemainingSpace (selected, offhand, then 0..35) — Inventory index
pub fn slot_with_remaining_space(p: &Player, s: &ItemStack) -> Option<usize> {
    if has_remaining_space(&p.inventory[HOTBAR_START + p.selected], s) {
        return Some(p.selected);
    }
    if has_remaining_space(&p.inventory[OFFHAND_SLOT], s) {
        return Some(40);
    }
    (0..36).find(|&i| has_remaining_space(&p.inventory[inv_to_storage(i).unwrap()], s))
}

/// vanilla Inventory.getFreeSlot (0..35)
pub fn free_slot(p: &Player) -> Option<usize> {
    (0..36).find(|&i| p.inventory[inv_to_storage(i).unwrap()].is_empty())
}

/// vanilla Inventory.addResource(slot, stack) → remaining count
fn add_resource_at(p: &mut Player, inv: usize, s: &ItemStack) -> i32 {
    let st = inv_to_storage(inv).unwrap();
    let count = s.count;
    if p.inventory[st].is_empty() {
        // vanilla: itemStack.copyWithCount(0) placed in the slot
        let mut z = s.clone();
        z.count = 0;
        p.inventory[st] = z;
    }
    let max_add = max_for(&p.inventory[st]) - p.inventory[st].count;
    let to_add = count.min(max_add);
    if to_add == 0 {
        return count;
    }
    p.inventory[st].grow(to_add);
    count - to_add
}

/// vanilla Inventory.addResource(stack)
fn add_resource(p: &mut Player, s: &ItemStack) -> i32 {
    let slot = slot_with_remaining_space(p, s).or_else(|| free_slot(p));
    match slot {
        Some(i) => add_resource_at(p, i, s),
        None => s.count,
    }
}

/// vanilla Inventory.add(stack): moves what fits into the inventory, shrinking `stack` in
/// place. Returns vanilla's result: `true` only if the last pass made progress (a partial add
/// that ends with "no more space" returns `false` although items moved, exactly like vanilla).
pub fn add(p: &mut Player, stack: &mut ItemStack) -> bool {
    add_at(p, None, stack)
}

/// vanilla Inventory.add(slot, stack) (`slot` in Inventory numbering, `None` = -1)
pub fn add_at(p: &mut Player, slot: Option<usize>, stack: &mut ItemStack) -> bool {
    if stack.is_empty() {
        return false;
    }
    if !stack.is_damaged() {
        let mut last;
        loop {
            last = stack.count;
            stack.count = match slot {
                None => add_resource(p, stack),
                Some(i) => add_resource_at(p, i, stack),
            };
            if stack.is_empty() || stack.count >= last {
                break;
            }
        }
        if stack.count == last && p.has_infinite_materials() {
            stack.count = 0;
            return true;
        }
        return stack.count < last;
    }
    let target = slot.or_else(|| free_slot(p));
    if let Some(i) = target {
        let st = inv_to_storage(i).unwrap();
        p.inventory[st] = stack.take_all();
        return true;
    }
    if p.has_infinite_materials() {
        stack.count = 0;
        return true;
    }
    false
}

/// vanilla Inventory.placeItemBackInInventory: returns the overflow (to be dropped by the
/// caller) and the Inventory slots that changed (vanilla sends ClientboundSetPlayerInventory).
pub fn place_item_back(p: &mut Player, mut stack: ItemStack) -> (ItemStack, Vec<usize>) {
    let mut changed = Vec::new();
    while !stack.is_empty() {
        let slot = slot_with_remaining_space(p, &stack).or_else(|| free_slot(p));
        let Some(i) = slot else { return (stack, changed) };
        let st = inv_to_storage(i).unwrap();
        let space = stack.max_stack_size() - p.inventory[st].count;
        let mut part = stack.split(space);
        if add_at(p, Some(i), &mut part) {
            changed.push(i);
        }
    }
    (ItemStack::EMPTY, changed)
}

/// vanilla Inventory.getSuitableHotbarSlot
pub fn suitable_hotbar_slot(p: &Player) -> usize {
    for i in 0..9 {
        let idx = (p.selected + i) % 9;
        if p.inventory[HOTBAR_START + idx].is_empty() {
            return idx;
        }
    }
    for i in 0..9 {
        let idx = (p.selected + i) % 9;
        if !p.inventory[HOTBAR_START + idx].is_enchanted() {
            return idx;
        }
    }
    p.selected
}

/// vanilla Inventory.findSlotMatchingItem (Inventory index)
pub fn find_slot_matching(p: &Player, s: &ItemStack) -> Option<usize> {
    (0..36).find(|&i| {
        let it = &p.inventory[inv_to_storage(i).unwrap()];
        !it.is_empty() && same_item_same_components(s, it)
    })
}

/// vanilla Inventory.pickSlot(slot)
pub fn pick_slot(p: &mut Player, slot: usize) {
    p.selected = suitable_hotbar_slot(p);
    let a = HOTBAR_START + p.selected;
    let b = inv_to_storage(slot).unwrap();
    p.inventory.swap(a, b);
}

/// vanilla Inventory.addAndPickItem(stack)
pub fn add_and_pick_item(p: &mut Player, stack: ItemStack) {
    p.selected = suitable_hotbar_slot(p);
    let sel = HOTBAR_START + p.selected;
    if !p.inventory[sel].is_empty()
        && let Some(f) = free_slot(p)
    {
        let st = inv_to_storage(f).unwrap();
        p.inventory[st] = p.inventory[sel].clone();
    }
    p.inventory[sel] = stack;
}

/// vanilla Inventory.removeFromSelected(all)
pub fn remove_from_selected(p: &mut Player, all: bool) -> ItemStack {
    let sel = HOTBAR_START + p.selected;
    if p.inventory[sel].is_empty() {
        return ItemStack::EMPTY;
    }
    let n = if all { p.inventory[sel].count } else { 1 };
    let out = p.inventory[sel].split(n);
    if p.inventory[sel].is_empty() {
        p.inventory[sel] = ItemStack::EMPTY;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping() {
        assert_eq!(inv_to_storage(0), Some(36));
        assert_eq!(inv_to_storage(8), Some(44));
        assert_eq!(inv_to_storage(9), Some(9));
        assert_eq!(inv_to_storage(36), Some(8)); // feet
        assert_eq!(inv_to_storage(39), Some(5)); // head
        assert_eq!(inv_to_storage(40), Some(45));
        assert_eq!(inv_to_storage(41), None);
    }
}
