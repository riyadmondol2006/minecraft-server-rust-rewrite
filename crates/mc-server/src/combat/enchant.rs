//! Combat-side hooks into the enchantment engine (agent C's `crate::enchant`): damage
//! protection, damage bonus, knockback, durability. Each function cites the vanilla
//! `EnchantmentHelper` method it stands for.
//!
//! Status: the data-driven effect components (`minecraft:damage_protection`,
//! `minecraft:damage`, `minecraft:knockback`, `minecraft:item_damage`, …) are not evaluated
//! yet — the neutral value is returned and reported once (see STATUS.md "Gameplay core").
//!
//! OWNERSHIP: agent A (combat).

use crate::entity::EntityBase;
use crate::entity::damage::DamageSource;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

fn once(what: &'static str) {
    use std::sync::Mutex;
    static SEEN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&what) {
        s.push(what);
        tracing::info!("unimplemented: enchantment effect {what} is not applied in combat yet");
    }
}

fn enchanted(s: &ItemStack) -> bool {
    !s.is_empty() && s.is_enchanted()
}

/// vanilla EnchantmentHelper.getDamageProtection (armor enchantments of a mob)
pub fn damage_protection_mob(_ctx: &Ctx, e: &EntityBase, _src: &DamageSource) -> f32 {
    if e.living.as_deref().is_some_and(|l| l.equipment.iter().any(enchanted)) {
        once("minecraft:damage_protection");
    }
    0.0
}

/// vanilla EnchantmentHelper.getDamageProtection for a player's equipment
pub fn damage_protection_player(_ctx: &Ctx, items: &[ItemStack], _src: &DamageSource) -> f32 {
    if items.iter().any(enchanted) {
        once("minecraft:damage_protection");
    }
    0.0
}

/// vanilla EnchantmentHelper.modifyDamage (sharpness, smite, bane, impaling…)
pub fn modify_damage(weapon: &ItemStack, damage: f32) -> f32 {
    if enchanted(weapon) {
        once("minecraft:damage");
    }
    damage
}

/// vanilla EnchantmentHelper.modifyKnockback
pub fn modify_knockback(weapon: &ItemStack, knockback: f32) -> f32 {
    if enchanted(weapon) {
        once("minecraft:knockback");
    }
    knockback
}

/// vanilla EnchantmentHelper.processDurabilityChange (unbreaking)
pub fn process_durability_change(stack: &ItemStack, amount: i32, _rng: &mut mc_worldgen::random::LegacyRandom) -> i32 {
    if enchanted(stack) {
        once("minecraft:item_damage");
    }
    amount
}

/// vanilla EnchantmentHelper.doPostAttackEffects (fire aspect etc.)
pub fn post_attack_effects(weapon: &ItemStack) {
    if enchanted(weapon) {
        once("minecraft:post_attack");
    }
}
