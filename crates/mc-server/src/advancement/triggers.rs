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
    let slots: Vec<&ItemStack> =
        (9..45).chain(5..9).chain(std::iter::once(crate::game::player::OFFHAND_SLOT)).map(|i| &p.inventory[i]).collect();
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

/// vanilla `ShotCrossbowTrigger.trigger(player, crossbow)`
pub fn shot_crossbow(ctx: &mut Ctx, player: usize, crossbow: &ItemStack) {
    trigger(ctx, player, "minecraft:shot_crossbow", |_, c| matches!(&c.spec, Spec::Item(p) if p.as_ref().is_none_or(|p| p.test(crossbow))));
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
    trigger(
        ctx,
        player,
        "minecraft:enchanted_item",
        |_, c| matches!(&c.spec, Spec::EnchantedItem { item: p, levels: l } if p.as_ref().is_none_or(|p| p.test(item)) && l.matches(levels)),
    );
}

/// vanilla `CriteriaTriggers.BREWED_POTION.trigger(player, potion)`
pub fn brewed_potion(ctx: &mut Ctx, player: usize, potion: Option<&str>) {
    trigger(
        ctx,
        player,
        "minecraft:brewed_potion",
        |_, c| matches!(&c.spec, Spec::BrewedPotion(p) if p.is_none() || p.as_deref() == potion),
    );
}

/// vanilla `CriteriaTriggers.CONSTRUCT_BEACON.trigger(player, levels)`
pub fn construct_beacon(ctx: &mut Ctx, player: usize, levels: i32) {
    trigger(ctx, player, "minecraft:construct_beacon", |_, c| matches!(&c.spec, Spec::ConstructBeacon(l) if l.matches(levels)));
}

/// vanilla `CriteriaTriggers.CHANGED_DIMENSION.trigger(player, from, to)`
pub fn changed_dimension(ctx: &mut Ctx, player: usize, from: &str, to: &str) {
    trigger(
        ctx,
        player,
        "minecraft:changed_dimension",
        |_, c| matches!(&c.spec, Spec::ChangedDimension { from: f, to: t } if f.as_deref().is_none_or(|f| f == from) && t.as_deref().is_none_or(|t| t == to)),
    );
}

/// vanilla `KilledTrigger.trigger(player, entity, source)` for `player_killed_entity` (agent A
/// calls this with the victim's loot snapshot; `killing_blow` damage predicates are not
/// evaluated yet: criteria with one never match).
pub fn player_killed_entity(
    ctx: &mut Ctx,
    player: usize,
    victim: std::sync::Arc<crate::predicate::entity::EntitySnapshot>,
    at: mc_protocol::types::Vec3,
) {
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

/// vanilla `TradeTrigger.trigger(player, villager, result)` (`EntityPredicate.createContext`:
/// the villager as `this`, the player's position as origin)
pub fn villager_trade(
    ctx: &mut Ctx,
    player: usize,
    villager: std::sync::Arc<crate::predicate::entity::EntitySnapshot>,
    result: &ItemStack,
) {
    let res = crate::item::resources::get();
    let at = ctx.players[player].pos;
    trigger(ctx, player, "minecraft:villager_trade", |ctx, c| {
        let Spec::Trade { villager: cond, item } = &c.spec else { return false };
        if let Some(h) = cond {
            let cond = match h {
                crate::loot::Holder::Direct(c) => Some(c.clone()),
                crate::loot::Holder::Ref(id) => res.loot.predicates.get(id).cloned(),
            };
            let params = crate::loot::LootParams { origin: Some(at), this_entity: Some(villager.clone()), ..Default::default() };
            if !cond.is_some_and(|c| crate::loot::world::test_condition(ctx, &c, &params)) {
                return false;
            }
        }
        item.as_ref().is_none_or(|p| p.test(result))
    });
}

/// vanilla `ItemUsedOnLocationTrigger.trigger(player, pos, tool)` with `ADVANCEMENT_LOCATION`
/// params (origin = block centre, this = player, block state, tool).
fn item_used_on_location(ctx: &mut Ctx, player: usize, kind: &str, pos: mc_protocol::types::BlockPos, tool: &ItemStack) {
    let res = crate::item::resources::get();
    let state = ctx.block_state(pos);
    let me = std::sync::Arc::new(crate::loot::world::player_snapshot(&ctx.players[player], &ctx.level.name));
    let params = crate::loot::LootParams {
        origin: Some(mc_protocol::types::Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
        this_entity: Some(me),
        block_state: Some(state),
        tool: Some(tool.clone()),
        ..Default::default()
    };
    trigger(ctx, player, kind, |ctx, c| {
        let Spec::ItemUsedOnLocation(loc) = &c.spec else { return false };
        let Some(h) = loc else { return true };
        let cond = match h {
            crate::loot::Holder::Direct(c) => Some(c.clone()),
            crate::loot::Holder::Ref(id) => res.loot.predicates.get(id).cloned(),
        };
        cond.is_some_and(|c| crate::loot::world::test_condition(ctx, &c, &params))
    });
}

/// vanilla `CriteriaTriggers.ITEM_USED_ON_BLOCK.trigger(player, pos, tool)`
pub fn item_used_on_block(ctx: &mut Ctx, player: usize, pos: mc_protocol::types::BlockPos, tool: &ItemStack) {
    item_used_on_location(ctx, player, "minecraft:item_used_on_block", pos, tool);
}

/// vanilla `CriteriaTriggers.PLACED_BLOCK.trigger(player, pos, tool)`
pub fn placed_block(ctx: &mut Ctx, player: usize, pos: mc_protocol::types::BlockPos, tool: &ItemStack) {
    item_used_on_location(ctx, player, "minecraft:placed_block", pos, tool);
}

/// vanilla `CriteriaTriggers.DEFAULT_BLOCK_USE.trigger(player, pos)` (location only).
/// vanilla `CriteriaTriggers.ANY_BLOCK_USE` (`handleUseItemOn` when the use consumed the action;
/// the tool is the hand's stack after the use — vanilla's local stack object, which differs when
/// the use replaced the stack in hand, e.g. a filled bucket)
pub fn any_block_use(ctx: &mut Ctx, player: usize, pos: mc_protocol::types::BlockPos, tool: &ItemStack) {
    item_used_on_location(ctx, player, "minecraft:any_block_use", pos, tool);
}

pub fn default_block_use(ctx: &mut Ctx, player: usize, pos: mc_protocol::types::BlockPos) {
    item_used_on_location(ctx, player, "minecraft:default_block_use", pos, &ItemStack::EMPTY);
}
