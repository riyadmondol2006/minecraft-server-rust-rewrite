//! Villager trading: vanilla `MerchantMenu`, `MerchantContainer` (payment slots 0/1, result
//! slot 2, `updateSellItem`, selection hint, `tryMoveItems`), `MerchantResultSlot` (`mayPickup`,
//! `onTake`: payment, `notifyTrade`, stats) and `Merchant.openTradingScreen`, over agent A2's
//! villager merchant API (`entity::mobs::villager`).
//!
//! OWNERSHIP: gameplay (menus).

use mc_protocol::Component;

use super::click::move_item_stack_to;
use super::{Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::entity::mobs::villager::trades::MerchantOffers;
use crate::entity::mobs::villager::{self, Villager};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `MerchantMenu(containerId, inventory, merchant)`: payment 0/1, result 2, inventory
/// 3..39.
pub fn merchant_menu(container_id: i32, villager: i32) -> Menu {
    let mut slots = vec![Slot::local(0, SlotKind::Normal), Slot::local(1, SlotKind::Normal), Slot::local(2, SlotKind::Result)];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Merchant { villager }, slots)
}

/// The merchant's current offers (cloned; vanilla `merchant.getOffers()`).
fn offers(ctx: &mut Ctx, villager: i32) -> Option<MerchantOffers> {
    villager::with_villager(ctx, villager, |v, e, ctx| v.offers(e, ctx).clone())
}

/// The villager's display name for the screen title (vanilla `getDisplayName`: the custom name
/// or the profession's name, with the entity hover event and UUID insertion).
fn display_name(v: &Villager, e: &crate::entity::EntityBase) -> Component {
    let mut c = crate::combat::display_name_of(e);
    if !matches!(e.data.get(crate::entity::data::base::CUSTOM_NAME), Some(crate::entity::DataValue::OptComponent(Some(_)))) {
        // Villager.getTypeName: the profession's name
        let prof = v.data.profession_name();
        let path = prof.strip_prefix("minecraft:").unwrap_or(prof);
        let name = Component::translatable(format!("entity.minecraft.villager.{path}"), vec![]);
        let style = c.style.clone();
        c = name.clone();
        c.style = style;
        if let Some(mc_protocol::text::HoverEvent::ShowEntity { name: n, .. }) = &mut c.style.hover_event {
            *n = Some(Box::new(name));
        }
    }
    c
}

/// vanilla `Merchant.openTradingScreen(player, title, level)` for a villager that is currently
/// taken out of the entity store (its own `mobInteract`): opens the menu and sends the offers.
pub fn open_trading_screen(v: &mut Villager, e: &mut crate::entity::EntityBase, ctx: &mut Ctx, player: usize) -> bool {
    let villager_id = e.id;
    let title = display_name(v, e);
    let Some(container) = super::chest::open_menu(ctx, player, title, |_, id| Some(merchant_menu(id, villager_id))) else {
        return false;
    };
    let offers = v.offers(e, ctx).clone();
    if !offers.0.is_empty() {
        // Villager: showProgressBar = true, canRestock = true
        let payload = villager::trades::merchant_offers_packet(container, &offers, v.data.level, v.villager_xp, true, true, ctx.data());
        ctx.players[player].out.send_payload(payload);
    }
    true
}

/// vanilla `MerchantContainer.updateSellItem`
pub fn update_sell_item(m: &Menu, ctx: &mut Ctx, _player: usize) {
    let MenuKind::Merchant { villager } = m.kind else { return };
    let (a, b) = {
        let l = m.local.borrow();
        if l[0].is_empty() { (l[1].clone(), ItemStack::EMPTY) } else { (l[0].clone(), l[1].clone()) }
    };
    m.state.borrow_mut().merchant_active = None;
    if a.is_empty() {
        m.set_local_raw(2, ItemStack::EMPTY);
        m.state.borrow_mut().merchant_future_xp = 0;
        return;
    }
    let Some(list) = offers(ctx, villager) else { return };
    if !list.0.is_empty() {
        let hint = m.state.borrow().merchant_hint;
        let mut offer = list.recipe_for(&a, &b, hint);
        if offer.is_none_or(|i| list.0[i].is_out_of_stock()) {
            m.state.borrow_mut().merchant_active = offer;
            offer = list.recipe_for(&b, &a, hint);
        }
        match offer {
            Some(i) if !list.0[i].is_out_of_stock() => {
                m.state.borrow_mut().merchant_active = Some(i);
                m.set_local_raw(2, list.0[i].assemble());
                m.state.borrow_mut().merchant_future_xp = list.0[i].xp;
            }
            _ => {
                m.set_local_raw(2, ItemStack::EMPTY);
                m.state.borrow_mut().merchant_future_xp = 0;
            }
        }
    }
    let result = m.local_item(2);
    villager::with_villager(ctx, villager, |v, e, ctx| v.notify_trade_updated(e, ctx, &result));
}

/// vanilla `MerchantResultSlot.mayPickup`
pub fn may_pickup(m: &Menu, ctx: &Ctx) -> bool {
    let MenuKind::Merchant { villager } = m.kind else { return false };
    let Some(i) = m.state.borrow().merchant_active else { return false };
    let (a, b) = (m.local_item(0), m.local_item(1));
    let Some(h) = ctx.level.entities.handle_of_id(villager) else { return false };
    let Some(v) = ctx.level.entities.get(h).and_then(|e| e.logic.as_any().downcast_ref::<Villager>()) else { return false };
    let Some(offer) = v.offers.as_ref().and_then(|o| o.0.get(i)) else { return false };
    offer.satisfied_by(&a, &b) || offer.satisfied_by(&b, &a)
}

/// vanilla `MerchantResultSlot.checkTakeAchievements` (`onCraftedBy` → crafted stat)
fn check_take_achievements(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    let n = m.result_remove_count.replace(0);
    if n > 0 {
        crate::advancement::stats::award_crafted(ctx, player, carried, n);
    }
}

/// vanilla `MerchantResultSlot.onTake`
pub fn on_take(m: &Menu, ctx: &mut Ctx, player: usize, carried: &ItemStack) {
    let MenuKind::Merchant { villager } = m.kind else { return };
    check_take_achievements(m, ctx, player, carried);
    let Some(i) = m.state.borrow().merchant_active else { return };
    let Some(list) = offers(ctx, villager) else { return };
    let Some(offer) = list.0.get(i) else { return };
    let (mut a, mut b) = (m.local_item(0), m.local_item(1));
    if offer.take(&mut a, &mut b) || offer.take(&mut b, &mut a) {
        villager::with_villager(ctx, villager, |v, e, ctx| v.notify_trade(e, ctx, i));
        // AbstractVillager.notifyTrade: CriteriaTriggers.TRADE after the XP reward
        let result = offer.result.clone();
        let snapshot =
            ctx.level.entities.handle_of_id(villager).and_then(|h| ctx.level.entities.get(h)).map(crate::loot::world::entity_snapshot);
        if let Some(snap) = snapshot {
            crate::advancement::triggers::villager_trade(ctx, player, std::sync::Arc::new(snap), &result);
        }
        crate::advancement::stats::award_custom(ctx, player, "minecraft:traded_with_villager", 1);
        m.set(ctx, player, 0, a);
        m.set(ctx, player, 1, b);
    }
    // merchant.overrideXp(getVillagerXp() + offer.getXp()): a no-op for villagers on the server
}

/// vanilla `MerchantMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    if s == 2 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 3, 39, true) {
            return ItemStack::EMPTY;
        }
        // slot.onQuickCraft(stack, clicked) → removeCount += moved; checkTakeAchievements
        let moved = clicked.count - stack.count;
        if moved > 0 {
            m.result_remove_count.set(m.result_remove_count.get() + moved);
            check_take_achievements(m, ctx, player, &clicked);
        }
        // playTradeSound: playLocalSound, nothing on the server
    } else if s == 0 || s == 1 {
        if !move_item_stack_to(m, ctx, player, &mut stack, 3, 39, false) {
            return ItemStack::EMPTY;
        }
    } else if (3..30).contains(&s) {
        if !move_item_stack_to(m, ctx, player, &mut stack, 30, 39, false) {
            return ItemStack::EMPTY;
        }
    } else if (30..39).contains(&s) && !move_item_stack_to(m, ctx, player, &mut stack, 3, 30, false) {
        return ItemStack::EMPTY;
    }
    // setByPlayer(EMPTY) / setChanged
    m.set(ctx, player, s, stack.clone());
    if stack.count == clicked.count {
        return ItemStack::EMPTY;
    }
    super::click::on_take(m, ctx, player, s, &stack);
    clicked
}

/// vanilla `MerchantMenu.removed` (after the base): the trading player is cleared, the payment
/// items go back into the inventory (dropped when the player is dead / gone).
pub fn removed(m: &Menu, ctx: &mut Ctx, _player: usize) {
    let MenuKind::Merchant { villager } = m.kind else { return };
    villager::with_villager(ctx, villager, |v, e, ctx| v.set_trading_player(e, ctx, None));
}

/// vanilla `Merchant.stillValid`: the villager still trades with this player.
pub fn still_valid(m: &Menu, ctx: &Ctx, player: usize) -> bool {
    let MenuKind::Merchant { villager } = m.kind else { return false };
    let pid = ctx.players[player].entity_id;
    let Some(h) = ctx.level.entities.handle_of_id(villager) else { return false };
    ctx.level.entities.get(h).and_then(|e| e.logic.as_any().downcast_ref::<Villager>()).is_some_and(|v| v.trading_player == Some(pid))
}

/// vanilla `MerchantMenu.tryMoveItems(newTradeIndex)`
fn try_move_items(m: &Menu, ctx: &mut Ctx, player: usize, index: i32) {
    let MenuKind::Merchant { villager } = m.kind else { return };
    let Some(list) = offers(ctx, villager) else { return };
    if index < 0 || list.0.len() as i32 <= index {
        return;
    }
    for slot in [0, 1] {
        let mut old = m.local_item(slot);
        if !old.is_empty() {
            if !move_item_stack_to(m, ctx, player, &mut old, 3, 39, true) {
                return;
            }
            m.set(ctx, player, slot, old);
        }
    }
    if m.local_item(0).is_empty() && m.local_item(1).is_empty() {
        let offer = &list.0[index as usize];
        move_from_inventory_to_payment_slot(m, ctx, player, 0, &offer.base_cost_a);
        if let Some(b) = &offer.cost_b {
            move_from_inventory_to_payment_slot(m, ctx, player, 1, b);
        }
    }
}

/// vanilla `MerchantMenu.moveFromInventoryToPaymentSlot`
fn move_from_inventory_to_payment_slot(m: &Menu, ctx: &mut Ctx, player: usize, payment: usize, cost: &villager::trades::ItemCost) {
    for i in 3..39 {
        let mut inv = m.get(ctx, player, i);
        if inv.is_empty() || !cost.test(&inv) {
            continue;
        }
        let current = m.local_item(payment);
        if current.is_empty() || crate::item::same_item_same_components(&inv, &current) {
            let max = inv.max_stack_size();
            let moved = (max - current.count).min(inv.count);
            let new_payment = inv.copy_with_count(current.count + moved);
            inv.shrink(moved);
            // the inventory stack is shrunk in place (no slot notification)
            if let super::Source::Player(sl) = m.slots[i].source {
                ctx.players[player].inventory[sl] = inv.normalized();
            }
            m.set(ctx, player, payment, new_payment.clone());
            if new_payment.count >= max {
                return;
            }
        }
    }
}

/// vanilla `ServerGamePacketListenerImpl.handleSelectTrade`
pub fn select_trade(m: &mut Menu, ctx: &mut Ctx, player: usize, index: i32) {
    if !still_valid(m, ctx, player) {
        tracing::debug!("Player {} interacted with invalid menu", ctx.players[player].profile.name);
        return;
    }
    // setSelectionHint → updateSellItem, then tryMoveItems
    m.state.borrow_mut().merchant_hint = index;
    update_sell_item(m, ctx, player);
    try_move_items(m, ctx, player, index);
    m.broadcast_ref(ctx, player);
}

#[cfg(test)]
mod tests {
    use crate::block::testkit::TestWorld;
    use crate::item::ItemStack;

    /// Right-click a villager → the merchant menu opens; selecting the trade moves the
    /// emeralds into the payment slot; taking the result pays, counts the use and the stat;
    /// closing returns the remaining payment.
    #[test]
    fn trade_with_a_villager() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let p = w.add_player("Trader", (0.5, -60.0, 0.5), "survival");
        w.g.players[p].client_loaded = true;
        w.run(
            "summon minecraft:villager 1.5 -60 0.5 {NoAI:1b,VillagerData:{profession:\"minecraft:farmer\",level:1,type:\"minecraft:plains\"},\
             Offers:{Recipes:[{buy:{id:\"minecraft:emerald\",count:1},sell:{id:\"minecraft:bread\",count:6},maxUses:16,xp:1,priceMultiplier:0.05f}]}}",
        );
        let id = {
            let l = &w.g.levels[0];
            let h = l
                .entities
                .handles()
                .into_iter()
                .find(|h| l.entities.get(*h).is_some_and(|e| e.base.kind == crate::entity::types::kind("minecraft:villager")))
                .unwrap();
            l.entities.get(h).unwrap().base.id
        };
        // 5 emeralds in the main inventory, an empty hand
        w.g.players[p].inventory[9] = ItemStack::of("minecraft:emerald", 5).unwrap();
        crate::combat::attack::handle_interact(&mut w.g, p, id, true, false);
        let m = w.g.players[p].container_menu.as_ref().expect("merchant menu open");
        assert!(matches!(m.kind, crate::menu::MenuKind::Merchant { .. }));
        // SelectTrade(0): the emeralds move into payment slot 0, the result appears
        crate::menu::packets::handle(
            &mut w.g,
            p,
            mc_protocol::packets::play::Serverbound::SelectTrade(mc_protocol::packets::play::SelectTrade { item: 0 }),
        );
        let m = w.g.players[p].container_menu.as_ref().unwrap();
        assert_eq!(m.local_item(0).count, 5);
        assert_eq!(m.local_item(2).item_name(), "minecraft:bread");
        assert_eq!(m.local_item(2).count, 6);
        // take the result (PICKUP, left button)
        let mut m = w.g.players[p].container_menu.take().unwrap();
        {
            let mut ctx = w.g.ctx(0);
            crate::menu::click::clicked(&mut m, &mut ctx, p, 2, 0, 0).unwrap();
        }
        assert_eq!(m.carried.item_name(), "minecraft:bread");
        assert_eq!(m.carried.count, 6);
        assert_eq!(m.local_item(0).count, 4, "one emerald paid");
        assert_eq!(m.local_item(2).count, 6, "the result refills while the payment lasts");
        w.g.players[p].container_menu = Some(m);
        let uses = {
            let mut ctx = w.g.ctx(0);
            crate::entity::mobs::villager::with_villager(&mut ctx, id, |v, e, ctx| v.offers(e, ctx).0[0].uses).unwrap()
        };
        assert_eq!(uses, 1);
        // TradeTrigger: "What a Deal!" (minecraft:adventure/trade)
        let uuid = w.g.players[p].profile.id;
        let trade = crate::advancement::progress::progress_of(&uuid, "minecraft:adventure/trade").expect("trade advancement progress");
        assert!(trade.criteria.get("traded").is_some_and(|v| v.is_some()), "villager_trade criterion granted");
        // closing puts the 4 emeralds and the carried bread back into the inventory
        {
            let mut ctx = w.g.ctx(0);
            crate::menu::chest::close_container(&mut ctx, p);
        }
        let inv = &w.g.players[p].inventory;
        assert_eq!(inv.iter().filter(|s| s.item_name() == "minecraft:emerald").map(|s| s.count).sum::<i32>(), 4);
        assert_eq!(inv.iter().filter(|s| s.item_name() == "minecraft:bread").map(|s| s.count).sum::<i32>(), 6);
    }
}
