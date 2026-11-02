//! Items used on entities: vanilla `ItemStack.interactLivingEntity` → `Item.interactLivingEntity`
//! overrides (name tags), the `Mob.interact` ordering (`checkAndHandleImportantInteractions`
//! before `mobInteract`) and the second half of `Player.interactOn` (the item fallback when the
//! entity did not consume the interaction).
//!
//! OWNERSHIP: gameplay (items).

use crate::block::InteractionResult;
use crate::entity::{EntityBase, EntityLogic};
use crate::game::ctx::Ctx;
use crate::item::use_on::{hand_slot, held};

/// vanilla `NameTagItem.interactLivingEntity`
fn name_tag(ctx: &mut Ctx, player: usize, main_hand: bool, e: &mut EntityBase, logic: &mut dyn EntityLogic) -> InteractionResult {
    let stack = held(ctx, player, main_hand);
    let Some(name) = stack.component("minecraft:custom_name").and_then(|t| mc_protocol::Component::from_nbt(&t).ok()) else {
        return InteractionResult::Pass;
    };
    // target.getType().canSerialize(): every entity type mcrs stores but players
    if e.is_alive() {
        e.data.set(crate::entity::data::base::CUSTOM_NAME, crate::entity::DataValue::OptComponent(Some(name)));
        if let Some(m) = logic.mob_mut() {
            m.persistence_required = true;
        }
        let slot = hand_slot(ctx, player, main_hand);
        let p = &mut ctx.players[player];
        p.inventory[slot].shrink(1);
        if p.inventory[slot].is_empty() {
            p.inventory[slot] = crate::item::ItemStack::EMPTY;
        }
        crate::game::inventory::send_slot(p, slot);
    }
    InteractionResult::Success
}

/// vanilla `ItemStack.interactLivingEntity(player, target, hand)` for the held item.
pub fn interact_living_entity(
    ctx: &mut Ctx,
    player: usize,
    main_hand: bool,
    e: &mut EntityBase,
    logic: &mut dyn EntityLogic,
) -> InteractionResult {
    let stack = held(ctx, player, main_hand);
    if stack.is_empty() {
        return InteractionResult::Pass;
    }
    if crate::block::registry::item_is_instance(stack.item, "NameTagItem") {
        return name_tag(ctx, player, main_hand, e, logic);
    }
    InteractionResult::Pass
}

/// vanilla `Mob.checkAndHandleImportantInteractions` (name tags; spawn eggs on mobs are not
/// implemented).
pub fn important_interactions(
    ctx: &mut Ctx,
    player: usize,
    main_hand: bool,
    e: &mut EntityBase,
    logic: &mut dyn EntityLogic,
) -> InteractionResult {
    let stack = held(ctx, player, main_hand);
    if stack.is("minecraft:name_tag") {
        let r = name_tag(ctx, player, main_hand, e, logic);
        if r.consumes_action() {
            return r;
        }
    }
    if crate::block::registry::item_is_instance(stack.item, "SpawnEggItem") {
        tracing::debug!("unimplemented: spawn eggs on mobs (offspring)");
    }
    InteractionResult::Pass
}

/// vanilla `Entity.interact` (leash handling) before `mobInteract`: leads are not implemented.
pub fn entity_interact(ctx: &mut Ctx, player: usize, main_hand: bool, _e: &mut EntityBase) -> InteractionResult {
    let stack = held(ctx, player, main_hand);
    if stack.is("minecraft:lead") {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("unimplemented: leads (Leashable, leash knots)"));
    }
    InteractionResult::Pass
}

#[cfg(test)]
mod tests {
    use crate::block::testkit::TestWorld;

    #[test]
    fn name_tag_names_a_mob() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let p = w.add_player("Namer", (0.5, -60.0, 0.5), "survival");
        w.g.players[p].client_loaded = true;
        w.run("summon minecraft:cow 2.5 -60 0.5 {NoAI:1b}");
        let (h, id) = {
            let l = &w.g.levels[0];
            let h = l
                .entities
                .handles()
                .into_iter()
                .find(|h| l.entities.get(*h).is_some_and(|e| e.base.kind == crate::entity::types::kind("minecraft:cow")))
                .unwrap();
            (h, l.entities.get(h).unwrap().base.id)
        };
        let mut tag = crate::item::ItemStack::of("minecraft:name_tag", 2).unwrap();
        tag.set_component("minecraft:custom_name", mc_protocol::Component::text("Bessie").to_nbt());
        w.give_main_hand(p, tag);
        crate::combat::attack::handle_interact(&mut w.g, p, id, true, false);
        let e = w.g.levels[0].entities.get(h).unwrap();
        let name = match e.base.data.get(crate::entity::data::base::CUSTOM_NAME) {
            Some(crate::entity::DataValue::OptComponent(Some(c))) => c.to_plain(),
            other => panic!("no name: {other:?}"),
        };
        assert_eq!(name, "Bessie");
        assert!(e.logic.mob().unwrap().persistence_required);
        assert_eq!(w.main_hand(p).count, 1, "one name tag used");
        let nbt = crate::entity::persist::save(e).unwrap();
        assert!(nbt.get("CustomName").is_some(), "CustomName saved");
    }
}
