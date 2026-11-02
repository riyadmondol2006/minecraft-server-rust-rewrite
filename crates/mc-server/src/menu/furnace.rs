//! vanilla `AbstractFurnaceMenu` (`FurnaceMenu`, `SmokerMenu`, `BlastFurnaceMenu`) with
//! `FurnaceFuelSlot` and `FurnaceResultSlot` (experience and recipe awards on take).
//!
//! Slots: ingredient, fuel, result of the block entity at `pos`; inventory 3..39. Data slots:
//! the block entity's lit remaining / lit total / cooking timer / cooking total.
//!
//! OWNERSHIP: agent C.

use mc_protocol::types::BlockPos;

use super::click::{move_item_stack_to, on_quick_craft, quick_move_finish};
use super::{Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::recipe::CookingKind;
use crate::recipe::furnace::FurnaceBlockEntity;

/// vanilla `AbstractFurnaceMenu(menuType, ..., container, data)`
pub fn furnace_menu(container_id: i32, kind: CookingKind, pos: BlockPos) -> Menu {
    let mut slots =
        vec![Slot::be(pos, 0, SlotKind::Normal), Slot::be(pos, 1, SlotKind::FurnaceFuel), Slot::be(pos, 2, SlotKind::FurnaceResult)];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Furnace { kind, pos }, slots)
}

/// The furnace block entity's data values (zeros when it is gone).
pub fn data(ctx: &Ctx, pos: BlockPos) -> [i32; 4] {
    ctx.level.block_entity(pos).and_then(|be| be.logic_as::<FurnaceBlockEntity>()).map(|f| f.data()).unwrap_or([0; 4])
}

/// vanilla `FurnaceResultSlot.checkTakeAchievements`
pub fn check_take_achievements(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    let n = m.result_remove_count.get();
    crate::advancement::stats::award_crafted(ctx, player, carried, n);
    if let MenuKind::Furnace { pos, .. } = m.kind {
        let used = ctx
            .level
            .block_entity_mut(pos)
            .and_then(|be| be.logic_as_mut::<FurnaceBlockEntity>())
            .map(|f| std::mem::take(&mut f.recipes_used))
            .unwrap_or_default();
        // vanilla awardUsedRecipesAndPopExperience(player): orbs at the player
        let at = ctx.players[player].pos;
        let ids = crate::recipe::furnace::pop_experience(ctx, &used, at);
        crate::advancement::recipe_book::award_recipes(ctx, player, &ids);
        let items: Vec<ItemStack> = ctx.level.block_entity(pos).and_then(|be| be.logic.container_ref().cloned()).unwrap_or_default();
        for id in &ids {
            crate::advancement::triggers::recipe_crafted(ctx, player, id, &items);
        }
        ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    }
    m.result_remove_count.set(0);
}

fn property_set(kind: CookingKind) -> &'static str {
    match kind {
        CookingKind::Smelting => "minecraft:furnace_input",
        CookingKind::Blasting => "minecraft:blast_furnace_input",
        CookingKind::Smoking => "minecraft:smoker_input",
        CookingKind::Campfire => "minecraft:campfire_input",
    }
}

/// vanilla `AbstractFurnaceMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize, kind: CookingKind) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let res = crate::item::resources::get();
    let ok = if s == 2 {
        let ok = move_item_stack_to(m, ctx, player, &mut stack, 3, 39, true);
        if ok {
            on_quick_craft(m, ctx, player, s, &stack, &clicked);
        }
        ok
    } else if s == 1 || s == 0 {
        move_item_stack_to(m, ctx, player, &mut stack, 3, 39, false)
    } else if res.recipes.property_set_contains(property_set(kind), &stack) {
        move_item_stack_to(m, ctx, player, &mut stack, 0, 1, false)
    } else if stack.has_component("minecraft:cooking_fuel") {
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
    quick_move_finish(m, ctx, player, s, stack, clicked)
}
