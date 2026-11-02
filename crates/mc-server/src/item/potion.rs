//! vanilla `PotionContents` (the `minecraft:potion_contents` component): potion + custom
//! effects in vanilla order, colours, potion tags, and the effects of the `minecraft:potion`
//! registry (`Potions`). Shared by drinking (`item::use_item`), thrown potions, area effect
//! clouds, tipped arrows and dispensers.
//!
//! OWNERSHIP: gameplay (items).

use mc_nbt::{Compound, List, Tag};

use crate::entity::effects::{self, EffectInstance};
use crate::item::ItemStack;

/// vanilla `PotionContents.BASE_POTION_COLOR`
pub const BASE_POTION_COLOR: i32 = -13083194;

/// vanilla `PotionContents` record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PotionContents {
    /// potion registry id (`minecraft:…`)
    pub potion: Option<String>,
    pub custom_color: Option<i32>,
    pub custom_effects: Vec<EffectInstance>,
    pub custom_name: Option<String>,
}

/// vanilla `ARGB.color(r, g, b)` (opaque)
fn argb(r: i32, g: i32, b: i32) -> i32 {
    (0xFF00_0000u32 as i32) | ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF)
}

impl PotionContents {
    /// vanilla `PotionContents.CODEC` (`withAlternative(FULL_CODEC, Potion.CODEC)`): a potion id
    /// string or the full record.
    pub fn from_tag(t: &Tag) -> PotionContents {
        match t {
            Tag::String(s) => PotionContents { potion: Some(mc_registry::qualified(s)), ..Default::default() },
            Tag::Compound(c) => {
                let potion = c.get("potion").and_then(|p| p.as_str()).map(mc_registry::qualified);
                let custom_color = c.get("custom_color").and_then(|v| v.as_i32());
                let custom_effects = match c.get("custom_effects") {
                    Some(Tag::List(l)) => l.as_compounds().iter().filter_map(EffectInstance::from_nbt).collect(),
                    _ => Vec::new(),
                };
                let custom_name = c.get("custom_name").and_then(|v| v.as_str()).map(str::to_owned);
                PotionContents { potion, custom_color, custom_effects, custom_name }
            }
            _ => PotionContents::default(),
        }
    }
    /// `stack.getOrDefault(POTION_CONTENTS, EMPTY)`
    pub fn of_stack(s: &ItemStack) -> PotionContents {
        s.component("minecraft:potion_contents").map(|t| PotionContents::from_tag(&t)).unwrap_or_default()
    }
    pub fn is_empty(&self) -> bool {
        *self == PotionContents::default()
    }
    /// vanilla `FULL_CODEC` encoding (what `Codec.withAlternative` writes)
    pub fn to_tag(&self) -> Tag {
        let mut c = Compound::new();
        if let Some(p) = &self.potion {
            c.insert("potion".into(), Tag::String(p.clone()));
        }
        if let Some(col) = self.custom_color {
            c.insert("custom_color".into(), Tag::Int(col));
        }
        if !self.custom_effects.is_empty() {
            let l: Vec<Tag> = self.custom_effects.iter().map(|e| Tag::Compound(e.to_nbt())).collect();
            c.insert("custom_effects".into(), Tag::List(List::from_tags(l)));
        }
        if let Some(n) = &self.custom_name {
            c.insert("custom_name".into(), Tag::String(n.clone()));
        }
        Tag::Compound(c)
    }
    /// The potion's own effects (vanilla `Potion.getEffects`).
    pub fn potion_effects(&self) -> Vec<EffectInstance> {
        self.potion.as_deref().map(registry_effects).unwrap_or_default()
    }
    /// vanilla `getAllEffects` (potion effects, then custom effects)
    pub fn all_effects(&self) -> Vec<EffectInstance> {
        let mut v = self.potion_effects();
        v.extend(self.custom_effects.iter().cloned());
        v
    }
    /// vanilla `forEachEffect(consumer, durationScale)` (`withScaledDuration` on each)
    pub fn scaled_effects(&self, scale: f32) -> Vec<EffectInstance> {
        self.all_effects().into_iter().map(|e| with_scaled_duration(e, scale)).collect()
    }
    /// vanilla `hasEffects`
    pub fn has_effects(&self) -> bool {
        if self.custom_effects.is_empty() { !self.potion_effects().is_empty() } else { true }
    }
    /// vanilla `isPotionWithoutCustomEffects`
    pub fn is_potion_without_custom_effects(&self) -> bool {
        self.potion.is_some() && self.custom_effects.is_empty()
    }
    /// vanilla `is(TagKey<Potion>)`
    pub fn is_tag(&self, tag: &str) -> bool {
        self.is_potion_without_custom_effects() && self.potion.as_deref().is_some_and(|p| potion_has_tag(p, tag))
    }
    /// vanilla `is(Holder<Potion>)`
    pub fn is_potion(&self, id: &str) -> bool {
        self.is_potion_without_custom_effects() && self.potion.as_deref() == Some(id)
    }
    /// vanilla `potion().get().value().hasInstantEffects()`
    pub fn potion_has_instant_effects(&self) -> bool {
        self.potion_effects().iter().any(|e| effects::is_instantaneous(e.effect))
    }
    /// vanilla `getColor()` (`getColorOr(BASE_POTION_COLOR)`)
    pub fn color(&self) -> i32 {
        self.color_or(BASE_POTION_COLOR)
    }
    /// vanilla `getColorOr`
    pub fn color_or(&self, default: i32) -> i32 {
        if let Some(c) = self.custom_color {
            return c;
        }
        color_optional(&self.all_effects()).unwrap_or(default)
    }
    /// vanilla `withEffectAdded`
    pub fn with_effect_added(&self, e: EffectInstance) -> PotionContents {
        let mut c = self.clone();
        c.custom_effects.push(e);
        c
    }
}

/// vanilla `PotionContents.getColorOptional`
pub fn color_optional(list: &[EffectInstance]) -> Option<i32> {
    let (mut r, mut g, mut b, mut total) = (0i32, 0i32, 0i32, 0i32);
    for e in list {
        if e.visible {
            let color = effects::def(e.effect).color;
            let amp = e.amplifier + 1;
            r = r.wrapping_add(amp.wrapping_mul((color >> 16) & 0xFF));
            g = g.wrapping_add(amp.wrapping_mul((color >> 8) & 0xFF));
            b = b.wrapping_add(amp.wrapping_mul(color & 0xFF));
            total = total.wrapping_add(amp);
        }
    }
    if total == 0 {
        return None;
    }
    Some(argb(r / total, g / total, b / total))
}

/// vanilla `MobEffectInstance.withScaledDuration` (`max(Mth.floor(duration × scale), 1)` unless
/// infinite or 0)
pub fn with_scaled_duration(mut e: EffectInstance, scale: f32) -> EffectInstance {
    if !e.is_infinite() && e.duration != 0 {
        e.duration = crate::physics::floor((e.duration as f32 * scale) as f64).max(1);
    }
    e.hidden = None;
    e
}

/// The effects of a `minecraft:potion` registry entry (vanilla `Potions`).
pub fn registry_effects(potion: &str) -> Vec<EffectInstance> {
    crate::item::use_item::potion_effects(potion)
        .iter()
        .filter_map(|(name, dur, amp)| {
            effects::id_of(&format!("minecraft:{name}")).map(|id| EffectInstance::new(id, *dur, *amp, false, true, true))
        })
        .collect()
}

/// `#minecraft:<tag>` membership of a potion (data-pack tags of `minecraft:potion`).
pub fn potion_has_tag(potion: &str, tag: &str) -> bool {
    let Some(d) = crate::data::installed() else { return false };
    let Some(tags) = d.registries.all_tags().get("minecraft:potion") else { return false };
    let Some(ids) = tags.get(&mc_registry::qualified(tag)) else { return false };
    let Some(id) = mc_data::registries::POTION.id_of(potion) else { return false };
    ids.contains(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_colors() {
        let c = PotionContents::from_tag(&Tag::String("minecraft:healing".into()));
        assert_eq!(c.potion.as_deref(), Some("minecraft:healing"));
        assert!(c.has_effects());
        assert!(c.potion_has_instant_effects());
        // instant_health color 16262179 = 0xF82423 → opaque
        assert_eq!(c.color(), argb(0xF8, 0x24, 0x23));
        let w = PotionContents::from_tag(&Tag::String("minecraft:water".into()));
        assert!(!w.has_effects());
        assert_eq!(w.color(), BASE_POTION_COLOR);
        // round trip of the full record
        let mut full = Compound::new();
        full.insert("potion".into(), Tag::String("minecraft:poison".into()));
        full.insert("custom_color".into(), Tag::Int(1234));
        let p = PotionContents::from_tag(&Tag::Compound(full));
        assert_eq!(p.color(), 1234);
        assert_eq!(PotionContents::from_tag(&p.to_tag()), p);
    }

    #[test]
    fn scaled_durations_floor_at_one() {
        let e = EffectInstance::simple(effects::id_of("minecraft:speed").unwrap(), 3, 0);
        assert_eq!(with_scaled_duration(e.clone(), 0.25).duration, 1);
        assert_eq!(with_scaled_duration(e.clone(), 1.0).duration, 3);
        let inf = EffectInstance::simple(effects::id_of("minecraft:speed").unwrap(), effects::INFINITE, 0);
        assert!(with_scaled_duration(inf, 0.5).is_infinite());
    }
}
