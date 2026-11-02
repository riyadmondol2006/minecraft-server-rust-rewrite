//! vanilla `LivingEntity.hurtServer` / `actuallyHurt` / `die` / death loot for non-player
//! living entities (players: `crate::combat::player`).
//!
//! Type-specific behaviour hooks into [`crate::entity::EntityLogic`] (`hurt` is the entry
//! point; mob types call [`hurt_server`] and add their overrides around it) and
//! [`crate::entity::ai::MobHooks`] (sounds, experience, loot table).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_protocol::types::Vec3;

use super::LivingState;
use crate::entity::attributes::attr;
use crate::entity::damage::{CombatEntry, DamageSource, tag};
use crate::entity::{EntityBase, EntityLogic, effects};
use crate::game::ctx::{Ctx, sound_source};

fn liv(e: &mut EntityBase) -> &mut LivingState {
    e.living.as_deref_mut().expect("living entity")
}

/// vanilla getSoundSource by category (Monster HOSTILE, Player PLAYERS, others NEUTRAL)
pub fn sound_source(kind: mc_data::EntityKind) -> i32 {
    match kind.properties().category {
        "monster" => sound_source::HOSTILE,
        _ if kind == crate::entity::types::kind("minecraft:player") => sound_source::PLAYERS,
        _ => sound_source::NEUTRAL,
    }
}

/// vanilla getFallSounds (Monster: hostile, Player: player, others generic)
pub fn fall_sounds(kind: mc_data::EntityKind) -> (&'static str, &'static str) {
    if kind == crate::entity::types::kind("minecraft:player") {
        ("minecraft:entity.player.small_fall", "minecraft:entity.player.big_fall")
    } else if kind.properties().category == "monster" {
        ("minecraft:entity.hostile.small_fall", "minecraft:entity.hostile.big_fall")
    } else {
        ("minecraft:entity.generic.small_fall", "minecraft:entity.generic.big_fall")
    }
}

/// The type's `entity.<name>.<suffix>` sound if it exists (vanilla per-class getHurtSound /
/// getDeathSound / getAmbientSound follow this naming), else `fallback`.
pub fn type_sound(kind: mc_data::EntityKind, suffix: &str, fallback: Option<&'static str>) -> Option<String> {
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32)?.trim_start_matches("minecraft:");
    let s = format!("minecraft:entity.{name}.{suffix}");
    if mc_data::registries::SOUND_EVENT.id_of(&s).is_some() {
        Some(s)
    } else {
        fallback.map(str::to_owned)
    }
}

/// vanilla getVoicePitch
pub fn voice_pitch(st: &mut LivingState, baby: bool) -> f32 {
    voice_pitch_base(st, if baby { 1.5 } else { 1.0 })
}

/// vanilla getVoicePitch with an explicit base (ZombieVillager babies: 2.0)
pub fn voice_pitch_base(st: &mut LivingState, base: f32) -> f32 {
    (st.random.next_float() - st.random.next_float()) * 0.2 + base
}

/// vanilla Entity.isInvulnerableToBase + LivingEntity.isInvulnerableTo (enchantment immunity
/// is agent C's engine).
pub fn is_invulnerable_to_base(e: &EntityBase, src: &DamageSource) -> bool {
    e.removed.is_some()
        || (e.permanently_invulnerable || e.invulnerable_time > 0) && !(src.is(tag::BYPASSES_INVULNERABILITY) || src.is_creative_player())
        || (src.is(tag::IS_FIRE) && e.kind.properties().fire_immune)
        || (src.is(tag::IS_FALL) && super::entity_has_tag(e.kind, "minecraft:fall_damage_immune"))
}

/// Type-specific parts of hurt/death a mob type can override (vanilla subclass overrides).
#[allow(unused_variables)]
pub trait HurtHooks {
    /// vanilla isInvulnerableTo (subclass part)
    fn invulnerable_to(&self, e: &EntityBase, src: &DamageSource) -> bool {
        false
    }
    fn hurt_sound(&self, e: &EntityBase, src: &DamageSource) -> Option<String> {
        type_sound(e.kind, "hurt", Some("minecraft:entity.generic.hurt"))
    }
    fn death_sound(&self, e: &EntityBase) -> Option<String> {
        type_sound(e.kind, "death", Some("minecraft:entity.generic.death"))
    }
    fn sound_volume(&self, e: &EntityBase) -> f32 {
        1.0
    }
    fn is_baby(&self, e: &EntityBase) -> bool {
        false
    }
    /// vanilla getVoicePitch base for babies (1.5; ZombieVillager 2.0)
    fn baby_voice_base(&self) -> f32 {
        1.5
    }
    /// vanilla getBaseExperienceReward
    fn experience_reward(&mut self, e: &mut EntityBase, ctx: &mut Ctx) -> i32 {
        0
    }
    /// vanilla getLootTable (`None` = no loot)
    fn loot_table(&self, e: &EntityBase) -> Option<String> {
        crate::combat::loot::default_table(e)
    }
    /// vanilla dropCustomDeathLoot
    fn drop_custom_death_loot(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, killed_by_player: bool) {}
    /// vanilla dropEquipment (Mob: equipment by drop chances)
    fn drop_equipment(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// called after a successful hurt (vanilla subclass post-hurt logic)
    fn after_hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, amount: f32) {}
    /// vanilla actuallyHurt overrides before the base logic (Animal: resetLove)
    fn before_actually_hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, amount: f32) {}
    /// vanilla die(…) extra (conversions, slime splitting, …) — before loot
    fn on_death(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource) {}
    /// vanilla killedEntity (the killer's hook); returns whether loot drops
    fn should_drop_loot(&self, e: &EntityBase, ctx: &Ctx) -> bool {
        !self.is_baby(e) && ctx.rule_bool("minecraft:mob_drops")
    }
}

/// vanilla LivingEntity.hurtServer for a mob. Returns whether the damage was taken.
pub fn hurt_server<L: EntityLogic + HurtHooks + ?Sized>(ctx: &mut Ctx, e: &mut EntityBase, logic: &mut L, src: &DamageSource, damage: f32) -> bool {
    if is_invulnerable_to_base(e, src) || logic.invulnerable_to(e, src) || e.is_dead_or_dying() {
        return false;
    }
    if src.is(tag::IS_FIRE) && liv(e).effects.has(effects::id::FIRE_RESISTANCE) {
        return false;
    }
    liv(e).no_action_time = 0;
    let mut damage = damage.max(0.0);
    // vanilla applyItemBlocking: mobs do not use shields (no blocking item) → 0
    let blocked = false;
    if src.is(tag::IS_FREEZING) && super::entity_has_tag(e.kind, "minecraft:freeze_hurts_extra_types") {
        damage *= 5.0;
    }
    if src.is(tag::DAMAGES_HELMET) && !liv(e).item(crate::combat::items::Slot::Head).is_empty() {
        crate::combat::equipment::hurt_equipment(e, ctx, src, damage, &[crate::combat::items::Slot::Head]);
        damage *= 0.75;
    }
    if !damage.is_finite() {
        damage = f32::MAX;
    }
    let mut took_full = true;
    let st = liv(e);
    if st.damage_cooldown_time as f32 > 10.0 && !src.is(tag::BYPASSES_COOLDOWN) {
        if damage <= st.last_hurt {
            return false;
        }
        let d = damage - st.last_hurt;
        actually_hurt(ctx, e, logic, src, d);
        liv(e).last_hurt = damage;
        took_full = false;
    } else {
        st.last_hurt = damage;
        st.damage_cooldown_time = 20;
        actually_hurt(ctx, e, logic, src, damage);
        let st = liv(e);
        st.hurt_duration = 10;
        st.hurt_time = 10;
    }
    // vanilla resolveMobResponsibleForDamage / resolvePlayerResponsibleForDamage
    let tick_count = e.tick_count;
    if let Some(c) = &src.causing
        && c.is_living
        && !src.is(tag::NO_ANGER)
        && !(src.is_type("minecraft:wind_charge") && super::entity_has_tag(e.kind, "minecraft:no_anger_from_wind_charge"))
    {
        liv(e).set_last_hurt_by_mob(Some((c.id, c.uuid)), tick_count);
    }
    if let Some(c) = &src.causing
        && c.is_player
    {
        let st = liv(e);
        st.last_hurt_by_player = Some(c.uuid);
        st.last_hurt_by_player_memory_time = super::PLAYER_HURT_EXPERIENCE_TIME;
    }
    if took_full {
        crate::combat::packets::broadcast_damage_event(ctx, e, src);
        if !src.is(tag::NO_IMPACT) {
            // vanilla markHurt → hurtMarked: velocity sync
            e.sync_velocity = true;
        }
        if !src.is(tag::NO_KNOCKBACK) {
            deal_default_knockback(e, src, damage, blocked);
        }
    }
    if e.is_dead_or_dying() {
        if !crate::combat::totem::check_totem_mob(ctx, e, src) {
            if took_full && let Some(s) = logic.death_sound(e) {
                let vol = logic.sound_volume(e);
                let base = if logic.is_baby(e) { logic.baby_voice_base() } else { 1.0 };
                let pitch = voice_pitch_base(liv(e), base);
                super::tick::play_entity_sound(e, ctx, &s, vol, pitch);
            }
            die(ctx, e, logic, src);
        }
    } else if took_full
        && let Some(s) = logic.hurt_sound(e, src)
    {
        let vol = logic.sound_volume(e);
        let base = if logic.is_baby(e) { logic.baby_voice_base() } else { 1.0 };
        let pitch = voice_pitch_base(liv(e), base);
        super::tick::play_entity_sound(e, ctx, &s, vol, pitch);
    }
    let gt = ctx.game_time();
    let st = liv(e);
    st.last_damage_source = Some(src.clone());
    st.last_damage_stamp = gt;
    logic.after_hurt(e, ctx, src, damage);
    true
}

/// vanilla dealDefaultKnockback (projectiles push along their travel direction)
pub fn deal_default_knockback(e: &mut EntityBase, src: &DamageSource, damage: f32, _blocked: bool) {
    let (xd, zd) = src.knockback_dir(e.pos);
    apply_knockback(e, 0.4000000059604645, xd, zd);
    let _ = damage;
}

/// vanilla LivingEntity.knockback(power, xd, zd, …) on a mob
pub fn apply_knockback(e: &mut EntityBase, power: f64, xd: f64, zd: f64) {
    let (delta, on_ground) = (e.delta, e.on_ground);
    if let Some(d) = super::knockback(liv(e), delta, on_ground, power, xd, zd) {
        e.needs_sync = true;
        e.delta = d;
    }
}

/// vanilla actuallyHurt
pub fn actually_hurt<L: EntityLogic + HurtHooks + ?Sized>(ctx: &mut Ctx, e: &mut EntityBase, logic: &mut L, src: &DamageSource, dmg: f32) {
    logic.before_actually_hurt(e, ctx, src, dmg);
    if is_invulnerable_to_base(e, src) || logic.invulnerable_to(e, src) {
        return;
    }
    if !src.is(tag::BYPASSES_ARMOR) {
        crate::combat::equipment::hurt_armor(e, ctx, src, dmg);
    }
    let after_armor = super::armor_absorb(liv(e), src, dmg);
    let protection = crate::combat::enchant::damage_protection_mob(ctx, e, src);
    let dmg2 = super::magic_absorb(liv(e), src, after_armor, protection);
    let st = liv(e);
    let dmg3 = (dmg2 - st.absorption).max(0.0);
    let a = st.absorption - (dmg2 - dmg3);
    st.set_absorption(a);
    if dmg3 == 0.0 {
        return;
    }
    let fall_loc = fall_location(e, ctx);
    let fd = e.fall_distance as f32;
    let tick = e.tick_count;
    let alive = e.is_alive_living();
    liv(e).combat.record_damage(tick, alive, CombatEntry { source: src.clone(), damage: dmg3, fall_location: fall_loc, fall_distance: fd });
    let h = e.health();
    e.set_health(h - dmg3);
    let st = liv(e);
    let a = st.absorption - dmg3;
    st.set_absorption(a);
}

/// vanilla FallLocation.getCurrentFallLocation
pub fn fall_location(e: &EntityBase, ctx: &Ctx) -> Option<&'static str> {
    let st = e.living.as_deref()?;
    if let Some(p) = st.last_climbable_pos {
        return Some(crate::entity::damage::fall_location_for_block(ctx.block_state(p)));
    }
    if st.in_water() {
        return Some("water");
    }
    None
}

/// vanilla LivingEntity.die for a mob.
pub fn die<L: EntityLogic + HurtHooks + ?Sized>(ctx: &mut Ctx, e: &mut EntityBase, logic: &mut L, src: &DamageSource) {
    if e.removed.is_some() || liv(e).dead {
        return;
    }
    // vanilla getKillCredit → awardKillScore (scoreboards: agent C)
    if e.data.get(crate::entity::data::base::CUSTOM_NAME).is_some_and(|v| !matches!(v, crate::entity::DataValue::OptComponent(None))) {
        let name = crate::combat::display_name_of(e);
        let msg = liv(e).combat.death_message(name, None);
        tracing::info!("Named entity {:?} died: {}", e.kind, msg.to_plain());
    }
    liv(e).dead = true;
    logic.on_death(e, ctx, src);
    // vanilla: sourceEntity == null || sourceEntity.killedEntity(level, this, source)
    let drops = match src.causing.as_ref().map(|c| c.id) {
        Some(killer) => crate::entity::mobs::killed::killed_entity(ctx, killer, e, logic.as_any_mut()),
        None => true,
    };
    if drops {
        drop_all_death_loot(ctx, e, logic, src);
    }
    // (a converted victim is already discarded: vanilla's event reaches no tracker)
    if e.removed.is_none() {
        crate::combat::packets::broadcast_entity_event(e, 3);
    }
    // vanilla setPose(DYING)
    e.data.set(crate::entity::data::base::POSE, crate::entity::DataValue::Pose(7));
}

/// vanilla dropAllDeathLoot
pub fn drop_all_death_loot<L: EntityLogic + HurtHooks + ?Sized>(ctx: &mut Ctx, e: &mut EntityBase, logic: &mut L, src: &DamageSource) {
    let player_killed = liv(e).last_hurt_by_player_memory_time > 0;
    if logic.should_drop_loot(e, ctx) {
        if let Some(table) = logic.loot_table(e) {
            let drops = crate::combat::loot::entity_loot(ctx, e, &*logic, &table, src);
            for s in drops {
                spawn_at_location(ctx, e, s, 0.0);
            }
        }
        logic.drop_custom_death_loot(e, ctx, src, player_killed);
    }
    logic.drop_equipment(e, ctx);
    // vanilla dropExperience
    if !liv(e).skip_drop_experience && player_killed && !logic.is_baby(e) && ctx.rule_bool("minecraft:mob_drops") {
        let xp = logic.experience_reward(e, ctx);
        let pos = e.pos;
        crate::entity::types::experience_orb::award(ctx, pos, xp);
    }
}

/// vanilla Entity.spawnAtLocation(level, stack, yOffset): an item entity at the entity
/// position with the default pickup delay.
pub fn spawn_at_location(ctx: &mut Ctx, e: &EntityBase, stack: crate::item::ItemStack, y_offset: f32) {
    if stack.is_empty() {
        return;
    }
    let pos = Vec3::new(e.pos.x, e.pos.y + y_offset as f64, e.pos.z);
    let mut item = crate::entity::types::item::new_item_entity(ctx, pos, stack);
    if let Some(it) = item.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
        it.pickup_delay = 10;
    }
    ctx.add_fresh_entity(item);
}

/// vanilla getAttributeValue(ATTACK_DAMAGE) etc. convenience
pub fn attribute(e: &EntityBase, a: u8) -> f64 {
    e.living.as_deref().map(|l| l.attributes.value(a)).unwrap_or(crate::entity::attributes::DEFS[a as usize].default)
}

/// vanilla getAttributeValue(ATTACK_KNOCKBACK)-based Mob.getKnockback (enchantments: agent C)
pub fn knockback_strength(e: &EntityBase) -> f32 {
    (attribute(e, attr::ATTACK_KNOCKBACK) as f32) / 2.0
}

/// vanilla spawnAtLocation(level, stack, yOffset) + an added motion (shearing pushes the drops)
pub fn spawn_at_location_with(ctx: &mut Ctx, e: &EntityBase, stack: crate::item::ItemStack, y_offset: f32, add: Vec3) {
    if stack.is_empty() {
        return;
    }
    let pos = Vec3::new(e.pos.x, e.pos.y + y_offset as f64, e.pos.z);
    let mut item = crate::entity::types::item::new_item_entity(ctx, pos, stack);
    if let Some(it) = item.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
        it.pickup_delay = 10;
    }
    item.base.delta = Vec3::new(item.base.delta.x + add.x, item.base.delta.y + add.y, item.base.delta.z + add.z);
    ctx.add_fresh_entity(item);
}
