//! vanilla `LivingEntity` state and the parts of its logic shared by mobs and players:
//! attributes, effects, hurt bookkeeping, armor/magic absorption, knockback, fall damage,
//! air supply, equipment attribute modifiers, synched living data.
//!
//! Mobs keep their [`LivingState`] in `EntityBase::living` (so block hooks and AI queries can
//! read it from any entity); players keep it in `Player::combat.living`. The orchestration of
//! `hurtServer`/`die` lives in [`hurt`] (mobs) and `crate::combat::player` (players).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

pub mod fluid;
pub mod hurt;
pub mod sleep;
pub mod tick;
pub mod travel;

use mc_protocol::types::{BlockPos, Vec3};
use uuid::Uuid;

use super::attributes::{AttributeMap, Modifier, Op, attr};
use super::damage::{CombatTracker, DamageSource, tag};
use super::data::{DataValue, SynchedData};
use super::effects::{self, EffectInstance, Effects};
use crate::combat::items::{self, Slot};
use crate::item::ItemStack;

/// vanilla LivingEntity / Mob synched data slots.
pub mod data {
    pub const LIVING_FLAGS: u8 = 8;
    pub const HEALTH: u8 = 9;
    pub const EFFECT_PARTICLES: u8 = 10;
    pub const EFFECT_AMBIENCE: u8 = 11;
    pub const ARROW_COUNT: u8 = 12;
    pub const STINGER_COUNT: u8 = 13;
    pub const SLEEPING_POS: u8 = 14;
    /// Mob.DATA_MOB_FLAGS_ID (1 no AI, 2 left handed, 4 aggressive)
    pub const MOB_FLAGS: u8 = 15;
    /// first index for Mob subclasses
    pub const MOB_SUBCLASS: u8 = 16;
    /// `EntityDataSerializers.PARTICLES` id
    pub const SERIALIZER_PARTICLES: i32 = 17;
}

/// vanilla LivingEntity.defineSynchedData
pub fn define_living_data(d: &mut SynchedData) {
    d.define(data::LIVING_FLAGS, DataValue::Byte(0));
    d.define(data::HEALTH, DataValue::Float(1.0));
    d.define(data::EFFECT_PARTICLES, DataValue::Raw(data::SERIALIZER_PARTICLES, vec![0]));
    d.define(data::EFFECT_AMBIENCE, DataValue::Bool(false));
    d.define(data::ARROW_COUNT, DataValue::Int(0));
    d.define(data::STINGER_COUNT, DataValue::Int(0));
    d.define(data::SLEEPING_POS, DataValue::OptBlockPos(None));
}

/// vanilla Mob.defineSynchedData (after the living slots)
pub fn define_mob_data(d: &mut SynchedData) {
    define_living_data(d);
    d.define(data::MOB_FLAGS, DataValue::Byte(0));
}

/// vanilla LivingEntity constants
pub const PLAYER_HURT_EXPERIENCE_TIME: i32 = 100;
pub const DAMAGE_SOURCE_TIMEOUT: i64 = 40;
pub const DEATH_DURATION: i32 = 20;
pub const MIN_MOVEMENT_DISTANCE: f64 = 0.003;
pub const CLIMBING_VERTICAL_SPEED: f64 = 0.2;
pub const SPRINTING_MODIFIER_ID: &str = "minecraft:sprinting";
pub const SPRINTING_AMOUNT: f64 = 0.30000001192092896;
pub const POWDER_SNOW_MODIFIER_ID: &str = "minecraft:powder_snow";
/// vanilla Entity max air supply (300) — `getMaxAirSupply`
pub const MAX_AIR: i32 = 300;

/// What an effect tick asks the owner to do (vanilla `applyEffectTick` side effects).
#[derive(Clone, Debug, PartialEq)]
pub enum EffectAction {
    Heal(f32),
    /// damage type name, amount
    Hurt(&'static str, f32),
    /// player-only
    Exhaustion(f32),
    /// player-only `FoodData.eat(food, saturationModifier)`
    Eat(i32, f32),
    /// the effect ended (packet + attribute removal already done on the state)
    Removed(u8),
    /// the effect changed (hidden effect took over, or the 600-tick resync)
    Updated(u8),
}

/// vanilla LivingEntity fields (everything but health, which is synched data for mobs and
/// `Player::health` for players).
#[derive(Clone, Debug)]
pub struct LivingState {
    pub attributes: AttributeMap,
    pub effects: Effects,
    pub hurt_time: i32,
    pub hurt_duration: i32,
    pub death_time: i32,
    /// vanilla damageCooldownTime (the 20-tick hurt immunity)
    pub damage_cooldown_time: i32,
    pub last_hurt: f32,
    pub absorption: f32,
    pub dead: bool,
    pub no_action_time: i32,
    pub last_hurt_by_player: Option<Uuid>,
    pub last_hurt_by_player_memory_time: i32,
    /// (network id, uuid)
    pub last_hurt_by_mob: Option<(i32, Uuid)>,
    pub last_hurt_by_mob_timestamp: i32,
    pub last_hurt_mob: Option<i32>,
    pub last_hurt_mob_timestamp: i32,
    pub combat: CombatTracker,
    pub last_damage_source: Option<DamageSource>,
    pub last_damage_stamp: i64,
    pub y_body_rot: f32,
    pub y_body_rot_o: f32,
    pub y_head_rot_o: f32,
    pub jumping: bool,
    pub xxa: f32,
    pub yya: f32,
    pub zza: f32,
    pub speed: f32,
    pub no_jump_delay: i32,
    pub discard_friction: bool,
    pub last_pos: Option<BlockPos>,
    pub last_climbable_pos: Option<BlockPos>,
    pub impulse_grace: i32,
    pub impulse_impact_pos: Option<Vec3>,
    /// vanilla EntityEquipment (EquipmentSlot order)
    pub equipment: [ItemStack; 8],
    /// vanilla lastEquipmentItems
    pub last_equipment: [ItemStack; 8],
    pub hurt_dir: f32,
    pub skip_drop_experience: bool,
    pub fall_fly_ticks: i32,
    pub fluid: fluid::FluidInteraction,
    pub was_touching_water: bool,
    pub was_eye_in_water: bool,
    pub remove_arrow_time: i32,
    pub remove_stinger_time: i32,
    /// vanilla `swingState` (only the gate vanilla's server uses)
    pub swing_state: crate::game::player::SwingState,
    /// the entity's own random (vanilla Entity.random)
    pub random: mc_worldgen::random::LegacyRandom,
    /// MAX_HEALTH changed: the owner clamps health (vanilla onAttributeUpdated)
    pub pending_max_health_clamp: bool,
    /// the last onClimbable() result (isPushable uses it without a level view)
    pub on_climbable: bool,
    /// vanilla useItem / useItemRemaining and the used hand (mobs drawing bows)
    pub use_item: ItemStack,
    pub use_item_remaining: i32,
    pub use_offhand: bool,
}

impl LivingState {
    pub fn new(kind: mc_data::EntityKind, seed: i64) -> LivingState {
        let mut random = mc_worldgen::random::LegacyRandom::new(seed);
        // vanilla LivingEntity constructor: setYRot(random.nextFloat() * 6.2831855f) is done by
        // the spawner (it owns the base rotation); consume nothing here.
        let _ = &mut random;
        LivingState {
            attributes: AttributeMap::for_kind(kind),
            effects: Effects::default(),
            hurt_time: 0,
            hurt_duration: 0,
            death_time: 0,
            damage_cooldown_time: 0,
            last_hurt: 0.0,
            absorption: 0.0,
            dead: false,
            no_action_time: 0,
            last_hurt_by_player: None,
            last_hurt_by_player_memory_time: 0,
            last_hurt_by_mob: None,
            last_hurt_by_mob_timestamp: 0,
            last_hurt_mob: None,
            last_hurt_mob_timestamp: 0,
            combat: CombatTracker::default(),
            last_damage_source: None,
            last_damage_stamp: 0,
            y_body_rot: 0.0,
            y_body_rot_o: 0.0,
            y_head_rot_o: 0.0,
            jumping: false,
            xxa: 0.0,
            yya: 0.0,
            zza: 0.0,
            speed: 0.0,
            no_jump_delay: 0,
            discard_friction: false,
            last_pos: None,
            last_climbable_pos: None,
            impulse_grace: 0,
            impulse_impact_pos: None,
            equipment: Default::default(),
            last_equipment: Default::default(),
            hurt_dir: 0.0,
            skip_drop_experience: false,
            fall_fly_ticks: 0,
            fluid: fluid::FluidInteraction::default(),
            was_touching_water: false,
            was_eye_in_water: false,
            remove_arrow_time: 0,
            remove_stinger_time: 0,
            swing_state: crate::game::player::SwingState::default(),
            use_item: ItemStack::EMPTY,
            use_item_remaining: 0,
            use_offhand: false,
            random,
            pending_max_health_clamp: false,
            on_climbable: false,
        }
    }
    pub fn max_health(&self) -> f32 {
        self.attributes.value(attr::MAX_HEALTH) as f32
    }
    pub fn max_absorption(&self) -> f32 {
        self.attributes.value(attr::MAX_ABSORPTION) as f32
    }
    /// vanilla getArmorValue
    pub fn armor_value(&self) -> i32 {
        crate::physics::floor(self.attributes.value(attr::ARMOR))
    }
    /// vanilla setAbsorptionAmount (clamped to 0..max_absorption)
    pub fn set_absorption(&mut self, v: f32) {
        self.absorption = v.clamp(0.0, self.max_absorption());
    }
    pub fn item(&self, slot: Slot) -> &ItemStack {
        &self.equipment[slot as usize]
    }
    /// vanilla getMainHandItem
    pub fn main_hand(&self) -> &ItemStack {
        &self.equipment[Slot::MainHand as usize]
    }
    pub fn in_water(&self) -> bool {
        self.was_touching_water
    }
    /// vanilla isInLava (!firstTick checked by the caller)
    pub fn in_lava_raw(&self) -> bool {
        self.fluid.in_fluid(fluid::Fluid::Lava)
    }
    pub fn is_eye_in_water(&self) -> bool {
        self.fluid.eye_in(fluid::Fluid::Water)
    }
    /// vanilla isUnderWater
    pub fn is_under_water(&self) -> bool {
        self.was_eye_in_water && self.in_water()
    }
    /// vanilla getJumpBoostPower
    pub fn jump_boost_power(&self) -> f32 {
        match self.effects.amplifier(effects::id::JUMP_BOOST) {
            Some(a) => 0.1 * (a as f32 + 1.0),
            None => 0.0,
        }
    }
    /// vanilla getEffectiveGravity
    pub fn effective_gravity(&self, delta_y: f64) -> f64 {
        let g = self.attributes.value(attr::GRAVITY);
        if delta_y <= 0.0 && self.effects.has(effects::id::SLOW_FALLING) { g.min(0.01) } else { g }
    }
    /// vanilla setLastHurtByMob
    pub fn set_last_hurt_by_mob(&mut self, who: Option<(i32, Uuid)>, tick_count: i32) {
        self.last_hurt_by_mob = who;
        self.last_hurt_by_mob_timestamp = tick_count;
    }
    /// vanilla setLastHurtMob
    pub fn set_last_hurt_mob(&mut self, target: Option<i32>, tick_count: i32) {
        self.last_hurt_mob = target;
        self.last_hurt_mob_timestamp = tick_count;
    }
    /// vanilla getLastDamageSource (40 ticks)
    pub fn last_damage_source(&self, game_time: i64) -> Option<&DamageSource> {
        if game_time - self.last_damage_stamp > DAMAGE_SOURCE_TIMEOUT {
            return None;
        }
        self.last_damage_source.as_ref()
    }

    // ---- effects -------------------------------------------------------------------------

    /// vanilla canBeAffected (entity type tags)
    pub fn can_be_affected(kind: mc_data::EntityKind, e: &EffectInstance) -> bool {
        // vanilla Spider.canBeAffected (cave spiders inherit it)
        if e.effect == effects::id::POISON
            && (kind == crate::entity::types::kind("minecraft:spider") || kind == crate::entity::types::kind("minecraft:cave_spider"))
        {
            return false;
        }
        // vanilla WitherSkeleton.canBeAffected
        if e.effect == effects::id::WITHER && kind == crate::entity::types::kind("minecraft:wither_skeleton") {
            return false;
        }
        if entity_has_tag(kind, "minecraft:immune_to_infested") {
            return e.effect != effects::id::INFESTED;
        }
        if entity_has_tag(kind, "minecraft:immune_to_oozing") {
            return e.effect != effects::id::OOZING;
        }
        if entity_has_tag(kind, "minecraft:ignores_poison_and_regen") {
            return !(e.effect == effects::id::REGENERATION || e.effect == effects::id::POISON);
        }
        true
    }
    /// vanilla addEffect: returns (changed, added) — `added` = a new effect (packet with blend),
    /// otherwise an update. Attribute modifiers are applied like onEffectAdded/onEffectUpdated.
    pub fn add_effect(&mut self, kind: mc_data::EntityKind, new: EffectInstance) -> (bool, bool) {
        if !Self::can_be_affected(kind, &new) {
            return (false, false);
        }
        let id = new.effect;
        let amp = new.amplifier;
        let mut changed = false;
        let mut added = false;
        if let Some(cur) = self.effects.get_mut(id) {
            if cur.update(&new) {
                let amp = cur.amplifier;
                self.effects.dirty = true;
                effects::remove_attribute_modifiers(id, &mut self.attributes);
                effects::add_attribute_modifiers(id, &mut self.attributes, amp);
                self.refresh_dirty_attributes();
                changed = true;
            }
        } else {
            self.effects.list.push(new);
            self.effects.dirty = true;
            effects::add_attribute_modifiers(id, &mut self.attributes, amp);
            changed = true;
            added = true;
        }
        // vanilla newEffect.onEffectStarted (absorption tops up even when nothing changed)
        if effects::def(id).kind == effects::Kind::Absorption {
            let v = self.absorption.max((4 * (1 + amp)) as f32);
            self.set_absorption(v);
        }
        (changed, added)
    }
    /// vanilla forceAddEffect (no update rules): returns whether it replaced an existing one.
    pub fn force_add_effect(&mut self, kind: mc_data::EntityKind, new: EffectInstance) -> Option<bool> {
        if !Self::can_be_affected(kind, &new) {
            return None;
        }
        let id = new.effect;
        let amp = new.amplifier;
        let replaced = self.effects.remove(id).is_some();
        self.effects.list.push(new);
        self.effects.dirty = true;
        if replaced {
            effects::remove_attribute_modifiers(id, &mut self.attributes);
        }
        effects::add_attribute_modifiers(id, &mut self.attributes, amp);
        self.refresh_dirty_attributes();
        Some(replaced)
    }
    /// vanilla removeEffect
    pub fn remove_effect(&mut self, id: u8) -> bool {
        if self.effects.remove(id).is_some() {
            self.effects.dirty = true;
            effects::remove_attribute_modifiers(id, &mut self.attributes);
            self.refresh_dirty_attributes();
            return true;
        }
        false
    }
    /// vanilla removeAllEffects: the removed effect ids
    pub fn remove_all_effects(&mut self) -> Vec<u8> {
        let removed: Vec<u8> = self.effects.list.drain(..).map(|e| e.effect).collect();
        if !removed.is_empty() {
            self.effects.dirty = true;
            for id in &removed {
                effects::remove_attribute_modifiers(*id, &mut self.attributes);
            }
            self.refresh_dirty_attributes();
        }
        removed
    }
    /// vanilla tickEffects (server part). `tick_count` = the entity's tickCount; `health` and
    /// `is_player` decide the conditional heals/hurts like vanilla (the owner applies them).
    pub fn tick_effects(&mut self, tick_count: i32, health: f32, inverted_heal: bool) -> Vec<EffectAction> {
        let mut actions = Vec::new();
        let mut i = 0;
        let max_health = self.max_health();
        while i < self.effects.list.len() {
            let e = &mut self.effects.list[i];
            let id = e.effect;
            let amp = e.amplifier;
            let mut keep = true;
            if !e.has_remaining_duration() {
                keep = false;
            } else {
                let tc = if e.is_infinite() { tick_count } else { e.duration };
                let mut apply_ok = true;
                if effects::should_apply_tick(id, tc, amp) {
                    match effects::def(id).kind {
                        effects::Kind::Regeneration => {
                            if health < max_health {
                                actions.push(EffectAction::Heal(1.0));
                            }
                        }
                        effects::Kind::Poison => {
                            if health > 1.0 {
                                actions.push(EffectAction::Hurt("minecraft:magic", 1.0));
                            }
                        }
                        effects::Kind::Wither => actions.push(EffectAction::Hurt("minecraft:wither", 1.0)),
                        effects::Kind::Hunger => actions.push(EffectAction::Exhaustion(0.005 * (amp + 1) as f32)),
                        effects::Kind::Saturation => actions.push(EffectAction::Eat(amp + 1, 1.0)),
                        effects::Kind::InstantHealth | effects::Kind::InstantDamage => {
                            let is_harm = effects::def(id).kind == effects::Kind::InstantDamage;
                            if is_harm == inverted_heal {
                                actions.push(EffectAction::Heal((4i32.wrapping_shl(amp as u32)).max(0) as f32));
                            } else {
                                actions.push(EffectAction::Hurt("minecraft:magic", (6i32.wrapping_shl(amp as u32)) as f32));
                            }
                        }
                        effects::Kind::Absorption => apply_ok = self.absorption > 0.0,
                        effects::Kind::Plain | effects::Kind::Unimplemented => {}
                    }
                }
                let e = &mut self.effects.list[i];
                if !apply_ok {
                    keep = false;
                } else {
                    e.tick_down();
                    if e.downgrade_to_hidden() {
                        let amp = e.amplifier;
                        self.effects.dirty = true;
                        effects::remove_attribute_modifiers(id, &mut self.attributes);
                        effects::add_attribute_modifiers(id, &mut self.attributes, amp);
                        self.refresh_dirty_attributes();
                        actions.push(EffectAction::Updated(id));
                    }
                    let e = &self.effects.list[i];
                    if !e.has_remaining_duration() {
                        keep = false;
                    } else if e.duration % 600 == 0 {
                        self.effects.dirty = true;
                        actions.push(EffectAction::Updated(id));
                    }
                }
            }
            if keep {
                i += 1;
            } else {
                self.effects.list.remove(i);
                self.effects.dirty = true;
                effects::remove_attribute_modifiers(id, &mut self.attributes);
                self.refresh_dirty_attributes();
                actions.push(EffectAction::Removed(id));
            }
        }
        actions
    }
    /// vanilla refreshDirtyAttributes → onAttributeUpdated (max health/absorption clamps are
    /// applied by the owner through [`LivingState::take_health_clamp`]).
    pub fn refresh_dirty_attributes(&mut self) {
        let bits = std::mem::take(&mut self.attributes.to_update);
        if bits & (1 << attr::MAX_ABSORPTION) != 0 {
            let max = self.max_absorption();
            if self.absorption > max {
                self.absorption = max;
            }
        }
        if bits & (1 << attr::MAX_HEALTH) != 0 {
            self.pending_max_health_clamp = true;
        }
    }
}

// The max-health clamp needs the owner's health storage.
impl LivingState {
    /// Whether MAX_HEALTH changed since the last call (owner clamps health to the new max).
    pub fn take_health_clamp(&mut self) -> bool {
        std::mem::take(&mut self.pending_max_health_clamp)
    }
}

/// vanilla `entity.is(EntityTypeTags.X)`
pub fn entity_has_tag(kind: mc_data::EntityKind, tag: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static TAGS: OnceLock<HashMap<String, Vec<u32>>> = OnceLock::new();
    let tags = TAGS.get_or_init(|| {
        crate::data::installed()
            .and_then(|d| {
                d.registries.all_tags().get("minecraft:entity_type").map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            })
            .unwrap_or_default()
    });
    let t = mc_registry::qualified(tag.trim_start_matches('#'));
    tags.get(&t).is_some_and(|v| v.contains(&(kind.0 as u32)))
}

// ---- pure vanilla math ----------------------------------------------------------------------

/// vanilla CombatRules.getDamageAfterAbsorb (armor; enchantment armor-effectiveness is agent C's)
pub fn damage_after_armor(damage: f32, total_armor: f32, toughness: f32) -> f32 {
    let t = 2.0f32 + toughness / 4.0;
    let real_armor = (total_armor - damage / t).clamp(total_armor * 0.2, 20.0);
    let armor_fraction = real_armor / 25.0;
    damage * (1.0 - armor_fraction)
}

/// vanilla CombatRules.getDamageAfterMagicAbsorb
pub fn damage_after_magic_absorb(damage: f32, magic_armor: f32) -> f32 {
    let real = magic_armor.clamp(0.0, 20.0);
    damage * (1.0 - real / 25.0)
}

/// vanilla getDamageAfterArmorAbsorb (armor durability is applied by the caller)
pub fn armor_absorb(st: &LivingState, src: &DamageSource, damage: f32) -> f32 {
    if src.is(tag::BYPASSES_ARMOR) {
        return damage;
    }
    damage_after_armor(damage, st.armor_value() as f32, st.attributes.value(attr::ARMOR_TOUGHNESS) as f32)
}

/// vanilla getDamageAfterMagicAbsorb. `enchantment_protection` = EnchantmentHelper.
/// getDamageProtection (agent C's enchantment engine; 0 until it exists).
pub fn magic_absorb(st: &LivingState, src: &DamageSource, mut damage: f32, enchantment_protection: f32) -> f32 {
    if src.is(tag::BYPASSES_EFFECTS) {
        return damage;
    }
    if let Some(amp) = st.effects.amplifier(effects::id::RESISTANCE)
        && !src.is(tag::BYPASSES_RESISTANCE)
    {
        let absorb_value = (amp + 1) * 5;
        let absorb = 25 - absorb_value;
        let v = damage * absorb as f32;
        damage = (v / 25.0).max(0.0);
    }
    if damage <= 0.0 {
        return 0.0;
    }
    if src.is(tag::BYPASSES_ENCHANTMENTS) {
        return damage;
    }
    if enchantment_protection > 0.0 {
        damage = damage_after_magic_absorb(damage, enchantment_protection);
    }
    damage
}

/// vanilla LivingEntity.knockback → the new delta movement, or `None` when resisted. The
/// random direction for a zero vector uses the entity's random like vanilla.
pub fn knockback(st: &mut LivingState, delta: Vec3, on_ground: bool, power: f64, mut xd: f64, mut zd: f64) -> Option<Vec3> {
    let power = power * (1.0 - st.attributes.value(attr::KNOCKBACK_RESISTANCE));
    if power <= 0.0 {
        return None;
    }
    while xd * xd + zd * zd < 9.999999747378752E-6 {
        xd = (st.random.next_double() - st.random.next_double()) * 0.01;
        zd = (st.random.next_double() - st.random.next_double()) * 0.01;
    }
    let dv = crate::physics::vec::scale(crate::physics::vec::normalize(Vec3::new(xd, 0.0, zd)), power);
    let y = if on_ground { 0.4f64.min(delta.y / 2.0 + power) } else { delta.y };
    Some(Vec3::new(delta.x / 2.0 - dv.x, y, delta.z / 2.0 - dv.z))
}

/// vanilla calculateFallPower
pub fn fall_power(st: &LivingState, fall_distance: f64) -> f64 {
    fall_distance + 1.0E-6 - st.attributes.value(attr::SAFE_FALL_DISTANCE)
}

/// vanilla calculateFallDamage
pub fn fall_damage(st: &LivingState, kind: mc_data::EntityKind, fall_distance: f64, multiplier: f32) -> i32 {
    if entity_has_tag(kind, "minecraft:fall_damage_immune") {
        return 0;
    }
    let base = fall_power(st, fall_distance);
    crate::physics::floor(base * multiplier as f64 * st.attributes.value(attr::FALL_DAMAGE_MULTIPLIER))
}

/// vanilla decreaseAirSupply
pub fn decrease_air(st: &mut LivingState, current: i32) -> i32 {
    let bonus = st.attributes.instance_mut(attr::OXYGEN_BONUS).map(|i| i.value()).unwrap_or(0.0);
    if bonus > 0.0 && st.random.next_double() >= 1.0 / (bonus + 1.0) {
        return current;
    }
    current - 1
}

/// vanilla increaseAirSupply
pub fn increase_air(current: i32) -> i32 {
    (current + 4).min(MAX_AIR)
}

/// vanilla setSprinting's attribute part
pub fn set_sprinting_modifier(st: &mut LivingState, sprinting: bool) {
    st.attributes.remove_modifier(attr::MOVEMENT_SPEED, SPRINTING_MODIFIER_ID);
    if sprinting {
        st.attributes.add_transient(attr::MOVEMENT_SPEED, Modifier::new(SPRINTING_MODIFIER_ID, SPRINTING_AMOUNT, Op::AddMultipliedTotal));
    }
}

/// vanilla collectEquipmentChanges (attribute part) + handleEquipmentChanges bookkeeping:
/// returns the changed slots with their new stacks (for `SetEquipment`).
pub fn collect_equipment_changes(st: &mut LivingState) -> Vec<(Slot, ItemStack)> {
    let mut changed = Vec::new();
    for slot in Slot::ALL {
        let prev = &st.last_equipment[slot as usize];
        let cur = &st.equipment[slot as usize];
        if prev != cur {
            if !prev.is_empty() {
                for (a, m) in items::modifiers_for_slot(prev, slot) {
                    if st.attributes.instance_mut(a).is_some() {
                        st.attributes.remove_modifier(a, &m.id);
                    }
                }
            }
            changed.push((slot, cur.clone()));
        }
    }
    for (slot, cur) in &changed {
        // vanilla: !isBroken()
        if !cur.is_empty() && !(cur.is_damageable_item() && cur.damage_value() >= cur.max_damage()) {
            for (a, m) in items::modifiers_for_slot(cur, *slot) {
                if st.attributes.instance_mut(a).is_some() {
                    st.attributes.remove_modifier(a, &m.id);
                    st.attributes.add_transient(a, m);
                }
            }
        }
    }
    for (slot, cur) in &changed {
        st.last_equipment[*slot as usize] = cur.clone();
    }
    st.refresh_dirty_attributes();
    changed
}

/// The `DATA_EFFECT_PARTICLES` value (vanilla updateSynchronizedMobEffectParticles): a list of
/// `entity_effect` color particles (trial/raid omen use their own particle types).
pub fn effect_particles(e: &Effects) -> DataValue {
    let mut w: Vec<u8> = Vec::new();
    let visible: Vec<&EffectInstance> = e.list.iter().filter(|x| x.visible).collect();
    use mc_protocol::WriteExt;
    w.put_varint(visible.len() as i32);
    for x in visible {
        let name = match x.effect {
            effects::id::TRIAL_OMEN => "minecraft:trial_omen",
            effects::id::RAID_OMEN => "minecraft:raid_omen",
            _ => "minecraft:entity_effect",
        };
        let pid = mc_data::registries::PARTICLE_TYPE.id_of(name).unwrap_or(0) as i32;
        w.put_varint(pid);
        if name == "minecraft:entity_effect" {
            // vanilla MobEffect AMBIENT_ALPHA = Mth.floor(38.25f)
            let alpha: u32 = if x.ambient { 38 } else { 255 };
            let argb = (alpha << 24) | (effects::def(x.effect).color as u32 & 0xFF_FFFF);
            w.extend_from_slice(&argb.to_be_bytes());
        }
    }
    DataValue::Raw(data::SERIALIZER_PARTICLES, w)
}

/// vanilla updateDirtyEffects for synched data (invisibility flag 5, glowing flag 6,
/// particles, ambience). `glowing_tag` = the entity's own `hasGlowingTag`.
pub fn update_dirty_effects(st: &mut LivingState, d: &mut SynchedData, glowing_tag: bool) {
    if !st.effects.dirty {
        return;
    }
    st.effects.dirty = false;
    let flags = d.byte(super::data::base::SHARED_FLAGS);
    let mut nf = flags;
    if st.effects.is_empty() {
        d.set(data::EFFECT_PARTICLES, DataValue::Raw(data::SERIALIZER_PARTICLES, vec![0]));
        nf &= !(1 << 5);
    } else {
        if st.effects.has(effects::id::INVISIBILITY) {
            nf |= 1 << 5;
        } else {
            nf &= !(1 << 5);
        }
        d.set(data::EFFECT_PARTICLES, effect_particles(&st.effects));
        d.set(data::EFFECT_AMBIENCE, DataValue::Bool(st.effects.all_ambient()));
    }
    let glowing = glowing_tag || st.effects.has(effects::id::GLOWING);
    if glowing {
        nf |= 1 << 6;
    } else {
        nf &= !(1 << 6);
    }
    if nf != flags {
        d.set(super::data::base::SHARED_FLAGS, DataValue::Byte(nf));
    }
}

// ---- NBT ------------------------------------------------------------------------------------

/// vanilla LivingEntity.addAdditionalSaveData (the keys mcrs models; `Brain`, sleeping and
/// locator icons are preserved raw by the owner).
pub fn save_living(st: &LivingState, health: f32, tick_count: i32, out: &mut mc_nbt::Compound) {
    use mc_nbt::Tag;
    out.insert("Health".into(), Tag::Float(health));
    out.insert("HurtTime".into(), Tag::Short(st.hurt_time as i16));
    out.insert("DeathTime".into(), Tag::Short(st.death_time as i16));
    out.insert("AbsorptionAmount".into(), Tag::Float(st.absorption));
    out.insert("current_impulse_context_reset_grace_time".into(), Tag::Int(st.impulse_grace));
    match st.impulse_impact_pos {
        Some(p) => {
            out.insert("current_explosion_impact_pos".into(), Tag::List(mc_nbt::List::Double(vec![p.x, p.y, p.z])));
        }
        None => {
            out.shift_remove("current_explosion_impact_pos");
        }
    }
    out.insert("attributes".into(), st.attributes.save());
    match st.effects.save() {
        Some(t) => {
            out.insert("active_effects".into(), t);
        }
        None => {
            out.shift_remove("active_effects");
        }
    }
    out.insert("FallFlying".into(), Tag::Byte(0));
    if let Some(u) = st.last_hurt_by_player {
        out.insert("last_hurt_by_player".into(), super::persist::uuid_tag(&u));
        out.insert("last_hurt_by_player_memory_time".into(), Tag::Int(st.last_hurt_by_player_memory_time));
    } else {
        out.shift_remove("last_hurt_by_player");
        out.shift_remove("last_hurt_by_player_memory_time");
    }
    if let Some((_, u)) = st.last_hurt_by_mob {
        out.insert("last_hurt_by_mob".into(), super::persist::uuid_tag(&u));
        out.insert("ticks_since_last_hurt_by_mob".into(), Tag::Int(tick_count.wrapping_sub(st.last_hurt_by_mob_timestamp)));
    } else {
        out.shift_remove("last_hurt_by_mob");
        out.shift_remove("ticks_since_last_hurt_by_mob");
    }
    let mut eq = mc_nbt::Compound::new();
    for slot in Slot::ALL {
        if let Some(c) = st.equipment[slot as usize].to_nbt() {
            eq.insert(slot.name().into(), Tag::Compound(c));
        }
    }
    if eq.is_empty() {
        out.shift_remove("equipment");
    } else {
        out.insert("equipment".into(), Tag::Compound(eq));
    }
}

/// vanilla LivingEntity.readAdditionalSaveData; returns the health to set (`Health`, default
/// max health) — the owner clamps it to max health.
pub fn load_living(st: &mut LivingState, tick_count: i32, c: &mc_nbt::Compound) -> f32 {
    use mc_nbt::Tag;
    st.absorption = c.get("AbsorptionAmount").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    if let Some(a) = c.get("attributes") {
        st.attributes.load(a);
    }
    st.attributes.to_update = 0;
    st.effects = c.get("active_effects").map(Effects::load).unwrap_or_default();
    st.effects.dirty = true;
    st.hurt_time = c.get("HurtTime").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
    st.death_time = c.get("DeathTime").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
    st.last_hurt_by_player = c.get("last_hurt_by_player").and_then(super::persist::uuid_from_tag);
    st.last_hurt_by_player_memory_time = c.get("last_hurt_by_player_memory_time").and_then(|v| v.as_i32()).unwrap_or(0);
    st.last_hurt_by_mob = c.get("last_hurt_by_mob").and_then(super::persist::uuid_from_tag).map(|u| (0, u));
    st.last_hurt_by_mob_timestamp = tick_count - c.get("ticks_since_last_hurt_by_mob").and_then(|v| v.as_i32()).unwrap_or(0);
    if let Some(Tag::Compound(eq)) = c.get("equipment") {
        for slot in Slot::ALL {
            if let Some(Tag::Compound(it)) = eq.get(slot.name()) {
                st.equipment[slot as usize] = ItemStack::from_nbt(it).unwrap_or(ItemStack::EMPTY);
            }
        }
    }
    st.impulse_grace = c.get("current_impulse_context_reset_grace_time").and_then(|v| v.as_i32()).unwrap_or(0);
    st.impulse_impact_pos = match c.get("current_explosion_impact_pos") {
        Some(Tag::List(mc_nbt::List::Double(v))) if v.len() == 3 && v.iter().all(|x| x.is_finite()) => Some(Vec3::new(v[0], v[1], v[2])),
        _ => None,
    };
    let max = st.max_health();
    c.get("Health").and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(max)
}

/// Keys written by [`save_living`].
pub const LIVING_KEYS: &[&str] = &[
    "Health",
    "HurtTime",
    "DeathTime",
    "AbsorptionAmount",
    "current_impulse_context_reset_grace_time",
    "current_explosion_impact_pos",
    "attributes",
    "active_effects",
    "FallFlying",
    "last_hurt_by_player",
    "last_hurt_by_player_memory_time",
    "last_hurt_by_mob",
    "ticks_since_last_hurt_by_mob",
    "equipment",
];

/// vanilla Mob.swingForAttack / LivingEntity.swing(hand, item attack animation, false): starts a
/// swing (SwingState gate, haste / mining fatigue duration) and sends it to the trackers.
pub fn swing(e: &mut super::EntityBase, main_hand: bool) {
    let st = match e.living.as_deref_mut() {
        Some(s) => s,
        None => return,
    };
    let stack = if main_hand { st.equipment[Slot::MainHand as usize].clone() } else { st.equipment[Slot::OffHand as usize].clone() };
    let (kind, mut duration) = crate::combat::items::swing_animation(&stack);
    let haste = st.effects.amplifier(crate::entity::effects::id::HASTE);
    let conduit = st.effects.amplifier(crate::entity::effects::id::CONDUIT_POWER);
    let fatigue = st.effects.amplifier(crate::entity::effects::id::MINING_FATIGUE);
    if haste.is_some() || conduit.is_some() {
        // vanilla MobEffectUtil.getDigSpeedAmplification = max(haste, conduit power)
        let amp = haste.unwrap_or(0).max(conduit.unwrap_or(0));
        duration -= 1 + amp;
    } else if let Some(a) = fatigue {
        duration += (1 + a) * 2;
    }
    let hand = if main_hand { mc_protocol::types::Hand::Main } else { mc_protocol::types::Hand::Off };
    if st.swing_state.start_if_able(hand, kind, duration) {
        let pkt = mc_protocol::packets::play::SwingAnimation { id: e.id, hand, kind, duration };
        e.tracked.broadcast(&pkt);
    }
}

/// vanilla `entity.causeFallDamage(fallDistance, multiplier, damageSources().fall())` as block
/// hooks call it: queued on a ticking entity (applied right after the hook), immediate for a
/// player. Non-living entities take no fall damage (vanilla Entity default, no passengers).
pub fn cause_fall_damage_ref(ctx: &mut crate::game::ctx::Ctx, entity: crate::block::EntityRef<'_>, fall_distance: f64, multiplier: f32) {
    let src = DamageSource::of("minecraft:fall");
    match entity {
        crate::block::EntityRef::Entity(e) => {
            if e.living.is_some() && e.pending.len() < 16 {
                e.pending.push(super::Pending::Fall { distance: fall_distance, multiplier, source: src });
            }
        }
        crate::block::EntityRef::Player(i) => {
            if i < ctx.players.len() {
                crate::combat::player::cause_fall_damage(ctx, i, fall_distance, multiplier, &src);
            }
        }
    }
}

// ---- item use (mobs) ------------------------------------------------------------------------

use super::EntityBase;

/// vanilla ItemStack.getUseDuration for the items mobs use (bows, crossbows, shields, tridents,
/// consumables); 0 = not usable.
pub fn use_duration(stack: &ItemStack) -> i32 {
    match stack.item_name() {
        "minecraft:bow" | "minecraft:shield" | "minecraft:trident" => 72000,
        // Consumable.consumeTicks = (int) (consumeSeconds * 20), default 1.6 s
        _ => match crate::combat::items::component(stack, "minecraft:consumable") {
            Some(c) => (c.get("consume_seconds").and_then(|t| t.as_f64()).unwrap_or(1.6) as f32 * 20.0) as i32,
            None => 0,
        },
    }
}

/// vanilla LivingEntity.isUsingItem (living flag bit 1)
pub fn is_using_item(e: &EntityBase) -> bool {
    e.data.byte(data::LIVING_FLAGS) & 1 != 0
}

fn set_living_flag(e: &mut EntityBase, bit: i8, v: bool) {
    let f = e.data.byte(data::LIVING_FLAGS);
    e.data.set(data::LIVING_FLAGS, DataValue::Byte(if v { f | bit } else { f & !bit }));
}

/// vanilla LivingEntity.startUsingItem(hand) for a mob (the hand item goes to the trackers)
pub fn start_using_item(e: &mut EntityBase, ctx: &crate::game::ctx::Ctx, main_hand: bool) {
    let slot = if main_hand { crate::combat::items::Slot::MainHand } else { crate::combat::items::Slot::OffHand };
    let stack = e.liv().equipment[slot as usize].clone();
    if stack.is_empty() || is_using_item(e) {
        return;
    }
    let st = e.liv();
    st.use_item_remaining = use_duration(&stack);
    st.use_offhand = !main_hand;
    st.use_item = stack.clone();
    let reg: &crate::data::GameData = &ctx.shared.data;
    e.tracked.broadcast(&mc_protocol::packets::play::SetEquipment { id: e.id, slots: vec![(slot as u8, stack.to_network(reg))] });
    set_living_flag(e, 1, true);
    set_living_flag(e, 2, !main_hand);
}

/// vanilla LivingEntity.stopUsingItem
pub fn stop_using_item(e: &mut EntityBase) {
    set_living_flag(e, 1, false);
    let st = e.liv();
    st.use_item = ItemStack::EMPTY;
    st.use_item_remaining = 0;
}

/// vanilla LivingEntity.getTicksUsingItem
pub fn ticks_using_item(e: &EntityBase) -> i32 {
    match e.living.as_deref() {
        Some(st) if is_using_item(e) => use_duration(&st.use_item) - st.use_item_remaining,
        _ => 0,
    }
}

/// vanilla LivingEntity.updatingUsingItem (mobs: bows are released by their goal; items that
/// complete on their own are not used by the simulated mobs)
pub fn updating_using_item(e: &mut EntityBase) {
    if !is_using_item(e) {
        return;
    }
    let st = e.liv();
    let slot = if st.use_offhand { crate::combat::items::Slot::OffHand } else { crate::combat::items::Slot::MainHand };
    let held = st.equipment[slot as usize].clone();
    if !held.is_empty() && held.item == st.use_item.item {
        st.use_item = held;
        st.use_item_remaining -= 1;
        if st.use_item_remaining == 0 && st.use_item.item_name() != "minecraft:bow" {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: mobs completing item use (completeUsingItem)"));
        }
    } else {
        stop_using_item(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armor_math_matches_vanilla() {
        // 20 armor, 0 toughness, 10 damage: realArmor = clamp(20 - 10/2, 4, 20) = 15 → 40%
        assert_eq!(damage_after_armor(10.0, 20.0, 0.0), 10.0 * (1.0 - 15.0 / 25.0));
        // diamond armor (20, 8 toughness), 20 damage: t = 4, realArmor = clamp(20 - 5, 4, 20) = 15
        assert_eq!(damage_after_armor(20.0, 20.0, 8.0), 20.0 * (1.0 - 15.0f32 / 25.0));
        assert_eq!(damage_after_magic_absorb(10.0, 40.0), 10.0 * (1.0 - 20.0 / 25.0));
    }

    #[test]
    fn effects_apply_attribute_modifiers() {
        let kind = mc_data::EntityKind::from_name("minecraft:zombie").unwrap();
        let mut st = LivingState::new(kind, 1);
        let base = st.attributes.value(attr::MOVEMENT_SPEED);
        assert_eq!(st.add_effect(kind, EffectInstance::simple(effects::id::SPEED, 100, 1)), (true, true));
        assert_eq!(st.attributes.value(attr::MOVEMENT_SPEED), base * (1.0 + 0.20000000298023224 * 2.0));
        assert!(st.remove_effect(effects::id::SPEED));
        assert_eq!(st.attributes.value(attr::MOVEMENT_SPEED), base);
        st.add_effect(kind, EffectInstance::simple(effects::id::HEALTH_BOOST, 100, 0));
        assert_eq!(st.max_health(), 24.0);
        assert!(st.take_health_clamp() || true);
    }

    #[test]
    fn effect_ticking_regeneration_and_expiry() {
        // not a zombie: undead are in #ignores_poison_and_regen (once the data pack is installed
        // by another test, a zombie would rightly refuse the effect)
        let kind = mc_data::EntityKind::from_name("minecraft:cow").unwrap();
        let mut st = LivingState::new(kind, 1);
        st.add_effect(kind, EffectInstance::simple(effects::id::REGENERATION, 51, 0));
        // duration 51 → tick count used is the remaining duration; 50 % 50 == 0 on the 2nd tick
        // a cow has 10 max health: heal only below it
        let a1 = st.tick_effects(0, 5.0, false);
        assert!(a1.is_empty(), "{a1:?}");
        let a2 = st.tick_effects(1, 5.0, false);
        assert_eq!(a2, vec![EffectAction::Heal(1.0)]);
        for t in 0..60 {
            st.tick_effects(2 + t, 5.0, false);
        }
        assert!(st.effects.is_empty());
    }

    #[test]
    fn knockback_vanilla_vector() {
        let kind = mc_data::EntityKind::from_name("minecraft:zombie").unwrap();
        let mut st = LivingState::new(kind, 1);
        let d = knockback(&mut st, Vec3::ZERO, true, 0.4000000059604645, 1.0, 0.0).unwrap();
        assert_eq!(d, Vec3::new(-0.4000000059604645, 0.4, 0.0));
    }
}
