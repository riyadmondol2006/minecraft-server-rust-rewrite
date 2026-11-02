//! vanilla `EnchantmentMenu` (enchanting table): seeded offers from the player's enchantment
//! seed and the surrounding bookshelves, lapis cost, clues, `clickMenuButton`.
//!
//! Layout: item slot (local 0, max 1), lapis slot (local 1), inventory 2..38. Data slots:
//! costs[0..3], enchantment seed, enchant clues[0..3], level clues[0..3].
//!
//! OWNERSHIP: agent C.

use mc_protocol::types::BlockPos;
use mc_worldgen::random::LegacyRandom;

use super::click::{move_item_stack_to, quick_move_finish};
use super::{Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::enchant::{self, Enchantment};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `EnchantmentMenu(containerId, inventory, access)` (seed = the player's)
pub fn enchanting_menu(container_id: i32, pos: BlockPos, seed: i32) -> Menu {
    let mut slots = vec![Slot::local(0, SlotKind::Filter(Filter::EnchantItem)), Slot::local(1, SlotKind::Filter(Filter::Lapis))];
    standard_inventory_slots(&mut slots);
    let m = Menu::new(container_id, MenuKind::Enchanting { pos }, slots);
    m.state.borrow_mut().enchantment_seed = seed;
    m
}

/// vanilla `EnchantingTableBlock.BOOKSHELF_OFFSETS`
pub fn bookshelf_offsets() -> impl Iterator<Item = (i32, i32, i32)> {
    (-2..=2)
        .flat_map(|x| (0..=1).flat_map(move |y| (-2..=2).map(move |z| (x, y, z))))
        .filter(|&(x, _, z): &(i32, i32, i32)| x.abs() == 2 || z.abs() == 2)
}

/// vanilla `EnchantingTableBlock.isValidBookShelf`
pub fn is_valid_bookshelf(ctx: &Ctx, pos: BlockPos, (x, y, z): (i32, i32, i32)) -> bool {
    let provider = ctx.block_state(BlockPos::new(pos.x + x, pos.y + y, pos.z + z));
    // vanilla: offset.getX() / 2 (int division, toward zero)
    let between = ctx.block_state(BlockPos::new(pos.x + x / 2, pos.y + y, pos.z + z / 2));
    ctx.block_in_tag("minecraft:enchantment_power_provider", provider.block())
        && ctx.block_in_tag("minecraft:enchantment_power_transmitter", between.block())
}

/// Bookshelves counted by `slotsChanged`.
pub fn bookcases(ctx: &Ctx, pos: BlockPos) -> i32 {
    bookshelf_offsets().filter(|o| is_valid_bookshelf(ctx, pos, *o)).count() as i32
}

/// `#minecraft:in_enchanting_table` in tag order.
fn table_enchantments(res: &crate::item::resources::Resources) -> Option<Vec<&Enchantment>> {
    let names = res.enchantment_tags.get("minecraft:in_enchanting_table")?;
    Some(names.iter().filter_map(|n| res.enchantments.get(n)).collect())
}

/// vanilla `EnchantmentMenu.getEnchantmentList` (re-seeds the menu random with `seed + slot`)
pub fn enchantment_list(rng: &mut LegacyRandom, seed: i32, item: &ItemStack, slot: i32, cost: i32) -> Vec<(String, i32)> {
    rng.set_seed(seed.wrapping_add(slot) as i64);
    let res = crate::item::resources::get();
    let Some(source) = table_enchantments(&res) else { return Vec::new() };
    let mut list: Vec<(String, i32)> =
        enchant::select_enchantment(rng, item, cost, &source).into_iter().map(|(e, l)| (e.id.clone(), l)).collect();
    if item.is("minecraft:book") && list.len() > 1 {
        let i = rng.next_int_bound(list.len() as i32) as usize;
        list.remove(i);
    }
    list
}

/// The three offers for `item` with `bookcases` shelves and `seed` (vanilla `slotsChanged`
/// body): (costs, enchant clues as registry ids, level clues).
pub fn offers(seed: i32, bookcases: i32, item: &ItemStack) -> ([i32; 3], [i32; 3], [i32; 3]) {
    let mut rng = LegacyRandom::new(seed as i64);
    let mut costs = [0; 3];
    let mut clue = [-1; 3];
    let mut level = [-1; 3];
    for (i, cost) in costs.iter_mut().enumerate() {
        *cost = enchant::enchantment_cost(&mut rng, i as i32, bookcases, item);
        if *cost < i as i32 + 1 {
            *cost = 0;
        }
    }
    let res = crate::item::resources::get();
    for i in 0..3 {
        if costs[i] > 0 {
            let list = enchantment_list(&mut rng, seed, item, i as i32, costs[i]);
            if !list.is_empty() {
                let pick = rng.next_int_bound(list.len() as i32) as usize;
                let (id, lvl) = &list[pick];
                clue[i] = res.enchantments.list.iter().position(|e| &e.id == id).map(|p| p as i32).unwrap_or(-1);
                level[i] = *lvl;
            }
        }
    }
    (costs, clue, level)
}

/// vanilla `ItemStack.isEnchantable`: has `enchantable` and an empty `enchantments` component
pub fn is_enchantable(s: &ItemStack) -> bool {
    s.has_component("minecraft:enchantable")
        && s.component("minecraft:enchantments").and_then(|t| t.as_compound().map(|c| c.is_empty())).unwrap_or(false)
}

/// vanilla `EnchantmentMenu.slotsChanged`
pub fn slots_changed(m: &Menu, ctx: &mut Ctx, player: usize) {
    let MenuKind::Enchanting { pos } = m.kind else { return };
    let item = m.local_item(0);
    if item.is_empty() || !is_enchantable(&item) {
        let mut st = m.state.borrow_mut();
        st.costs = [0; 3];
        st.enchant_clue = [-1; 3];
        st.level_clue = [-1; 3];
        return;
    }
    let shelves = bookcases(ctx, pos);
    let seed = m.state.borrow().enchantment_seed;
    let (costs, clue, level) = offers(seed, shelves, &item);
    {
        let mut st = m.state.borrow_mut();
        st.costs = costs;
        st.enchant_clue = clue;
        st.level_clue = level;
    }
    m.broadcast_ref(ctx, player);
}

/// The player's enchantment seed (vanilla `Player.enchantmentSeed`, saved as `XpSeed`).
pub fn player_seed(ctx: &Ctx, player: usize) -> i32 {
    ctx.players[player].saved_raw.get("XpSeed").and_then(|t| t.as_i32()).unwrap_or(0)
}

/// vanilla `Player.onEnchantmentPerformed`
fn on_enchantment_performed(ctx: &mut Ctx, player: usize, cost: i32) {
    let p = &mut ctx.players[player];
    p.experience_level -= cost;
    if p.experience_level < 0 {
        p.experience_level = 0;
        p.experience_progress = 0.0;
        p.total_experience = 0;
    }
    p.last_sent_exp = -1;
    let seed = p.random.next_int();
    p.saved_raw.insert("XpSeed".into(), mc_nbt::Tag::Int(seed));
}

/// vanilla `EnchantmentMenu.clickMenuButton`
pub fn click_menu_button(m: &mut Menu, ctx: &mut Ctx, player: usize, button: i32) -> bool {
    let MenuKind::Enchanting { pos } = m.kind else { return false };
    if !(0..3).contains(&button) {
        tracing::error!("{} pressed invalid button id: {button}", ctx.players[player].profile.name);
        return false;
    }
    let item = m.local_item(0);
    let mut currency = m.local_item(1);
    let cost_levels = button + 1;
    let infinite = ctx.players[player].has_infinite_materials();
    let slot_cost = m.state.borrow().costs[button as usize];
    if ((currency.is_empty() || currency.count < cost_levels) && !infinite) || slot_cost <= 0 || item.is_empty() {
        return false;
    }
    let xp = ctx.players[player].experience_level;
    if !((xp >= cost_levels && xp >= slot_cost) || infinite) {
        return false;
    }
    let seed = m.state.borrow().enchantment_seed;
    let mut rng = LegacyRandom::new(0);
    let list = enchantment_list(&mut rng, seed, &item, button, slot_cost);
    if !list.is_empty() {
        on_enchantment_performed(ctx, player, cost_levels);
        let mut out = item;
        if out.is("minecraft:book")
            && let Some(id) = mc_data::registries::ITEM.id_of("minecraft:enchanted_book")
        {
            out = out.transmute_copy(id as i32, out.count);
        }
        for (id, level) in &list {
            enchant::enchant(&mut out, id, *level);
        }
        m.set_local_raw(0, out.clone());
        // vanilla currency.consume(cost, player): not in creative
        if !infinite {
            currency.shrink(cost_levels);
        }
        if currency.is_empty() {
            m.set_local_raw(1, ItemStack::EMPTY);
        } else {
            m.set_local_raw(1, currency);
        }
        crate::advancement::stats::award_custom(ctx, player, "minecraft:enchant_item", 1);
        crate::advancement::triggers::enchanted_item(ctx, player, &out, cost_levels);
        // vanilla enchantSlots.setChanged() → slotsChanged (with the old seed), then the new
        // seed and slotsChanged again
        slots_changed(m, ctx, player);
        m.state.borrow_mut().enchantment_seed = player_seed(ctx, player);
        slots_changed(m, ctx, player);
        let pitch = ctx.level.random.next_float() * 0.1 + 0.9;
        ctx.play_block_sound(None, pos, "minecraft:block.enchantment_table.use", crate::game::ctx::sound_source::BLOCKS, 1.0, pitch);
    }
    true
}

/// vanilla `EnchantmentMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    if s == 0 || s == 1 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 2, 38, true) {
            return ItemStack::EMPTY;
        }
    } else if stack.is("minecraft:lapis_lazuli") {
        if !move_item_stack_to(m, ctx, player, &mut stack, 1, 2, true) {
            return ItemStack::EMPTY;
        }
    } else if m.get(ctx, player, 0).is_empty() && m.may_place(0, &stack) {
        let single = stack.copy_with_count(1);
        stack.shrink(1);
        m.set(ctx, player, 0, single);
    } else {
        return ItemStack::EMPTY;
    }
    quick_move_finish(m, ctx, player, s, stack, clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookshelf_ring() {
        let v: Vec<_> = bookshelf_offsets().collect();
        // a 5×5 ring (16 positions) on two layers
        assert_eq!(v.len(), 32);
        assert!(v.iter().all(|(x, y, z)| (x.abs() == 2 || z.abs() == 2) && (0..=1).contains(y)));
    }
}
