//! vanilla `AbstractContainerMenu.doClick` (PICKUP, QUICK_MOVE, SWAP, CLONE, THROW,
//! QUICK_CRAFT drag, PICKUP_ALL), `moveItemStackTo` and the menus' `quickMoveStack`.
//! Bundle/item click overrides (`overrideStackedOnOther`) are not implemented yet.
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot / commands / advancements).

use super::{Menu, MenuKind, SlotKind, inventory};
use crate::game::ctx::Ctx;
use crate::item::{ItemStack, same_item, same_item_same_components};

pub const PICKUP: i32 = 0;
pub const QUICK_MOVE: i32 = 1;
pub const SWAP: i32 = 2;
pub const CLONE: i32 = 3;
pub const THROW: i32 = 4;
pub const QUICK_CRAFT: i32 = 5;
pub const PICKUP_ALL: i32 = 6;
pub const SLOT_CLICKED_OUTSIDE: i32 = -999;

fn quickcraft_type(mask: i32) -> i32 {
    (mask >> 2) & 3
}
fn quickcraft_header(mask: i32) -> i32 {
    mask & 3
}

fn is_valid_quickcraft_type(t: i32, ctx: &Ctx, player: usize) -> bool {
    t == 0 || t == 1 || (t == 2 && ctx.players[player].has_infinite_materials())
}

/// vanilla canItemQuickReplace(slot, stack, ignoreSize)
fn can_item_quick_replace(menu: &Menu, ctx: &Ctx, player: usize, slot: usize, s: &ItemStack, ignore_size: bool) -> bool {
    let cur = menu.get(ctx, player, slot);
    let empty = cur.is_empty();
    if empty || !same_item_same_components(s, &cur) {
        return empty;
    }
    cur.count + if ignore_size { 0 } else { s.count } <= s.max_stack_size()
}

/// vanilla getQuickCraftPlaceCount
fn quick_craft_place_count(n: usize, t: i32, s: &ItemStack) -> i32 {
    match t {
        0 => (s.count as f32 / n as f32).floor() as i32,
        1 => 1,
        2 => s.max_stack_size(),
        _ => s.count,
    }
}

fn reset_quick_craft(m: &mut Menu) {
    m.quickcraft_status = 0;
    m.quickcraft_slots.clear();
}

/// Where vanilla's `doClick` would throw (`slots.get` out of range). The packet handler logs and
/// suppresses it (vanilla `ServerPacketListener.onPacketError`), aborting the rest of the click.
#[derive(Debug)]
pub struct ClickError(pub String);

fn oob(slot: i32, n: i32) -> ClickError {
    ClickError(format!("Index {slot} out of bounds for length {n}"))
}

/// vanilla AbstractContainerMenu.clicked / doClick
pub fn clicked(m: &mut Menu, ctx: &mut Ctx, player: usize, slot: i32, button: i32, input: i32) -> Result<(), ClickError> {
    let n = m.slots.len() as i32;
    let slot_ok = |s: i32| s >= 0 && s < n;
    if input == QUICK_CRAFT {
        let expected = m.quickcraft_status;
        m.quickcraft_status = quickcraft_header(button);
        if (expected != 1 || m.quickcraft_status != 2) && expected != m.quickcraft_status {
            reset_quick_craft(m);
            return Ok(());
        }
        if m.carried.is_empty() {
            reset_quick_craft(m);
            return Ok(());
        }
        match m.quickcraft_status {
            0 => {
                m.quickcraft_type = quickcraft_type(button);
                if is_valid_quickcraft_type(m.quickcraft_type, ctx, player) {
                    m.quickcraft_status = 1;
                    m.quickcraft_slots.clear();
                } else {
                    reset_quick_craft(m);
                }
            }
            1 => {
                if !slot_ok(slot) {
                    return Err(oob(slot, n));
                }
                let s = slot as usize;
                let carried = m.carried.clone();
                if can_item_quick_replace(m, ctx, player, s, &carried, true)
                    && m.may_place(s, &carried)
                    && (m.quickcraft_type == 2 || carried.count as usize > m.quickcraft_slots.len())
                    && !m.quickcraft_slots.contains(&s)
                {
                    m.quickcraft_slots.push(s);
                }
            }
            2 => {
                if !m.quickcraft_slots.is_empty() {
                    if m.quickcraft_slots.len() == 1 {
                        let s = m.quickcraft_slots[0] as i32;
                        let t = m.quickcraft_type;
                        reset_quick_craft(m);
                        return clicked(m, ctx, player, s, t, PICKUP);
                    }
                    let source = m.carried.clone();
                    if source.is_empty() {
                        reset_quick_craft(m);
                        return Ok(());
                    }
                    let mut remaining = m.carried.count;
                    let slots = m.quickcraft_slots.clone();
                    for s in slots {
                        let carried = m.carried.clone();
                        if can_item_quick_replace(m, ctx, player, s, &carried, true)
                            && m.may_place(s, &carried)
                            && (m.quickcraft_type == 2 || carried.count as usize >= m.quickcraft_slots.len())
                        {
                            let cur = m.get(ctx, player, s);
                            let carry = if cur.is_empty() { 0 } else { cur.count };
                            let max = source.max_stack_size().min(m.slot_max_for(s, &source));
                            let new_count =
                                (quick_craft_place_count(m.quickcraft_slots.len(), m.quickcraft_type, &source) + carry).min(max);
                            remaining -= new_count - carry;
                            m.set(ctx, player, s, source.copy_with_count(new_count));
                        }
                    }
                    let mut c = source;
                    c.count = remaining;
                    m.carried = c.normalized();
                }
                reset_quick_craft(m);
            }
            _ => reset_quick_craft(m),
        }
        return Ok(());
    }
    if m.quickcraft_status != 0 {
        reset_quick_craft(m);
        return Ok(());
    }
    let is_click_button = button == 0 || button == 1;
    if (input == PICKUP || input == QUICK_MOVE) && is_click_button {
        let primary = button == 0;
        if slot == SLOT_CLICKED_OUTSIDE {
            if !m.carried.is_empty() {
                if primary {
                    let c = std::mem::replace(&mut m.carried, ItemStack::EMPTY);
                    crate::entity::types::item::drop_from_player(ctx, player, c, false, true);
                } else {
                    let one = m.carried.split(1);
                    m.carried = std::mem::take(&mut m.carried).normalized();
                    crate::entity::types::item::drop_from_player(ctx, player, one, false, true);
                }
            }
            return Ok(());
        }
        if input == QUICK_MOVE {
            if !slot_ok(slot) {
                return Ok(());
            }
            let s = slot as usize;
            if !m.may_pickup(ctx, player, s) {
                return Ok(());
            }
            let mut moved = quick_move_stack(m, ctx, player, s);
            while !moved.is_empty() && same_item(&m.get(ctx, player, s), &moved) {
                moved = quick_move_stack(m, ctx, player, s);
            }
            return Ok(());
        }
        if !slot_ok(slot) {
            return Ok(());
        }
        let s = slot as usize;
        let clicked_item = m.get(ctx, player, s);
        let carried = m.carried.clone();
        // vanilla tryItemClickBehaviourOverride: only bundles override clicks in 26.3
        if is_bundle(&carried) || is_bundle(&clicked_item) {
            tracing::warn!("unimplemented: bundle click behaviour (click ignored, client resynced)");
            return Ok(());
        }
        if clicked_item.is_empty() {
            if !carried.is_empty() {
                let amount = if primary { carried.count } else { 1 };
                let mut c = carried;
                safe_insert(m, ctx, player, s, &mut c, amount);
                m.carried = c.normalized();
            }
        } else if m.may_pickup(ctx, player, s) {
            if carried.is_empty() {
                let amount = if primary { clicked_item.count } else { (clicked_item.count + 1) / 2 };
                if let Some(taken) = try_remove(m, ctx, player, s, amount, i32::MAX) {
                    m.carried = taken.clone();
                    on_take(m, ctx, player, s, &taken);
                }
            } else if m.may_place(s, &carried) {
                if same_item_same_components(&clicked_item, &carried) {
                    let amount = if primary { carried.count } else { 1 };
                    let mut c = carried;
                    safe_insert(m, ctx, player, s, &mut c, amount);
                    m.carried = c.normalized();
                } else if carried.count <= m.slot_max_for(s, &carried) {
                    m.carried = clicked_item;
                    m.set(ctx, player, s, carried);
                }
            } else if same_item_same_components(&clicked_item, &carried)
                && let Some(taken) = try_remove(m, ctx, player, s, clicked_item.count, carried.max_stack_size() - carried.count)
            {
                m.carried.grow(taken.count);
                on_take(m, ctx, player, s, &taken);
            }
        }
        // vanilla slot.setChanged(): container change notification (block entities marked dirty in set)
        return Ok(());
    }
    if input == SWAP && ((0..9).contains(&button) || button == 40) {
        if !slot_ok(slot) {
            return Err(oob(slot, n));
        }
        let s = slot as usize;
        let inv_storage = inventory::inv_to_storage(button as usize).expect("hotbar/offhand");
        let source = ctx.players[player].inventory[inv_storage].clone();
        let target = m.get(ctx, player, s);
        if source.is_empty() && target.is_empty() {
            return Ok(());
        }
        if source.is_empty() {
            if m.may_pickup(ctx, player, s) {
                ctx.players[player].inventory[inv_storage] = target.clone();
                if m.slots[s].kind == SlotKind::CraftResult {
                    super::crafting::on_swap_craft(m, target.count);
                }
                m.set(ctx, player, s, ItemStack::EMPTY);
                on_take(m, ctx, player, s, &target);
            }
            return Ok(());
        }
        if target.is_empty() {
            if m.may_place(s, &source) {
                let max = m.slot_max_for(s, &source);
                if source.count > max {
                    let mut src = source;
                    let part = src.split(max);
                    ctx.players[player].inventory[inv_storage] = src.normalized();
                    m.set(ctx, player, s, part);
                } else {
                    ctx.players[player].inventory[inv_storage] = ItemStack::EMPTY;
                    m.set(ctx, player, s, source);
                }
            }
            return Ok(());
        }
        if m.may_pickup(ctx, player, s) && m.may_place(s, &source) {
            let max = m.slot_max_for(s, &source);
            if source.count > max {
                let mut src = source;
                let part = src.split(max);
                ctx.players[player].inventory[inv_storage] = src.normalized();
                m.set(ctx, player, s, part);
                on_take(m, ctx, player, s, &target);
                let mut t = target;
                if !inventory::add(&mut ctx.players[player], &mut t) && !t.is_empty() {
                    crate::entity::types::item::drop_from_player(ctx, player, t, false, true);
                }
            } else {
                ctx.players[player].inventory[inv_storage] = target.clone();
                m.set(ctx, player, s, source);
                on_take(m, ctx, player, s, &target);
            }
        }
        return Ok(());
    }
    if input == CLONE && ctx.players[player].has_infinite_materials() && m.carried.is_empty() && slot >= 0 && slot_ok(slot) {
        let it = m.get(ctx, player, slot as usize);
        if !it.is_empty() {
            let max = it.max_stack_size();
            m.carried = it.copy_with_count(max);
        }
        return Ok(());
    }
    if input == THROW && m.carried.is_empty() && slot >= 0 && slot_ok(slot) {
        let s = slot as usize;
        let amount = if button == 0 { 1 } else { m.get(ctx, player, s).count };
        let mut stack = safe_take(m, ctx, player, s, amount, i32::MAX);
        crate::entity::types::item::drop_from_player(ctx, player, stack.clone(), false, true);
        if button == 1 {
            while !stack.is_empty() && same_item(&m.get(ctx, player, s), &stack) {
                stack = safe_take(m, ctx, player, s, amount, i32::MAX);
                crate::entity::types::item::drop_from_player(ctx, player, stack.clone(), false, true);
            }
        }
        return Ok(());
    }
    if input == PICKUP_ALL && slot >= 0 && slot_ok(slot) {
        let s = slot as usize;
        if m.carried.is_empty() {
            return Ok(());
        }
        let slot_item = m.get(ctx, player, s);
        if slot_item.is_empty() || !m.may_pickup(ctx, player, s) {
            let len = m.slots.len() as i32;
            let start = if button == 0 { 0 } else { len - 1 };
            let step = if button == 0 { 1 } else { -1 };
            for pass in 0..2 {
                let mut i = start;
                while i >= 0 && i < len && m.carried.count < m.carried.max_stack_size() {
                    let iu = i as usize;
                    let target = m.get(ctx, player, iu);
                    let carried = m.carried.clone();
                    if !target.is_empty()
                        && can_item_quick_replace(m, ctx, player, iu, &carried, true)
                        && m.may_pickup(ctx, player, iu)
                        && can_take_item_for_pick_all(m, iu)
                        && (pass != 0 || target.count != target.max_stack_size())
                    {
                        let taken = safe_take(m, ctx, player, iu, target.count, carried.max_stack_size() - carried.count);
                        m.carried.grow(taken.count);
                    }
                    i += step;
                }
            }
        }
    }
    Ok(())
}

fn is_bundle(s: &ItemStack) -> bool {
    !s.is_empty() && crate::block::registry::item_is_instance(s.item, "BundleItem")
}

/// vanilla canTakeItemForPickAll (the crafting/smithing/stonecutter/cartography menus exclude
/// their result container)
fn can_take_item_for_pick_all(m: &Menu, i: usize) -> bool {
    match m.kind {
        MenuKind::Inventory | MenuKind::Crafting { .. } => m.slots[i].kind != SlotKind::CraftResult,
        MenuKind::Smithing { .. } | MenuKind::Stonecutter { .. } | MenuKind::Cartography { .. } => m.slots[i].kind != SlotKind::Result,
        // vanilla MerchantMenu.canTakeItemForPickAll: never
        MenuKind::Merchant { .. } => false,
        _ => true,
    }
}

/// vanilla Slot.tryRemove
fn try_remove(m: &Menu, ctx: &mut Ctx, player: usize, s: usize, amount: i32, max: i32) -> Option<ItemStack> {
    if !m.may_pickup(ctx, player, s) {
        return None;
    }
    let cur = m.get(ctx, player, s);
    // vanilla allowModification = mayPickup && mayPlace(getItem())
    if !(m.may_pickup(ctx, player, s) && m.may_place(s, &cur)) && max < cur.count {
        return None;
    }
    let mut c = cur;
    let n = amount.min(max);
    let result = if m.is_result_container(s) {
        // vanilla ResultSlot.remove: removeCount bookkeeping; ResultContainer.removeItem takes
        // the whole stack whatever the amount
        if m.slots[s].kind == SlotKind::CraftResult {
            super::crafting::on_result_remove(m, n, &c);
        }
        // vanilla MerchantResultSlot.remove: removeCount += min(amount, count)
        if matches!(m.kind, MenuKind::Merchant { .. }) && !c.is_empty() {
            m.result_remove_count.set(m.result_remove_count.get() + n.min(c.count));
        }
        std::mem::replace(&mut c, ItemStack::EMPTY)
    } else {
        // vanilla FurnaceResultSlot.remove: removeCount += min(amount, count)
        if m.slots[s].kind == SlotKind::FurnaceResult && !c.is_empty() {
            m.result_remove_count.set(m.result_remove_count.get() + n.min(c.count));
        }
        c.split(n)
    };
    if result.is_empty() {
        return None;
    }
    m.set(ctx, player, s, c);
    let mut result = result;
    if matches!(m.kind, MenuKind::Cartography { .. }) && m.slots[s].kind == SlotKind::Result {
        // vanilla cartography onTake → carried.getItem().onCraftedBy(carried) (MapItem post-processing)
        crate::item::maps::on_crafted_post_process(ctx, &mut result);
    }
    Some(result)
}

/// vanilla `Slot.onTake(player, taken)` (result slots craft; other slots only setChanged).
pub fn on_take(m: &Menu, ctx: &mut Ctx, player: usize, s: usize, taken: &ItemStack) {
    match m.slots[s].kind {
        SlotKind::CraftResult => super::crafting::on_take_result(m, ctx, player, taken),
        SlotKind::Result => match m.kind {
            MenuKind::Anvil { .. } => super::combiner::anvil_on_take(m, ctx, player, taken),
            MenuKind::Smithing { .. } => super::combiner::smithing_on_take(m, ctx, player, taken),
            MenuKind::Grindstone { .. } => super::station::grindstone_on_take(m, ctx, player),
            MenuKind::Stonecutter { .. } => super::station::stonecutter_on_take(m, ctx, player, taken),
            MenuKind::Loom { .. } => super::station::loom_on_take(m, ctx, player),
            MenuKind::Cartography { .. } => super::station::cartography_on_take(m, ctx, player, taken),
            MenuKind::Merchant { .. } => super::merchant::on_take(m, ctx, player, taken),
            _ => {}
        },
        SlotKind::FurnaceResult => super::furnace::check_take_achievements(m, ctx, player, taken),
        SlotKind::Filter(super::Filter::BrewingPotion) => super::brewing::potion_on_take(ctx, player, taken),
        _ => {}
    }
}

/// vanilla `Slot.onQuickCraft(picked, original)`: the result slots count what was moved.
pub fn on_quick_craft(m: &Menu, ctx: &mut Ctx, player: usize, s: usize, picked: &ItemStack, original: &ItemStack) {
    let n = original.count - picked.count;
    if n <= 0 {
        return;
    }
    match m.slots[s].kind {
        SlotKind::CraftResult => super::crafting::on_quick_craft(m, ctx, player, original, n),
        SlotKind::FurnaceResult => {
            m.result_remove_count.set(m.result_remove_count.get() + n);
            super::furnace::check_take_achievements(m, ctx, player, original);
        }
        _ => {}
    }
}

/// vanilla Slot.safeTake
fn safe_take(m: &Menu, ctx: &mut Ctx, player: usize, s: usize, amount: i32, max: i32) -> ItemStack {
    match try_remove(m, ctx, player, s, amount, max) {
        Some(t) => {
            on_take(m, ctx, player, s, &t);
            t
        }
        None => ItemStack::EMPTY,
    }
}

/// vanilla Slot.safeInsert(stack, amount) — shrinks `input` by what was inserted.
fn safe_insert(m: &Menu, ctx: &mut Ctx, player: usize, s: usize, input: &mut ItemStack, amount: i32) {
    if input.is_empty() || !m.may_place(s, input) {
        return;
    }
    let cur = m.get(ctx, player, s);
    let n = amount.min(input.count).min(m.slot_max_for(s, input) - cur.count);
    if n <= 0 {
        return;
    }
    if cur.is_empty() {
        let part = input.split(n);
        m.set(ctx, player, s, part);
    } else if same_item_same_components(&cur, input) {
        input.shrink(n);
        let mut c = cur;
        c.grow(n);
        m.set(ctx, player, s, c);
    }
}

/// vanilla moveItemStackTo(stack, start, end, backwards) — shrinks `stack`.
pub fn move_item_stack_to(
    m: &Menu,
    ctx: &mut Ctx,
    player: usize,
    stack: &mut ItemStack,
    start: usize,
    end: usize,
    backwards: bool,
) -> bool {
    let mut changed = false;
    let order: Vec<usize> = if backwards { (start..end).rev().collect() } else { (start..end).collect() };
    if stack.is_stackable() {
        for &i in &order {
            if stack.is_empty() {
                break;
            }
            let mut target = m.get(ctx, player, i);
            if !target.is_empty() && same_item_same_components(stack, &target) {
                let total = target.count + stack.count;
                let max = m.slot_max_for(i, &target);
                if total <= max {
                    stack.count = 0;
                    target.count = total;
                    m.set(ctx, player, i, target);
                    changed = true;
                } else if target.count < max {
                    stack.shrink(max - target.count);
                    target.count = max;
                    m.set(ctx, player, i, target);
                    changed = true;
                }
            }
        }
    }
    if !stack.is_empty() {
        for &i in &order {
            let target = m.get(ctx, player, i);
            if target.is_empty() && m.may_place(i, stack) {
                let max = m.slot_max_for(i, stack);
                let part = stack.split(stack.count.min(max));
                m.set(ctx, player, i, part);
                changed = true;
                break;
            }
        }
    }
    changed
}

/// vanilla quickMoveStack of the menu kinds.
pub fn quick_move_stack(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    match m.kind {
        MenuKind::Inventory => inventory_quick_move(m, ctx, player, s),
        MenuKind::Chest { rows, .. } => chest_quick_move(m, ctx, player, s, rows as usize * 9),
        MenuKind::Crafting { .. } => crafting_quick_move(m, ctx, player, s),
        MenuKind::Container { ty, .. } => super::container::quick_move(m, ctx, player, s, ty),
        MenuKind::Furnace { kind, .. } => super::furnace::quick_move(m, ctx, player, s, kind),
        MenuKind::Brewing { .. } => super::brewing::quick_move(m, ctx, player, s),
        MenuKind::Beacon { .. } => super::beacon::quick_move(m, ctx, player, s),
        MenuKind::Anvil { .. } | MenuKind::Smithing { .. } => super::combiner::quick_move(m, ctx, player, s),
        MenuKind::Enchanting { .. } => super::enchanting::quick_move(m, ctx, player, s),
        MenuKind::Grindstone { .. } => super::station::grindstone_quick_move(m, ctx, player, s),
        MenuKind::Stonecutter { .. } => super::station::stonecutter_quick_move(m, ctx, player, s),
        MenuKind::Loom { .. } => super::station::loom_quick_move(m, ctx, player, s),
        MenuKind::Cartography { .. } => super::station::cartography_quick_move(m, ctx, player, s),
        MenuKind::Crafter { .. } => super::crafter::quick_move(m, ctx, player, s),
        MenuKind::Lectern { .. } => ItemStack::EMPTY,
        MenuKind::Merchant { .. } => super::merchant::quick_move(m, ctx, player, s),
    }
}

/// The usual tail of a vanilla `quickMoveStack` after the moves: `setByPlayer(EMPTY)` or
/// `setChanged`, nothing moved → EMPTY, else `onTake` and the clicked copy.
pub fn quick_move_finish(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize, stack: ItemStack, clicked: ItemStack) -> ItemStack {
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    on_take(m, ctx, player, s, &stack);
    clicked
}

/// Common tail of the menus' quickMoveStack: write back, `onTake`, drop result leftovers.
fn quick_move_tail(
    m: &mut Menu,
    ctx: &mut Ctx,
    player: usize,
    s: usize,
    stack: ItemStack,
    clicked: ItemStack,
    result_slot: bool,
) -> ItemStack {
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    on_take(m, ctx, player, s, &stack);
    if result_slot && !stack.is_empty() {
        // vanilla player.drop(stack, false): leftovers of a quick craft that did not fit
        crate::entity::types::item::drop_from_player(ctx, player, stack, false, false);
    }
    clicked
}

/// vanilla CraftingMenu.quickMoveStack
fn crafting_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    if s == 0 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 10, 46, true) {
            return ItemStack::EMPTY;
        }
        let n = clicked.count - stack.count;
        if n > 0 {
            super::crafting::on_quick_craft(m, ctx, player, &clicked, n);
        }
    } else if (10..46).contains(&s) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 1, 10, false) {
            let ok = if s < 37 {
                move_item_stack_to(m, ctx, player, &mut stack, 37, 46, false)
            } else {
                move_item_stack_to(m, ctx, player, &mut stack, 10, 37, false)
            };
            if !ok {
                return ItemStack::EMPTY;
            }
        }
    } else if !move_item_stack_to(m, ctx, player, &mut stack, 10, 46, false) {
        return ItemStack::EMPTY;
    }
    quick_move_tail(m, ctx, player, s, stack, clicked, s == 0)
}

/// vanilla ChestMenu.quickMoveStack
fn chest_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize, n: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let len = m.slots.len();
    let moved = if s < n {
        move_item_stack_to(m, ctx, player, &mut stack, n, len, true)
    } else {
        move_item_stack_to(m, ctx, player, &mut stack, 0, n, false)
    };
    if !moved {
        return ItemStack::EMPTY;
    }
    // vanilla: stack empty → setByPlayer(EMPTY) else setChanged (the moved remainder is written)
    m.set(ctx, player, s, stack);
    clicked
}

/// vanilla InventoryMenu.quickMoveStack
fn inventory_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let eq = super::equippable_slot(&clicked);
    let armor_index = |e: &str| match e {
        "head" => Some(5),
        "chest" => Some(6),
        "legs" => Some(7),
        "feet" => Some(8),
        _ => None,
    };
    let ok = if s == 0 {
        let moved = move_item_stack_to(m, ctx, player, &mut stack, 9, 45, true);
        let n = clicked.count - stack.count;
        if moved && n > 0 {
            super::crafting::on_quick_craft(m, ctx, player, &clicked, n);
        }
        moved
    } else if (1..9).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 9, 45, false)
    } else if let Some(pos) = eq.as_deref().and_then(armor_index).filter(|p| m.get(ctx, player, *p).is_empty()) {
        move_item_stack_to(m, ctx, player, &mut stack, pos, pos + 1, false)
    } else if eq.as_deref() == Some("offhand") && m.get(ctx, player, 45).is_empty() {
        move_item_stack_to(m, ctx, player, &mut stack, 45, 46, false)
    } else if (9..36).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 36, 45, false)
    } else if (36..45).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 9, 36, false)
    } else {
        move_item_stack_to(m, ctx, player, &mut stack, 9, 45, false)
    };
    if !ok {
        return ItemStack::EMPTY;
    }
    quick_move_tail(m, ctx, player, s, stack, clicked, s == 0)
}
