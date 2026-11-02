//! Work-station menus without block entities: vanilla `GrindstoneMenu`, `StonecutterMenu`,
//! `LoomMenu`, `CartographyTableMenu`.
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, List, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use super::click::{move_item_stack_to, on_quick_craft, quick_move_finish};
use super::{Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::enchant;
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;

// ---- grindstone ----------------------------------------------------------------------------------

/// vanilla `GrindstoneMenu(containerId, inventory, access)`
pub fn grindstone_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![
        Slot::local(0, SlotKind::Filter(Filter::Grindstone)),
        Slot::local(1, SlotKind::Filter(Filter::Grindstone)),
        Slot::local(2, SlotKind::Result),
    ];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Grindstone { pos }, slots)
}

/// vanilla `GrindstoneMenu.createResult`
pub fn grindstone_create_result(m: &Menu, ctx: &mut Ctx, player: usize) {
    let out = grindstone_compute(&m.local_item(0), &m.local_item(1));
    m.set_local_raw(2, out);
    m.broadcast_ref(ctx, player);
}

/// vanilla `GrindstoneMenu.computeResult`
pub fn grindstone_compute(input: &ItemStack, additional: &ItemStack) -> ItemStack {
    if input.is_empty() && additional.is_empty() {
        return ItemStack::EMPTY;
    }
    if input.count > 1 || additional.count > 1 {
        return ItemStack::EMPTY;
    }
    if input.is_empty() || additional.is_empty() {
        let item = if !input.is_empty() { input } else { additional };
        if !enchant::has_any_enchantments(item) {
            return ItemStack::EMPTY;
        }
        return remove_non_curses(item.clone());
    }
    merge_items(input, additional)
}

/// vanilla `GrindstoneMenu.mergeItems`
fn merge_items(input: &ItemStack, additional: &ItemStack) -> ItemStack {
    if input.item != additional.item {
        return ItemStack::EMPTY;
    }
    let durability = input.max_damage().max(additional.max_damage());
    let remaining1 = input.max_damage() - input.damage_value();
    let remaining2 = additional.max_damage() - additional.damage_value();
    let remaining = remaining1.wrapping_add(remaining2).wrapping_add(durability.wrapping_mul(5) / 100);
    let mut count = 1;
    if !input.is_damageable_item() {
        if input.max_stack_size() < 2 || input != additional {
            return ItemStack::EMPTY;
        }
        count = 2;
    }
    let mut out = input.copy_with_count(count);
    if out.is_damageable_item() {
        out.set_component("minecraft:max_damage", Tag::Int(durability));
        out.set_damage_value((durability.wrapping_sub(remaining)).max(0));
    }
    // vanilla mergeEnchantsFrom(newItem, additional)
    let source = enchant::enchantments_for_crafting(additional);
    enchant::update_enchantments_returning(&mut out, |list| {
        for (id, level) in &source {
            let current = list.iter().find(|(k, _)| k == id).map(|(_, l)| *l).unwrap_or(0);
            if !enchant::is_curse(id) || current == 0 {
                enchant::upgrade(list, id, *level);
            }
        }
    });
    remove_non_curses(out)
}

/// vanilla `GrindstoneMenu.removeNonCursesFrom`
fn remove_non_curses(mut item: ItemStack) -> ItemStack {
    let kept = enchant::update_enchantments_returning(&mut item, |list| list.retain(|(id, _)| enchant::is_curse(id)));
    if item.is("minecraft:enchanted_book")
        && kept.is_empty()
        && let Some(book) = mc_data::registries::ITEM.id_of("minecraft:book")
    {
        item = item.transmute_copy(book as i32, item.count);
    }
    let mut repair_cost = 0;
    for _ in 0..kept.len() {
        repair_cost = super::combiner::increased_repair_cost(repair_cost);
    }
    item.set_component("minecraft:repair_cost", Tag::Int(repair_cost));
    item
}

/// vanilla `getExperienceFromItem` (sum of non-curse min costs)
fn experience_from_item(s: &ItemStack) -> i32 {
    let res = crate::item::resources::get();
    let mut amount = 0;
    for (id, lvl) in enchant::enchantments_for_crafting(s) {
        if !enchant::is_curse(&id)
            && let Some(e) = res.enchantments.get(&id)
        {
            amount += e.min_cost.calculate(lvl);
        }
    }
    amount
}

/// vanilla grindstone result slot `onTake`
pub fn grindstone_on_take(m: &Menu, ctx: &mut Ctx, player: usize) {
    if let MenuKind::Grindstone { pos } = m.kind {
        let amount = experience_from_item(&m.local_item(0)) + experience_from_item(&m.local_item(1));
        let xp = if amount > 0 {
            let half = (amount as f64 / 2.0).ceil() as i32;
            half + ctx.level.random.next_int_bound(half)
        } else {
            0
        };
        crate::entity::types::experience_orb::award(ctx, Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5), xp);
        ctx.level_event(None, 1042, pos, 0);
    }
    m.set(ctx, player, 0, ItemStack::EMPTY);
    m.set(ctx, player, 1, ItemStack::EMPTY);
}

/// vanilla `GrindstoneMenu.quickMoveStack`
pub fn grindstone_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let (input, additional) = (m.local_item(0), m.local_item(1));
    if s == 2 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 3, 39, true) {
            return ItemStack::EMPTY;
        }
        on_quick_craft(m, ctx, player, s, &stack, &clicked);
    } else if s == 0 || s == 1 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 3, 39, false) {
            return ItemStack::EMPTY;
        }
    } else if input.is_empty() || additional.is_empty() {
        if !move_item_stack_to(m, ctx, player, &mut stack, 0, 2, false) {
            return ItemStack::EMPTY;
        }
    } else if (3..30).contains(&s) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 30, 39, false) {
            return ItemStack::EMPTY;
        }
    } else if (30..39).contains(&s) && !move_item_stack_to(m, ctx, player, &mut stack, 3, 30, false) {
        return ItemStack::EMPTY;
    }
    quick_move_finish(m, ctx, player, s, stack, clicked)
}

// ---- stonecutter ---------------------------------------------------------------------------------

/// vanilla `StonecutterMenu(containerId, inventory, access)`
pub fn stonecutter_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![Slot::local(0, SlotKind::Normal), Slot::local(1, SlotKind::Result)];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Stonecutter { pos }, slots)
}

/// vanilla `StonecutterMenu.slotsChanged` (only when the input item type changes)
pub fn stonecutter_slots_changed(m: &Menu, _ctx: &mut Ctx, _player: usize) {
    let input = m.local_item(0);
    let last = m.state.borrow().last_input.clone();
    // vanilla `!input.is(this.input.getItem())` (empty stacks are air)
    let same = if input.is_empty() || last.is_empty() { input.is_empty() == last.is_empty() } else { input.item == last.item };
    if !same {
        m.state.borrow_mut().last_input = input.clone();
        stonecutter_setup_recipe_list(m, &input);
    }
}

/// vanilla `setupRecipeList`
fn stonecutter_setup_recipe_list(m: &Menu, item: &ItemStack) {
    let recipes = if item.is_empty() {
        Vec::new()
    } else {
        let res = crate::item::resources::get();
        res.recipes.stonecutting_for(item).into_iter().map(|r| r.id.clone()).collect()
    };
    let mut st = m.state.borrow_mut();
    st.selected = -1;
    st.recipes = recipes;
    drop(st);
    // vanilla resultSlot.set(EMPTY) (ResultContainer: no notification)
    m.set_local_raw(1, ItemStack::EMPTY);
}

/// vanilla `setupResultSlot(index)`
fn stonecutter_setup_result(m: &Menu, ctx: &mut Ctx, player: usize, index: i32) {
    let id = {
        let st = m.state.borrow();
        (index >= 0 && (index as usize) < st.recipes.len()).then(|| st.recipes[index as usize].clone())
    };
    let res = crate::item::resources::get();
    match id.as_deref().and_then(|i| res.recipes.by_id(i)) {
        Some(r) => {
            let out = match &r.kind {
                crate::recipe::RecipeKind::Stonecutting { result, .. } => result.create(),
                _ => ItemStack::EMPTY,
            };
            m.state.borrow_mut().result_recipe = Some(r.id.clone());
            m.set_local_raw(1, out);
        }
        None => {
            m.set_local_raw(1, ItemStack::EMPTY);
            m.state.borrow_mut().result_recipe = None;
        }
    }
    m.broadcast_ref(ctx, player);
}

/// vanilla `StonecutterMenu.clickMenuButton`
pub fn stonecutter_click_button(m: &mut Menu, ctx: &mut Ctx, player: usize, button: i32) -> bool {
    if m.state.borrow().selected == button {
        return false;
    }
    let valid = button >= 0 && (button as usize) < m.state.borrow().recipes.len();
    if valid {
        m.state.borrow_mut().selected = button;
        stonecutter_setup_result(m, ctx, player, button);
    }
    true
}

/// vanilla stonecutter result slot `onTake`
pub fn stonecutter_on_take(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    crate::advancement::stats::award_crafted(ctx, player, carried, carried.count);
    super::combiner::award_result_recipe(m, ctx, player, &[m.local_item(0)]);
    // vanilla inputSlot.remove(1)
    let mut input = m.local_item(0);
    let removed = input.split(1);
    if !removed.is_empty() {
        m.set(ctx, player, 0, input);
        let sel = m.state.borrow().selected;
        stonecutter_setup_result(m, ctx, player, sel);
    }
    play_take_sound(m, ctx, "minecraft:ui.stonecutter.take_result");
}

/// vanilla `lastSoundTime` gate (one take sound per game tick)
fn play_take_sound(m: &Menu, ctx: &mut Ctx, sound: &str) {
    let Some(pos) = m.block_pos() else { return };
    let t = ctx.game_time();
    if m.state.borrow().last_sound_time != t {
        ctx.play_block_sound(None, pos, sound, sound_source::BLOCKS, 1.0, 1.0);
        m.state.borrow_mut().last_sound_time = t;
    }
}

/// vanilla `StonecutterMenu.quickMoveStack`
pub fn stonecutter_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let res = crate::item::resources::get();
    if s == 1 {
        // vanilla item.onCraftedBy(stack, player): no server-side effect for stonecutter outputs
        if !move_item_stack_to(m, ctx, player, &mut stack, 2, 38, true) {
            return ItemStack::EMPTY;
        }
        on_quick_craft(m, ctx, player, s, &stack, &clicked);
    } else if s == 0 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 2, 38, false) {
            return ItemStack::EMPTY;
        }
    } else if !res.recipes.stonecutting_for(&stack).is_empty() {
        if !move_item_stack_to(m, ctx, player, &mut stack, 0, 1, false) {
            return ItemStack::EMPTY;
        }
    } else if (2..29).contains(&s) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 29, 38, false) {
            return ItemStack::EMPTY;
        }
    } else if (29..38).contains(&s) && !move_item_stack_to(m, ctx, player, &mut stack, 2, 29, false) {
        return ItemStack::EMPTY;
    }
    // vanilla: setByPlayer(EMPTY) if empty, then setChanged() in every case
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    super::click::on_take(m, ctx, player, s, &stack);
    if s == 1 {
        // vanilla player.drop(stack, false): what did not fit
        crate::entity::types::item::drop_from_player(ctx, player, stack, false, false);
    }
    m.broadcast_ref(ctx, player);
    clicked
}

// ---- loom ----------------------------------------------------------------------------------------

/// vanilla `LoomMenu(containerId, inventory, access)`
pub fn loom_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![
        Slot::local(0, SlotKind::Filter(Filter::LoomBanner)),
        Slot::local(1, SlotKind::Filter(Filter::LoomDye)),
        Slot::local(2, SlotKind::Filter(Filter::LoomPattern)),
        Slot::local(3, SlotKind::Result),
    ];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Loom { pos }, slots)
}

/// vanilla `LoomMenu.isDyeItem`
pub fn is_loom_dye(s: &ItemStack) -> bool {
    crate::item::resources::get().item_in_tag("minecraft:loom_dyes", s.item) && s.has_component("minecraft:dye")
}
/// vanilla `LoomMenu.isPatternItem`
pub fn is_loom_pattern(s: &ItemStack) -> bool {
    crate::item::resources::get().item_in_tag("minecraft:loom_patterns", s.item) && s.has_component("minecraft:provides_banner_patterns")
}
fn is_banner(s: &ItemStack) -> bool {
    !s.is_empty() && crate::block::registry::item_is_instance(s.item, "BannerItem")
}

/// Banner pattern names of a `minecraft:banner_pattern` tag (tag order).
fn banner_pattern_tag(tag: &str) -> Vec<String> {
    let res = crate::item::resources::get();
    let t = mc_registry::qualified(tag.trim_start_matches('#'));
    let names = res.registry_names.get("minecraft:banner_pattern").cloned().unwrap_or_default();
    res.tag_ids("minecraft:banner_pattern", &t)
        .map(|ids| ids.iter().filter_map(|i| names.get(*i as usize).cloned()).collect())
        .unwrap_or_default()
}

/// vanilla `getSelectablePatterns(patternStack)`
fn selectable_patterns(pattern: &ItemStack) -> Vec<String> {
    if pattern.is_empty() {
        return banner_pattern_tag("minecraft:no_item_required");
    }
    match pattern.component("minecraft:provides_banner_patterns").as_deref() {
        Some(Tag::String(s)) if s.starts_with('#') => banner_pattern_tag(s),
        Some(Tag::String(s)) => vec![mc_registry::qualified(s)],
        Some(Tag::List(l)) => l.iter().filter_map(|t| t.as_str().map(mc_registry::qualified)).collect(),
        _ => Vec::new(),
    }
}

/// vanilla `LoomMenu.slotsChanged`
pub fn loom_slots_changed(m: &Menu, ctx: &mut Ctx, player: usize) {
    let banner = m.local_item(0);
    let dye = m.local_item(1);
    let pattern = m.local_item(2);
    if banner.is_empty() || dye.is_empty() {
        m.set_local_raw(3, ItemStack::EMPTY);
        let mut st = m.state.borrow_mut();
        st.patterns.clear();
        st.selected = -1;
        return;
    }
    let (selected, previous) = {
        let st = m.state.borrow();
        (st.selected, st.patterns.clone())
    };
    let valid = selected >= 0 && (selected as usize) < previous.len();
    let patterns = selectable_patterns(&pattern);
    let to_display;
    if patterns.len() == 1 {
        m.state.borrow_mut().selected = 0;
        to_display = Some(patterns[0].clone());
    } else if !valid {
        m.state.borrow_mut().selected = -1;
        to_display = None;
    } else {
        let value = previous[selected as usize].clone();
        match patterns.iter().position(|p| *p == value) {
            Some(i) => {
                m.state.borrow_mut().selected = i as i32;
                to_display = Some(value);
            }
            None => {
                m.state.borrow_mut().selected = -1;
                to_display = None;
            }
        }
    }
    m.state.borrow_mut().patterns = patterns;
    match to_display {
        Some(p) => {
            let layers = banner.component("minecraft:banner_patterns").and_then(|t| t.as_list().map(|l| l.len())).unwrap_or(0);
            if layers >= 6 {
                m.state.borrow_mut().selected = -1;
                m.set_local_raw(3, ItemStack::EMPTY);
            } else {
                loom_setup_result(m, &p);
            }
        }
        None => m.set_local_raw(3, ItemStack::EMPTY),
    }
    m.broadcast_ref(ctx, player);
}

/// vanilla `LoomMenu.setupResultSlot`
fn loom_setup_result(m: &Menu, pattern: &str) {
    let banner = m.local_item(0);
    let dye = m.local_item(1);
    let mut out = ItemStack::EMPTY;
    if !banner.is_empty()
        && !dye.is_empty()
        && let Some(color) = dye.component("minecraft:dye").and_then(|t| t.as_str().map(str::to_owned))
    {
        out = banner.copy_with_count(1);
        let mut layers: Vec<Compound> =
            out.component("minecraft:banner_patterns").and_then(|t| t.as_list().map(|l| l.as_compounds().to_vec())).unwrap_or_default();
        let mut layer = Compound::new();
        layer.insert("pattern".into(), Tag::String(pattern.to_owned()));
        layer.insert("color".into(), Tag::String(color));
        layers.push(layer);
        out.set_component("minecraft:banner_patterns", Tag::List(List::Compound(layers)));
    }
    if out != m.local_item(3) {
        m.set_local_raw(3, out);
    }
}

/// vanilla `LoomMenu.clickMenuButton`
pub fn loom_click_button(m: &mut Menu, ctx: &mut Ctx, _player: usize, button: i32) -> bool {
    let p = {
        let st = m.state.borrow();
        (button >= 0 && (button as usize) < st.patterns.len()).then(|| st.patterns[button as usize].clone())
    };
    let _ = ctx;
    match p {
        Some(p) => {
            m.state.borrow_mut().selected = button;
            loom_setup_result(m, &p);
            true
        }
        None => false,
    }
}

/// vanilla loom result slot `onTake`
pub fn loom_on_take(m: &Menu, ctx: &mut Ctx, player: usize) {
    for i in 0..2 {
        let mut s = m.local_item(i);
        if !s.is_empty() {
            s.shrink(1);
            m.set(ctx, player, i, s);
        }
    }
    if m.local_item(0).is_empty() || m.local_item(1).is_empty() {
        m.state.borrow_mut().selected = -1;
    }
    play_take_sound(m, ctx, "minecraft:ui.loom.take_result");
}

/// vanilla `LoomMenu.quickMoveStack`
pub fn loom_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let ok = if s == 3 {
        let ok = move_item_stack_to(m, ctx, player, &mut stack, 4, 40, true);
        if ok {
            on_quick_craft(m, ctx, player, s, &stack, &clicked);
        }
        ok
    } else if s < 3 {
        move_item_stack_to(m, ctx, player, &mut stack, 4, 40, false)
    } else if is_banner(&stack) {
        move_item_stack_to(m, ctx, player, &mut stack, 0, 1, false)
    } else if is_loom_dye(&stack) {
        move_item_stack_to(m, ctx, player, &mut stack, 1, 2, false)
    } else if is_loom_pattern(&stack) {
        move_item_stack_to(m, ctx, player, &mut stack, 2, 3, false)
    } else if (4..31).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 31, 40, false)
    } else if (31..40).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 4, 31, false)
    } else {
        true
    };
    if !ok {
        return ItemStack::EMPTY;
    }
    quick_move_finish(m, ctx, player, s, stack, clicked)
}

// ---- cartography table ---------------------------------------------------------------------------

/// vanilla `CartographyTableMenu(containerId, inventory, access)`
pub fn cartography_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![
        Slot::local(0, SlotKind::Filter(Filter::CartographyMap)),
        Slot::local(1, SlotKind::Filter(Filter::CartographyAdditional)),
        Slot::local(2, SlotKind::Result),
    ];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Cartography { pos }, slots)
}

/// vanilla `CartographyTableMenu.slotsChanged`
pub fn cartography_slots_changed(m: &Menu, ctx: &mut Ctx, player: usize) {
    let map = m.local_item(0);
    let additional = m.local_item(1);
    let result = m.local_item(2);
    if !result.is_empty() && (map.is_empty() || additional.is_empty()) {
        m.set_local_raw(2, ItemStack::EMPTY);
    } else if !map.is_empty() && !additional.is_empty() {
        cartography_setup_result(m, ctx, player, &map, &additional, &result);
    }
}

/// vanilla `setupResultSlot`
fn cartography_setup_result(m: &Menu, ctx: &mut Ctx, player: usize, map: &ItemStack, additional: &ItemStack, result: &ItemStack) {
    let Some(data) = crate::item::maps::saved_data(ctx, map) else { return };
    let res = crate::item::resources::get();
    let out =
        if additional.is("minecraft:paper") && res.item_in_tag("minecraft:extendable_maps", map.item) && !data.locked && data.scale < 4 {
            let mut r = map.copy_with_count(1);
            r.set_component("minecraft:map_post_processing", Tag::String("scale".into()));
            r
        } else if additional.is("minecraft:glass_pane") && !data.locked {
            let mut r = map.copy_with_count(1);
            r.set_component("minecraft:map_post_processing", Tag::String("lock".into()));
            r
        } else if additional.is("minecraft:map") {
            map.copy_with_count(2)
        } else {
            m.set_local_raw(2, ItemStack::EMPTY);
            m.broadcast_ref(ctx, player);
            return;
        };
    m.broadcast_ref(ctx, player);
    if out != *result {
        m.set_local_raw(2, out);
        m.broadcast_ref(ctx, player);
    }
}

/// vanilla cartography result slot `onTake` (the `MapItem.onCraftedBy` post-processing of the
/// taken stack is applied where it is removed, see `click::try_remove`)
pub fn cartography_on_take(m: &Menu, ctx: &mut Ctx, player: usize, _carried: &ItemStack) {
    for i in 0..2 {
        let mut s = m.local_item(i);
        if !s.is_empty() {
            s.shrink(1);
            m.set(ctx, player, i, s);
        }
    }
    play_take_sound(m, ctx, "minecraft:ui.cartography_table.take_result");
}

/// vanilla `CartographyTableMenu.quickMoveStack`
pub fn cartography_quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let ok = if s == 2 {
        crate::item::maps::on_crafted_post_process(ctx, &mut stack);
        let ok = move_item_stack_to(m, ctx, player, &mut stack, 3, 39, true);
        if ok {
            on_quick_craft(m, ctx, player, s, &stack, &clicked);
        }
        ok
    } else if s == 0 || s == 1 {
        move_item_stack_to(m, ctx, player, &mut stack, 3, 39, false)
    } else if stack.has_component("minecraft:map_id") {
        move_item_stack_to(m, ctx, player, &mut stack, 0, 1, false)
    } else if stack.is("minecraft:paper") || stack.is("minecraft:map") || stack.is("minecraft:glass_pane") {
        move_item_stack_to(m, ctx, player, &mut stack, 1, 2, false)
    } else if (3..30).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 30, 39, false)
    } else if (30..39).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 3, 30, false)
    } else {
        true
    };
    if !ok {
        return ItemStack::EMPTY;
    }
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    super::click::on_take(m, ctx, player, s, &stack);
    m.broadcast_ref(ctx, player);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grindstone_disenchants_and_resets_cost() {
        if crate::item::resources::install_vanilla_for_tests().is_none() {
            return;
        }
        let mut sword = ItemStack::of("minecraft:diamond_sword", 1).unwrap();
        enchant::enchant(&mut sword, "minecraft:sharpness", 3);
        enchant::enchant(&mut sword, "minecraft:vanishing_curse", 1);
        sword.set_component("minecraft:repair_cost", Tag::Int(7));
        let out = grindstone_compute(&sword, &ItemStack::EMPTY);
        let left = enchant::enchantments_for_crafting(&out);
        assert_eq!(left, vec![("minecraft:vanishing_curse".to_owned(), 1)]);
        // one curse left → repair cost 1
        assert_eq!(out.component("minecraft:repair_cost").and_then(|t| t.as_i32()), Some(1));
        // two damaged swords combine with a 5% bonus
        let mut a = ItemStack::of("minecraft:diamond_sword", 1).unwrap();
        a.set_damage_value(1000);
        let mut b = a.clone();
        b.set_damage_value(1200);
        let m = grindstone_compute(&a, &b);
        // remaining 561 + 361 + 1561*5/100 (78) = 1000 → damage 561
        assert_eq!(m.damage_value(), 561);
        // book with only non-curses becomes a plain book
        let mut book = ItemStack::of("minecraft:enchanted_book", 1).unwrap();
        enchant::enchant(&mut book, "minecraft:mending", 1);
        assert!(grindstone_compute(&book, &ItemStack::EMPTY).is("minecraft:book"));
    }
}
