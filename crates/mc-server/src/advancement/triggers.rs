//! Advancement criterion triggers (vanilla `CriteriaTriggers` / the `*Trigger` classes' `trigger`
//! and `matches`), called by gameplay code at the vanilla call sites.
//!
//! OWNERSHIP: agent C.

use super::progress::trigger;
use super::tree::Spec;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `InventoryChangeTrigger.trigger(player, inventory, changed)`
pub fn inventory_changed(ctx: &mut Ctx, player: usize, changed: &ItemStack) {
    // vanilla Inventory: 36 main/hotbar + feet, legs, chest, head, offhand
    let p = &ctx.players[player];
    let slots: Vec<&ItemStack> = (9..45).chain(5..9).chain(std::iter::once(crate::game::player::OFFHAND_SLOT)).map(|i| &p.inventory[i]).collect();
    let (mut full, mut empty, mut occupied) = (0, 0, 0);
    for s in &slots {
        if s.is_empty() {
            empty += 1;
        } else {
            occupied += 1;
            if s.count >= s.max_stack_size() {
                full += 1;
            }
        }
    }
    let inv: Vec<ItemStack> = slots.into_iter().cloned().collect();
    trigger(ctx, player, "minecraft:inventory_changed", |_, c| {
        let Spec::InventoryChanged { items, occupied: o, full: f, empty: e } = &c.spec else { return false };
        if !(f.matches(full) && e.matches(empty) && o.matches(occupied)) {
            return false;
        }
        if items.is_empty() {
            return true;
        }
        if items.len() == 1 {
            return !changed.is_empty() && items[0].test(changed);
        }
        let mut remaining: Vec<&crate::predicate::ItemPredicate> = items.iter().collect();
        for s in &inv {
            if remaining.is_empty() {
                return true;
            }
            if !s.is_empty() {
                remaining.retain(|p| !p.test(s));
            }
        }
        remaining.is_empty()
    });
}

/// vanilla `RecipeUnlockedTrigger.trigger(player, recipe)`
pub fn recipe_unlocked(ctx: &mut Ctx, player: usize, recipe: &str) {
    trigger(ctx, player, "minecraft:recipe_unlocked", |_, c| matches!(&c.spec, Spec::RecipeUnlocked(r) if r.iter().any(|x| x == recipe)));
}

/// vanilla `RecipeCraftedTrigger.matches` (each ingredient predicate takes one distinct item)
fn crafted_matches(spec: &Spec, recipe: &str, items: &[ItemStack]) -> bool {
    let Spec::RecipeCrafted { recipes, ingredients } = spec else { return false };
    if !recipes.iter().any(|r| r == recipe) {
        return false;
    }
    let mut remaining: Vec<&crate::predicate::ItemPredicate> = ingredients.iter().collect();
    for it in items {
        if let Some(i) = remaining.iter().position(|p| p.test(it)) {
            remaining.remove(i);
        }
    }
    remaining.is_empty()
}

/// vanilla `ServerPlayer.triggerRecipeCrafted(recipe, items)`
pub fn recipe_crafted(ctx: &mut Ctx, player: usize, recipe: &str, items: &[ItemStack]) {
    trigger(ctx, player, "minecraft:recipe_crafted", |_, c| crafted_matches(&c.spec, recipe, items));
}

/// vanilla `CriteriaTriggers.CRAFTER_RECIPE_CRAFTED` (for agent B's crafter)
pub fn crafter_recipe_crafted(ctx: &mut Ctx, player: usize, recipe: &str, items: &[ItemStack]) {
    trigger(ctx, player, "minecraft:crafter_recipe_crafted", |_, c| crafted_matches(&c.spec, recipe, items));
}

fn item_trigger(ctx: &mut Ctx, player: usize, kind: &str, item: &ItemStack) {
    trigger(ctx, player, kind, |_, c| matches!(&c.spec, Spec::Item(p) if p.as_ref().is_none_or(|p| p.test(item))));
}

/// vanilla `CriteriaTriggers.CONSUME_ITEM.trigger(player, item)`
pub fn consume_item(ctx: &mut Ctx, player: usize, item: &ItemStack) {
    item_trigger(ctx, player, "minecraft:consume_item", item);
}

/// vanilla `FILLED_BUCKET` (buckets)
pub fn filled_bucket(ctx: &mut Ctx, player: usize, item: &ItemStack) {
    item_trigger(ctx, player, "minecraft:filled_bucket", item);
}

/// vanilla `USED_TOTEM` (for agent A's totems)
pub fn used_totem(ctx: &mut Ctx, player: usize, item: &ItemStack) {
    item_trigger(ctx, player, "minecraft:used_totem", item);
}

/// vanilla `CriteriaTriggers.ENCHANTED_ITEM.trigger(player, item, levels)`
pub fn enchanted_item(ctx: &mut Ctx, player: usize, item: &ItemStack, levels: i32) {
    trigger(ctx, player, "minecraft:enchanted_item", |_, c| {
        matches!(&c.spec, Spec::EnchantedItem { item: p, levels: l } if p.as_ref().is_none_or(|p| p.test(item)) && l.matches(levels))
    });
}

/// vanilla `CriteriaTriggers.BREWED_POTION.trigger(player, potion)`
pub fn brewed_potion(ctx: &mut Ctx, player: usize, potion: Option<&str>) {
    trigger(ctx, player, "minecraft:brewed_potion", |_, c| matches!(&c.spec, Spec::BrewedPotion(p) if p.is_none() || p.as_deref() == potion));
}

/// vanilla `CriteriaTriggers.CONSTRUCT_BEACON.trigger(player, levels)`
pub fn construct_beacon(ctx: &mut Ctx, player: usize, levels: i32) {
    trigger(ctx, player, "minecraft:construct_beacon", |_, c| matches!(&c.spec, Spec::ConstructBeacon(l) if l.matches(levels)));
}

/// vanilla `CriteriaTriggers.CHANGED_DIMENSION.trigger(player, from, to)`
pub fn changed_dimension(ctx: &mut Ctx, player: usize, from: &str, to: &str) {
    trigger(ctx, player, "minecraft:changed_dimension", |_, c| {
        matches!(&c.spec, Spec::ChangedDimension { from: f, to: t } if f.as_deref().is_none_or(|f| f == from) && t.as_deref().is_none_or(|t| t == to))
    });
}

/// vanilla `KilledTrigger.trigger(player, entity, source)` for `player_killed_entity` (agent A
/// calls this with the victim's loot snapshot; `killing_blow` damage predicates are not
/// evaluated yet: criteria with one never match).
pub fn player_killed_entity(ctx: &mut Ctx, player: usize, victim: std::sync::Arc<crate::predicate::entity::EntitySnapshot>, at: mc_protocol::types::Vec3) {
    let res = crate::item::resources::get();
    trigger(ctx, player, "minecraft:player_killed_entity", |ctx, c| {
        let Spec::Killed { entity, killing_blow } = &c.spec else { return false };
        if killing_blow.is_some() {
            return false;
        }
        let Some(h) = entity else { return true };
        let cond = match h {
            crate::loot::Holder::Direct(c) => Some(c.clone()),
            crate::loot::Holder::Ref(id) => res.loot.predicates.get(id).cloned(),
        };
        let params = crate::loot::LootParams { origin: Some(at), this_entity: Some(victim.clone()), ..Default::default() };
        cond.is_some_and(|c| crate::loot::world::test_condition(ctx, &c, &params))
    });
}
