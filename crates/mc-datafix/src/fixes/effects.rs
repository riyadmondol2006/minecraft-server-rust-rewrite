//! vanilla: MobEffectIdFix (3568)

use super::util::*;
use crate::engine::Fix;
use crate::types::TypeRef as R;
use crate::value::{Map, Value};

const IDS: [&str; 33] = [
    "minecraft:speed",
    "minecraft:slowness",
    "minecraft:haste",
    "minecraft:mining_fatigue",
    "minecraft:strength",
    "minecraft:instant_health",
    "minecraft:instant_damage",
    "minecraft:jump_boost",
    "minecraft:nausea",
    "minecraft:regeneration",
    "minecraft:resistance",
    "minecraft:fire_resistance",
    "minecraft:water_breathing",
    "minecraft:invisibility",
    "minecraft:blindness",
    "minecraft:night_vision",
    "minecraft:hunger",
    "minecraft:weakness",
    "minecraft:poison",
    "minecraft:wither",
    "minecraft:health_boost",
    "minecraft:absorption",
    "minecraft:saturation",
    "minecraft:glowing",
    "minecraft:levitation",
    "minecraft:luck",
    "minecraft:unluck",
    "minecraft:slow_falling",
    "minecraft:conduit_power",
    "minecraft:dolphins_grace",
    "minecraft:bad_omen",
    "minecraft:hero_of_the_village",
    "minecraft:darkness",
];
const CARRIERS: [&str; 4] = ["minecraft:potion", "minecraft:splash_potion", "minecraft:lingering_potion", "minecraft:tipped_arrow"];

fn convert_id(v: Option<&Value>) -> Option<Value> {
    let n = v?.as_number()?.int_value();
    (1..=33).contains(&n).then(|| Value::str(IDS[(n - 1) as usize]))
}

/// `Dynamic.replaceField(old, new, value)`: remove `old`, set `new` if present.
fn replace_field(v: &mut Value, old: &str, new: &str, value: Option<Value>) {
    v.remove(old);
    if let Some(x) = value {
        v.set(new, x);
    }
}

fn update_id_field(v: &mut Value, old: &str, new: &str) {
    let id = convert_id(v.get(old));
    replace_field(v, old, new, id);
}

fn update_instance(mut v: Value) -> Value {
    update_id_field(&mut v, "Id", "id");
    v.rename_field("Ambient", "ambient");
    v.rename_field("Amplifier", "amplifier");
    v.rename_field("Duration", "duration");
    v.rename_field("ShowParticles", "show_particles");
    v.rename_field("ShowIcon", "show_icon");
    let hidden = v.get("HiddenEffect").cloned().map(update_instance);
    replace_field(&mut v, "HiddenEffect", "hidden_effect", hidden);
    v
}

fn update_instance_list(v: &mut Value, old: &str, new: &str) {
    let list = v.get(old).and_then(Value::stream).map(|l| Value::List(l.into_iter().map(update_instance).collect()));
    replace_field(v, old, new, list);
}

fn stew_entry(input: &Value, output: &mut Value) {
    let id = convert_id(input.get("EffectId"));
    replace_field(output, "EffectId", "id", id);
    let d = input.get("EffectDuration").cloned();
    replace_field(output, "EffectDuration", "duration", d);
}

pub fn mob_effect_id_fix(key: u32) -> Fix {
    fix(
        key,
        "MobEffectIdFix",
        vec![
            on_named(R::BlockEntity, "minecraft:beacon", |v, _| {
                update_id_field(v, "Primary", "primary_effect");
                update_id_field(v, "Secondary", "secondary_effect");
                Ok(())
            }),
            on(R::Entity, |v, _| {
                match crate::engine::choice_key(v).as_deref() {
                    Some("minecraft:mooshroom") => {
                        let mut entry = Value::Compound(Map::new());
                        let snapshot = v.clone();
                        stew_entry(&snapshot, &mut entry);
                        if !matches!(&entry, Value::Compound(m) if m.is_empty()) {
                            v.set("stew_effects", Value::List(vec![entry]));
                        }
                        v.remove("EffectId");
                        v.remove("EffectDuration");
                    }
                    Some("minecraft:arrow") => update_instance_list(v, "CustomPotionEffects", "custom_potion_effects"),
                    Some("minecraft:area_effect_cloud") => update_instance_list(v, "Effects", "effects"),
                    _ => {}
                }
                update_instance_list(v, "ActiveEffects", "active_effects");
                Ok(())
            }),
            on(R::Player, |v, _| {
                update_instance_list(v, "ActiveEffects", "active_effects");
                Ok(())
            }),
            on(R::ItemStack, |v, _| {
                let Some(id) = v.get_str("id").map(str::to_owned) else { return Ok(()) };
                let Some(tag) = v.get_mut("tag") else { return Ok(()) };
                if id == "minecraft:suspicious_stew" {
                    let list = tag.get("Effects").and_then(Value::stream).map(|l| {
                        Value::List(
                            l.into_iter()
                                .map(|e| {
                                    let mut o = e.clone();
                                    stew_entry(&e, &mut o);
                                    o
                                })
                                .collect(),
                        )
                    });
                    replace_field(tag, "Effects", "effects", list);
                } else if CARRIERS.contains(&id.as_str()) {
                    update_instance_list(tag, "CustomPotionEffects", "custom_potion_effects");
                }
                Ok(())
            }),
        ],
    )
}
