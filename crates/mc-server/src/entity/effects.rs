//! vanilla `MobEffect`s (`MobEffects` table: category, color, attribute templates, per-tick
//! behaviour) and `MobEffectInstance` (durations, hidden effects, `update`, NBT codec).
//!
//! The per-tick behaviours that need the world (poison/wither/regeneration/hunger/instant
//! effects) are applied by `living::tick_effects` through [`TickAction`]s, so this module stays
//! free of `Ctx`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, List, Tag};

use super::attributes::{AttributeMap, Modifier, Op, attr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Beneficial,
    Harmful,
    Neutral,
}

/// What a ticking effect does this tick (vanilla `applyEffectTick` overrides).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    /// RegenerationMobEffect (interval 50 >> amp)
    Regeneration,
    /// PoisonMobEffect (interval 25 >> amp)
    Poison,
    /// WitherMobEffect (interval 40 >> amp)
    Wither,
    /// HungerMobEffect (every tick, players only)
    Hunger,
    /// SaturationMobEffect (instantaneous)
    Saturation,
    /// HealOrHarmMobEffect(isHarm=false)
    InstantHealth,
    /// HealOrHarmMobEffect(isHarm=true)
    InstantDamage,
    /// AbsorptionMobEffect
    Absorption,
    /// Effects whose special behaviour mcrs does not implement (bad omen raids, weaving,
    /// oozing, infested, wind charged, raid/trial omen): they tick and expire like plain effects.
    Unimplemented,
}

pub struct EffectDef {
    pub name: &'static str,
    pub category: Category,
    pub color: i32,
    pub kind: Kind,
    /// (attribute, modifier id, amount, operation) — vanilla AttributeTemplate
    pub modifiers: &'static [(u8, &'static str, f64, Op)],
}

const fn e(name: &'static str, category: Category, color: i32, kind: Kind, modifiers: &'static [(u8, &'static str, f64, Op)]) -> EffectDef {
    EffectDef { name, category, color, kind, modifiers }
}

use Category::*;
use Kind::*;

/// vanilla MobEffects in registration (= protocol id) order.
pub static DEFS: [EffectDef; 40] = [
    e(
        "minecraft:speed",
        Beneficial,
        3402751,
        Plain,
        &[(attr::MOVEMENT_SPEED, "minecraft:effect.speed", 0.20000000298023224, Op::AddMultipliedTotal)],
    ),
    e(
        "minecraft:slowness",
        Harmful,
        9154528,
        Plain,
        &[(attr::MOVEMENT_SPEED, "minecraft:effect.slowness", -0.15000000596046448, Op::AddMultipliedTotal)],
    ),
    e(
        "minecraft:haste",
        Beneficial,
        14270531,
        Plain,
        &[(attr::ATTACK_SPEED, "minecraft:effect.haste", 0.10000000149011612, Op::AddMultipliedTotal)],
    ),
    e(
        "minecraft:mining_fatigue",
        Harmful,
        4866583,
        Plain,
        &[(attr::ATTACK_SPEED, "minecraft:effect.mining_fatigue", -0.10000000149011612, Op::AddMultipliedTotal)],
    ),
    e("minecraft:strength", Beneficial, 16762624, Plain, &[(attr::ATTACK_DAMAGE, "minecraft:effect.strength", 3.0, Op::AddValue)]),
    e("minecraft:instant_health", Beneficial, 16262179, InstantHealth, &[]),
    e("minecraft:instant_damage", Harmful, 11101546, InstantDamage, &[]),
    e("minecraft:jump_boost", Beneficial, 16646020, Plain, &[(attr::SAFE_FALL_DISTANCE, "minecraft:effect.jump_boost", 1.0, Op::AddValue)]),
    e("minecraft:nausea", Harmful, 5578058, Plain, &[]),
    e("minecraft:regeneration", Beneficial, 13458603, Regeneration, &[]),
    e("minecraft:resistance", Beneficial, 9520880, Plain, &[]),
    e("minecraft:fire_resistance", Beneficial, 16750848, Plain, &[]),
    e("minecraft:water_breathing", Beneficial, 10017472, Plain, &[]),
    e(
        "minecraft:invisibility",
        Beneficial,
        16185078,
        Plain,
        &[(attr::WAYPOINT_TRANSMIT_RANGE, "minecraft:effect.waypoint_transmit_range_hide", -1.0, Op::AddMultipliedTotal)],
    ),
    e("minecraft:blindness", Harmful, 2039587, Plain, &[]),
    e("minecraft:night_vision", Beneficial, 12779366, Plain, &[]),
    e("minecraft:hunger", Harmful, 5797459, Hunger, &[]),
    e("minecraft:weakness", Harmful, 4738376, Plain, &[(attr::ATTACK_DAMAGE, "minecraft:effect.weakness", -4.0, Op::AddValue)]),
    e("minecraft:poison", Harmful, 8889187, Poison, &[]),
    e("minecraft:wither", Harmful, 7561558, Wither, &[]),
    e("minecraft:health_boost", Beneficial, 16284963, Plain, &[(attr::MAX_HEALTH, "minecraft:effect.health_boost", 4.0, Op::AddValue)]),
    e("minecraft:absorption", Beneficial, 2445989, Absorption, &[(attr::MAX_ABSORPTION, "minecraft:effect.absorption", 4.0, Op::AddValue)]),
    e("minecraft:saturation", Beneficial, 16262179, Saturation, &[]),
    e("minecraft:glowing", Neutral, 9740385, Plain, &[]),
    e("minecraft:levitation", Harmful, 13565951, Plain, &[]),
    e("minecraft:luck", Beneficial, 5882118, Plain, &[(attr::LUCK, "minecraft:effect.luck", 1.0, Op::AddValue)]),
    e("minecraft:unluck", Harmful, 12624973, Plain, &[(attr::LUCK, "minecraft:effect.unluck", -1.0, Op::AddValue)]),
    e("minecraft:slow_falling", Beneficial, 15978425, Plain, &[]),
    e("minecraft:conduit_power", Beneficial, 1950417, Plain, &[]),
    e("minecraft:dolphins_grace", Beneficial, 8954814, Plain, &[]),
    e("minecraft:bad_omen", Neutral, 745784, Unimplemented, &[]),
    e("minecraft:hero_of_the_village", Beneficial, 4521796, Plain, &[]),
    e("minecraft:darkness", Harmful, 2696993, Plain, &[]),
    e("minecraft:trial_omen", Neutral, 1484454, Unimplemented, &[]),
    e("minecraft:raid_omen", Neutral, 14565464, Unimplemented, &[]),
    e("minecraft:wind_charged", Harmful, 12438015, Unimplemented, &[]),
    e("minecraft:weaving", Harmful, 7891290, Unimplemented, &[]),
    e("minecraft:oozing", Harmful, 10092451, Unimplemented, &[]),
    e("minecraft:infested", Harmful, 9214860, Unimplemented, &[]),
    e("minecraft:breath_of_the_nautilus", Beneficial, 65518, Plain, &[]),
];

/// Effect ids (protocol ids of `minecraft:mob_effect`).
pub mod id {
    pub const SPEED: u8 = 0;
    pub const SLOWNESS: u8 = 1;
    pub const HASTE: u8 = 2;
    pub const MINING_FATIGUE: u8 = 3;
    pub const STRENGTH: u8 = 4;
    pub const INSTANT_HEALTH: u8 = 5;
    pub const INSTANT_DAMAGE: u8 = 6;
    pub const JUMP_BOOST: u8 = 7;
    pub const NAUSEA: u8 = 8;
    pub const REGENERATION: u8 = 9;
    pub const RESISTANCE: u8 = 10;
    pub const FIRE_RESISTANCE: u8 = 11;
    pub const WATER_BREATHING: u8 = 12;
    pub const INVISIBILITY: u8 = 13;
    pub const BLINDNESS: u8 = 14;
    pub const NIGHT_VISION: u8 = 15;
    pub const HUNGER: u8 = 16;
    pub const WEAKNESS: u8 = 17;
    pub const POISON: u8 = 18;
    pub const WITHER: u8 = 19;
    pub const HEALTH_BOOST: u8 = 20;
    pub const ABSORPTION: u8 = 21;
    pub const SATURATION: u8 = 22;
    pub const GLOWING: u8 = 23;
    pub const LEVITATION: u8 = 24;
    pub const LUCK: u8 = 25;
    pub const UNLUCK: u8 = 26;
    pub const SLOW_FALLING: u8 = 27;
    pub const CONDUIT_POWER: u8 = 28;
    pub const DOLPHINS_GRACE: u8 = 29;
    pub const BAD_OMEN: u8 = 30;
    pub const HERO_OF_THE_VILLAGE: u8 = 31;
    pub const DARKNESS: u8 = 32;
    pub const TRIAL_OMEN: u8 = 33;
    pub const RAID_OMEN: u8 = 34;
    pub const WIND_CHARGED: u8 = 35;
    pub const WEAVING: u8 = 36;
    pub const OOZING: u8 = 37;
    pub const INFESTED: u8 = 38;
    pub const BREATH_OF_THE_NAUTILUS: u8 = 39;
}

pub fn id_of(name: &str) -> Option<u8> {
    let q = mc_registry::qualified(name);
    DEFS.iter().position(|d| d.name == q).map(|i| i as u8)
}

pub fn def(effect: u8) -> &'static EffectDef {
    &DEFS[effect as usize]
}

pub fn is_instantaneous(effect: u8) -> bool {
    matches!(def(effect).kind, Kind::Saturation | Kind::InstantHealth | Kind::InstantDamage)
}

/// vanilla MobEffect.shouldApplyEffectTickThisTick
pub fn should_apply_tick(effect: u8, tick_count: i32, amp: i32) -> bool {
    let interval = |base: i32| {
        let i = base >> amp.clamp(0, 31);
        i <= 0 || tick_count % i == 0
    };
    match def(effect).kind {
        Kind::Regeneration => interval(50),
        Kind::Poison => interval(25),
        Kind::Wither => interval(40),
        Kind::Hunger | Kind::Absorption => true,
        Kind::Saturation | Kind::InstantHealth | Kind::InstantDamage => tick_count >= 1,
        Kind::Plain | Kind::Unimplemented => false,
    }
}

/// vanilla MobEffect.addAttributeModifiers (remove + addPermanentModifier(template.create(amp)))
pub fn add_attribute_modifiers(effect: u8, attrs: &mut AttributeMap, amp: i32) {
    for &(a, mid, amount, op) in def(effect).modifiers {
        if attrs.instance_mut(a).is_some() {
            attrs.remove_modifier(a, mid);
            attrs.add_permanent(a, Modifier::new(mid, amount * (amp + 1) as f64, op));
        }
    }
}

/// vanilla MobEffect.removeAttributeModifiers
pub fn remove_attribute_modifiers(effect: u8, attrs: &mut AttributeMap) {
    for &(a, mid, _, _) in def(effect).modifiers {
        if attrs.instance_mut(a).is_some() {
            attrs.remove_modifier(a, mid);
        }
    }
}

/// vanilla MobEffectInstance.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectInstance {
    pub effect: u8,
    /// -1 = infinite
    pub duration: i32,
    pub amplifier: i32,
    pub ambient: bool,
    pub visible: bool,
    pub show_icon: bool,
    pub hidden: Option<Box<EffectInstance>>,
}

pub const INFINITE: i32 = -1;

impl EffectInstance {
    /// vanilla `new MobEffectInstance(effect, duration, amplifier, ambient, visible, showIcon)`
    pub fn new(effect: u8, duration: i32, amplifier: i32, ambient: bool, visible: bool, show_icon: bool) -> EffectInstance {
        EffectInstance { effect, duration, amplifier: amplifier.clamp(0, 255), ambient, visible, show_icon, hidden: None }
    }
    pub fn simple(effect: u8, duration: i32, amplifier: i32) -> EffectInstance {
        Self::new(effect, duration, amplifier, false, true, true)
    }
    pub fn is_infinite(&self) -> bool {
        self.duration == INFINITE
    }
    /// copy constructor (details only, no hidden effect)
    fn copy_details(&self) -> EffectInstance {
        EffectInstance { hidden: None, ..self.clone() }
    }
    fn set_details_from(&mut self, o: &EffectInstance) {
        self.duration = o.duration;
        self.amplifier = o.amplifier;
        self.ambient = o.ambient;
        self.visible = o.visible;
        self.show_icon = o.show_icon;
    }
    fn is_shorter_duration_than(&self, o: &EffectInstance) -> bool {
        !self.is_infinite() && (self.duration < o.duration || o.is_infinite())
    }
    pub fn ends_within(&self, ticks: i32) -> bool {
        !self.is_infinite() && self.duration <= ticks
    }
    /// vanilla MobEffectInstance.update(takeOver)
    pub fn update(&mut self, take: &EffectInstance) -> bool {
        let mut changed = false;
        if take.amplifier > self.amplifier {
            if take.is_shorter_duration_than(self) {
                let prev_hidden = self.hidden.take();
                let mut h = self.copy_details();
                h.hidden = prev_hidden;
                self.hidden = Some(Box::new(h));
            }
            self.amplifier = take.amplifier;
            self.duration = take.duration;
            changed = true;
        } else if self.is_shorter_duration_than(take) {
            if take.amplifier == self.amplifier {
                self.duration = take.duration;
                changed = true;
            } else if self.hidden.is_none() {
                self.hidden = Some(Box::new(take.copy_details()));
            } else if let Some(h) = self.hidden.as_mut() {
                h.update(take);
            }
        }
        if (!take.ambient && self.ambient) || changed {
            self.ambient = take.ambient;
            changed = true;
        }
        if take.visible != self.visible {
            self.visible = take.visible;
            changed = true;
        }
        if take.show_icon != self.show_icon {
            self.show_icon = take.show_icon;
            changed = true;
        }
        changed
    }
    pub fn has_remaining_duration(&self) -> bool {
        self.is_infinite() || self.duration > 0
    }
    /// vanilla tickDownDuration
    pub fn tick_down(&mut self) {
        if let Some(h) = self.hidden.as_mut() {
            h.tick_down();
        }
        if !(self.is_infinite() || self.duration == 0) {
            self.duration -= 1;
        }
    }
    /// vanilla downgradeToHiddenEffect
    pub fn downgrade_to_hidden(&mut self) -> bool {
        if self.duration == 0
            && let Some(h) = self.hidden.take()
        {
            self.set_details_from(&h);
            self.hidden = h.hidden;
            return true;
        }
        false
    }
    /// vanilla MobEffectInstance.CODEC (Details: amplifier/duration/ambient/show_particles/
    /// show_icon/hidden_effect; defaults omitted like `optionalFieldOf`).
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(def(self.effect).name.into()));
        self.details_nbt(&mut c);
        c
    }
    fn details_nbt(&self, c: &mut Compound) {
        if self.amplifier != 0 {
            c.insert("amplifier".into(), Tag::Byte(self.amplifier as u8 as i8));
        }
        if self.duration != 0 {
            c.insert("duration".into(), Tag::Int(self.duration));
        }
        if self.ambient {
            c.insert("ambient".into(), Tag::Byte(1));
        }
        if !self.visible {
            c.insert("show_particles".into(), Tag::Byte(0));
        }
        // vanilla: show_icon is always written (`Optional.of(showIcon)`)
        c.insert("show_icon".into(), Tag::Byte(self.show_icon as i8));
        if let Some(h) = &self.hidden {
            let mut hc = Compound::new();
            h.details_nbt(&mut hc);
            c.insert("hidden_effect".into(), Tag::Compound(hc));
        }
    }
    pub fn from_nbt(c: &Compound) -> Option<EffectInstance> {
        let effect = id_of(c.get("id")?.as_str()?)?;
        Some(Self::details_from_nbt(effect, c, 0))
    }
    fn details_from_nbt(effect: u8, c: &Compound, depth: u32) -> EffectInstance {
        let amplifier = c.get("amplifier").and_then(|v| v.as_i32()).map(|v| v & 0xFF).unwrap_or(0);
        let duration = c.get("duration").and_then(|v| v.as_i32()).unwrap_or(0);
        let ambient = c.get("ambient").and_then(|v| v.as_bool()).unwrap_or(false);
        let visible = c.get("show_particles").and_then(|v| v.as_bool()).unwrap_or(true);
        let show_icon = c.get("show_icon").and_then(|v| v.as_bool()).unwrap_or(visible);
        let mut inst = EffectInstance::new(effect, duration, amplifier, ambient, visible, show_icon);
        if depth < 16
            && let Some(Tag::Compound(h)) = c.get("hidden_effect")
        {
            inst.hidden = Some(Box::new(Self::details_from_nbt(effect, h, depth + 1)));
        }
        inst
    }
    /// vanilla ClientboundUpdateMobEffectPacket flags
    pub fn packet_flags(&self, blend: bool) -> i8 {
        let mut f = 0i8;
        if self.ambient {
            f |= 1;
        }
        if self.visible {
            f |= 2;
        }
        if self.show_icon {
            f |= 4;
        }
        if blend {
            f |= 8;
        }
        f
    }
}

/// The active effects of a living entity (vanilla `activeEffects`; iteration order is mcrs's
/// insertion order — vanilla's HashMap order depends on identity hashes and is unspecified).
#[derive(Clone, Debug, Default)]
pub struct Effects {
    pub list: Vec<EffectInstance>,
    /// vanilla effectsDirty (particles/invisibility/glowing refresh)
    pub dirty: bool,
}

impl Effects {
    pub fn get(&self, effect: u8) -> Option<&EffectInstance> {
        self.list.iter().find(|e| e.effect == effect)
    }
    pub fn get_mut(&mut self, effect: u8) -> Option<&mut EffectInstance> {
        self.list.iter_mut().find(|e| e.effect == effect)
    }
    pub fn has(&self, effect: u8) -> bool {
        self.get(effect).is_some()
    }
    pub fn amplifier(&self, effect: u8) -> Option<i32> {
        self.get(effect).map(|e| e.amplifier)
    }
    pub fn remove(&mut self, effect: u8) -> Option<EffectInstance> {
        let i = self.list.iter().position(|e| e.effect == effect)?;
        Some(self.list.remove(i))
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn save(&self) -> Option<Tag> {
        if self.list.is_empty() {
            return None;
        }
        Some(Tag::List(List::Compound(self.list.iter().map(EffectInstance::to_nbt).collect())))
    }
    pub fn load(t: &Tag) -> Effects {
        let mut out = Effects { list: Vec::new(), dirty: true };
        if let Tag::List(List::Compound(l)) = t {
            for c in l.iter().take(256) {
                if let Some(e) = EffectInstance::from_nbt(c) {
                    // vanilla activeEffects.put: a later entry of the same effect replaces it
                    out.remove(e.effect);
                    out.list.push(e);
                }
            }
        }
        out
    }
    /// vanilla LivingEntity.areAllEffectsAmbient
    pub fn all_ambient(&self) -> bool {
        self.list.iter().all(|e| !e.visible || e.ambient)
    }
}

/// vanilla MobEffectUtil.hasWaterBreathing
pub fn has_water_breathing(e: &Effects) -> bool {
    e.has(id::WATER_BREATHING) || e.has(id::CONDUIT_POWER) || e.has(id::BREATH_OF_THE_NAUTILUS)
}

/// vanilla MobEffectUtil.shouldEffectsRefillAirsupply
pub fn should_effects_refill_air(e: &Effects) -> bool {
    !e.has(id::BREATH_OF_THE_NAUTILUS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defs_follow_the_registry() {
        assert_eq!(mc_data::registries::MOB_EFFECT.len(), DEFS.len());
        for (i, d) in DEFS.iter().enumerate() {
            assert_eq!(mc_data::registries::MOB_EFFECT.name_of(i as u32), Some(d.name), "{i}");
        }
    }

    #[test]
    fn update_and_hidden_effects() {
        // speed II for 100 ticks over speed I for 1000: speed I is kept as hidden
        let mut cur = EffectInstance::simple(id::SPEED, 1000, 0);
        assert!(cur.update(&EffectInstance::simple(id::SPEED, 100, 1)));
        assert_eq!((cur.amplifier, cur.duration), (1, 100));
        let h = cur.hidden.as_ref().unwrap();
        assert_eq!((h.amplifier, h.duration), (0, 1000));
        for _ in 0..100 {
            cur.tick_down();
        }
        assert!(cur.downgrade_to_hidden());
        assert_eq!((cur.amplifier, cur.duration), (0, 900));
        // same amplifier, longer duration replaces the duration
        assert!(cur.update(&EffectInstance::simple(id::SPEED, 2000, 0)));
        assert_eq!(cur.duration, 2000);
        // weaker and shorter: no change
        assert!(!cur.update(&EffectInstance::simple(id::SPEED, 10, 0)));
    }

    #[test]
    fn tick_intervals() {
        assert!(should_apply_tick(id::REGENERATION, 50, 0));
        assert!(!should_apply_tick(id::REGENERATION, 49, 0));
        assert!(should_apply_tick(id::POISON, 12, 1));
        // 50 >> 6 = 0 → every tick
        assert!(should_apply_tick(id::REGENERATION, 7, 6));
        assert!(!should_apply_tick(id::SPEED, 20, 0));
        assert!(should_apply_tick(id::INSTANT_HEALTH, 1, 0));
    }

    #[test]
    fn nbt_round_trip() {
        let mut e = EffectInstance::new(id::POISON, 200, 2, true, false, true);
        e.hidden = Some(Box::new(EffectInstance::simple(id::POISON, 400, 0)));
        let back = EffectInstance::from_nbt(&e.to_nbt()).unwrap();
        assert_eq!(back, e);
        let c = EffectInstance::simple(id::SPEED, 0, 0).to_nbt();
        assert_eq!(c.len(), 2, "defaults are omitted, show_icon is always written: {c:?}");
    }
}
