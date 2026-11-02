//! Advancement criterion triggers (vanilla `CriteriaTriggers`), called by gameplay code.
//!
//! The advancement engine (loading, progress, packets) is not implemented yet: these entry
//! points are wired at their vanilla call sites and currently only record that the trigger
//! fired (`unimplemented:` logged once per trigger type).
//!
//! OWNERSHIP: agent C.

use crate::game::ctx::Ctx;
use crate::item::ItemStack;

fn pending(kind: &'static str) {
    use std::sync::Mutex;
    static SEEN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&kind) {
        s.push(kind);
        tracing::info!("unimplemented: advancement trigger {kind} (no advancement engine yet)");
    }
}

/// vanilla `CriteriaTriggers.ENCHANTED_ITEM.trigger(player, item, levels)`
pub fn enchanted_item(_ctx: &mut Ctx, _player: usize, _item: &ItemStack, _levels: i32) {
    pending("minecraft:enchanted_item");
}

/// vanilla `ServerPlayer.triggerRecipeCrafted(recipe, items)`
pub fn recipe_crafted(_ctx: &mut Ctx, _player: usize, _recipe: &str, _items: &[ItemStack]) {
    pending("minecraft:recipe_crafted");
}

/// vanilla `CriteriaTriggers.BREWED_POTION.trigger(player, potion)`
pub fn brewed_potion(_ctx: &mut Ctx, _player: usize, _potion: Option<&str>) {
    pending("minecraft:brewed_potion");
}

/// vanilla `CriteriaTriggers.CONSTRUCT_BEACON.trigger(player, levels)`
pub fn construct_beacon(_ctx: &mut Ctx, _player: usize, _levels: i32) {
    pending("minecraft:construct_beacon");
}

/// vanilla `CriteriaTriggers.CONSUME_ITEM.trigger(player, item)`
pub fn consume_item(_ctx: &mut Ctx, _player: usize, _item: &ItemStack) {
    pending("minecraft:consume_item");
}
