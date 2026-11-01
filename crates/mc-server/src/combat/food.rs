//! vanilla `FoodData` (+ `FoodConstants.saturationByModifier`) on `Player::food/saturation`
//! and `PlayerCombat::exhaustion/food_tick_timer`.
//!
//! OWNERSHIP: agent A (combat). Eating items (`Consumable`/`FoodProperties` use) is agent C's
//! item use; it calls [`eat`].

use crate::game::ctx::Ctx;
use crate::game::player::Player;

/// vanilla FoodConstants.saturationByModifier: nutrition * modifier * 2
pub fn saturation_by_modifier(food: i32, modifier: f32) -> f32 {
    food as f32 * modifier * 2.0
}

/// vanilla FoodData.add
fn add(p: &mut Player, food: i32, saturation: f32) {
    p.food = (food + p.food).clamp(0, 20);
    p.saturation = (saturation + p.saturation).clamp(0.0, p.food as f32);
}

/// vanilla FoodData.eat(food, saturationModifier)
pub fn eat(p: &mut Player, food: i32, saturation_modifier: f32) {
    add(p, food, saturation_by_modifier(food, saturation_modifier));
}

/// vanilla FoodData.eat(FoodProperties): nutrition + saturation as stored
pub fn eat_properties(p: &mut Player, nutrition: i32, saturation: f32) {
    add(p, nutrition, saturation);
}

/// vanilla FoodData.addExhaustion (capped at 40)
pub fn add_exhaustion(p: &mut Player, amount: f32) {
    p.combat.exhaustion = (p.combat.exhaustion + amount).min(40.0);
}

/// vanilla Player.causeFoodExhaustion (not for invulnerable players)
pub fn cause_food_exhaustion(p: &mut Player, amount: f32) {
    if !p.abilities.invulnerable {
        add_exhaustion(p, amount);
    }
}

/// vanilla Player.isHurt
pub fn is_hurt(p: &Player) -> bool {
    p.health > 0.0 && p.health < p.combat.living.max_health()
}

/// vanilla FoodData.tick(player)
pub fn tick(ctx: &mut Ctx, i: usize) {
    let peaceful = ctx.world.difficulty as i32 == 0;
    let hard = ctx.world.difficulty as i32 == 3;
    let normal = ctx.world.difficulty as i32 == 2;
    let natural_regen = ctx.rule_bool("minecraft:natural_health_regeneration");
    let p = &mut ctx.players[i];
    if p.combat.exhaustion > 4.0 {
        p.combat.exhaustion -= 4.0;
        if p.saturation > 0.0 {
            p.saturation = (p.saturation - 1.0).max(0.0);
        } else if !peaceful {
            p.food = (p.food - 1).max(0);
        }
    }
    if natural_regen && p.saturation > 0.0 && is_hurt(p) && p.food >= 20 {
        p.combat.food_tick_timer += 1;
        if p.combat.food_tick_timer >= 10 {
            let spent = p.saturation.min(6.0);
            super::player::heal(ctx, i, spent / 6.0);
            add_exhaustion(&mut ctx.players[i], spent);
            ctx.players[i].combat.food_tick_timer = 0;
        }
        return;
    }
    if natural_regen && p.food >= 18 && is_hurt(p) {
        p.combat.food_tick_timer += 1;
        if p.combat.food_tick_timer >= 80 {
            super::player::heal(ctx, i, 1.0);
            add_exhaustion(&mut ctx.players[i], 6.0);
            ctx.players[i].combat.food_tick_timer = 0;
        }
        return;
    }
    if p.food <= 0 {
        p.combat.food_tick_timer += 1;
        if p.combat.food_tick_timer >= 80 {
            let h = p.health;
            if h > 10.0 || hard || (h > 1.0 && normal) {
                super::player::hurt_player(ctx, i, &crate::entity::damage::DamageSource::of("minecraft:starve"), 1.0);
            }
            ctx.players[i].combat.food_tick_timer = 0;
        }
        return;
    }
    p.combat.food_tick_timer = 0;
}

/// vanilla ServerPlayer.tickRegeneration (peaceful difficulty)
pub fn tick_regeneration(ctx: &mut Ctx, i: usize) {
    let peaceful = ctx.world.difficulty as i32 == 0;
    if !(peaceful && ctx.rule_bool("minecraft:natural_health_regeneration")) {
        return;
    }
    let tc = ctx.players[i].combat.tick_count;
    if tc % 20 == 0 {
        let max = ctx.players[i].combat.living.max_health();
        if ctx.players[i].health < max {
            super::player::heal(ctx, i, 1.0);
        }
        let p = &mut ctx.players[i];
        if p.saturation < 20.0 {
            p.saturation += 1.0;
        }
    }
    let p = &mut ctx.players[i];
    if tc % 10 == 0 && p.food < 20 {
        p.food += 1;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn saturation_formula() {
        // vanilla saturation effect amplifier 0: eat(1, 1.0) → +2 saturation
        assert_eq!(super::saturation_by_modifier(1, 1.0), 2.0);
        assert_eq!(super::saturation_by_modifier(8, 0.8), 8.0 * 0.8 * 2.0);
    }
}
