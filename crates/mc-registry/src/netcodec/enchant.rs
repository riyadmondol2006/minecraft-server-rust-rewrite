//! `Enchantment.DIRECT_CODEC` and the effect-component machinery (26.3).
//!
//! Supported predicates are the ones the vanilla enchantments use (entity: entity_type, flags,
//! location, vehicle, movement, movement_affected_by, stepping_on, periodic_tick, distance,
//! player level/food/gamemode; damage source; item items/count; location). Other predicate
//! parts and loot conditions fail with an explicit `unsupported:` error.
use super::*;
use serde_json::json;

fn sound_event() -> C {
    holder_or(C::Rec(vec![req("sound_id", C::Id), opt("range", C::Float)]))
}

const TARGETS: &[&str] = &["attacker", "damaging_entity", "victim"];
const SLOTS: &[&str] = &["any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body", "saddle"];

/// `LevelBasedValue.CODEC`
pub(super) fn level_based_value() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:linear" => vec![req("base", C::Float), req("per_level_above_first", C::Float)],
            "minecraft:lookup" => vec![req("values", list(C::Float)), req("fallback", C::Lazy(level_based_value))],
            "minecraft:clamped" => vec![req("value", C::Lazy(level_based_value)), req("min", C::Float), req("max", C::Float)],
            "minecraft:fraction" => vec![req("numerator", C::Lazy(level_based_value)), req("denominator", C::Lazy(level_based_value))],
            "minecraft:levels_squared" => vec![req("added", C::Float)],
            "minecraft:exponent" => vec![req("base", C::Lazy(level_based_value)), req("power", C::Lazy(level_based_value))],
            _ => return None,
        }))
    }
    C::Custom(|v| match v {
        Value::Number(_) => Ok(Tag::Float(num(v)? as f32)),
        Value::Object(o)
            if o.get("type").and_then(Value::as_str).map(normalize_id).transpose()?.as_deref() == Some("minecraft:constant") =>
        {
            Ok(Tag::Float(num(o.get("value").ok_or_else(|| Error("missing value".into()))?)? as f32))
        }
        _ => encode(&C::Dispatch("type", variant), v),
    })
}
fn lbv() -> C {
    C::Lazy(level_based_value)
}

fn all_of(of: fn() -> C) -> Vec<F> {
    vec![req("effects", list(C::Lazy(of)))]
}

fn value_effect() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:add" | "minecraft:set" => vec![req("value", lbv())],
            "minecraft:multiply" => vec![req("factor", lbv())],
            "minecraft:remove_binomial" => vec![req("chance", lbv())],
            "minecraft:exponential" => vec![req("base", lbv()), req("exponent", lbv())],
            "minecraft:all_of" => all_of(value_effect),
            _ => return None,
        }))
    }
    C::Dispatch("type", variant)
}

fn vec3() -> C {
    C::Custom(|v| match v {
        Value::Array(a) if a.len() == 3 => Ok(Tag::List(mc_nbt::List::Double(a.iter().map(num).collect::<Result<Vec<_>>>()?))),
        _ => err("expected 3 doubles"),
    })
}

fn zero_vec3i() -> Value {
    json!([0, 0, 0])
}
fn vec3i_c() -> C {
    C::Custom(|v| match v {
        Value::Array(a) if a.len() == 3 => Ok(Tag::IntArray(a.iter().map(to_i32).collect::<Result<Vec<_>>>()?)),
        _ => err("expected int[3]"),
    })
}

fn entity_effect() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:all_of" => all_of(entity_effect),
            "minecraft:apply_mob_effect" => vec![
                req("to_apply", C::HolderSet),
                req("min_duration", lbv()),
                req("max_duration", lbv()),
                req("min_amplifier", lbv()),
                req("max_amplifier", lbv()),
            ],
            "minecraft:change_item_damage" => vec![req("amount", lbv())],
            "minecraft:damage_entity" => vec![req("min_damage", lbv()), req("max_damage", lbv()), req("damage_type", holder())],
            "minecraft:explode" => vec![
                def("attribute_to_user", C::Bool, json!(false)),
                opt("damage_type", holder()),
                opt("knockback_multiplier", lbv()),
                opt("immune_blocks", C::HolderSet),
                def("offset", vec3(), json!([0.0, 0.0, 0.0])),
                req("radius", lbv()),
                def("create_fire", C::Bool, json!(false)),
                req("block_interaction", C::Enum(&["none", "block", "mob", "tnt", "trigger"])),
                req("small_particle", C::Custom(super::attributes::particle_value)),
                req("large_particle", C::Custom(super::attributes::particle_value)),
                def(
                    "block_particles",
                    list(C::Rec(vec![
                        req("particle", C::Custom(super::attributes::particle_value)),
                        def("scaling", C::Float, json!(1.0)),
                        def("speed", C::Float, json!(1.0)),
                        req("weight", C::IntRange(0, i32::MAX)),
                    ])),
                    json!([]),
                ),
                req("sound", sound_event()),
            ],
            "minecraft:ignite" => vec![req("duration", lbv())],
            "minecraft:apply_impulse" => vec![req("direction", vec3()), req("coordinate_scale", vec3()), req("magnitude", lbv())],
            "minecraft:apply_exhaustion" => vec![req("amount", lbv())],
            "minecraft:play_sound" => vec![
                req("sound", compact(sound_event())),
                req("volume", C::Custom(|v| float_provider_range(v, 1.0e-5, 10.0))),
                req("pitch", C::Custom(|v| float_provider_range(v, 1.0e-5, 2.0))),
            ],
            "minecraft:replace_block" => vec![
                def("offset", vec3i_c(), zero_vec3i()),
                opt("predicate", C::Lazy(super::defs::block_predicate_codec)),
                req("block_state", C::Lazy(super::defs::provider_holder_codec)),
                opt("trigger_game_event", holder()),
            ],
            "minecraft:replace_disk" => vec![
                req("radius", lbv()),
                req("height", lbv()),
                def("offset", vec3i_c(), zero_vec3i()),
                opt("predicate", C::Lazy(super::defs::block_predicate_codec)),
                req("block_state", C::Lazy(super::defs::provider_holder_codec)),
                opt("trigger_game_event", holder()),
            ],
            "minecraft:run_function" => vec![req("function", C::Id)],
            "minecraft:set_block_properties" => vec![
                req("properties", C::Map(Box::new(C::Str))),
                def("offset", vec3i_c(), zero_vec3i()),
                opt("trigger_game_event", holder()),
            ],
            "minecraft:spawn_particles" => vec![
                req("particle", C::Custom(super::attributes::particle_value)),
                req("horizontal_position", position_source()),
                req("vertical_position", position_source()),
                req("horizontal_velocity", velocity_source()),
                req("vertical_velocity", velocity_source()),
                def("speed", C::Lazy(super::defs::float_provider_codec), json!(0.0)),
            ],
            "minecraft:summon_entity" => vec![req("entity", C::HolderSet), def("join_team", C::Bool, json!(false))],
            _ => return None,
        }))
    }
    C::Dispatch("type", variant)
}

fn float_provider_range(v: &Value, lo: f32, hi: f32) -> Result<Tag> {
    let t = encode(&super::defs::float_provider_codec(), v)?;
    let _ = (lo, hi); // range validation happens at decode time in vanilla
    Ok(t)
}

fn position_source() -> C {
    C::Rec(vec![
        req("type", C::Enum(&["entity_position", "in_bounding_box"])),
        def("offset", C::Float, json!(0.0)),
        def("scale", C::FloatMin { min: 0.0, inclusive: false }, json!(1.0)),
    ])
}
fn velocity_source() -> C {
    C::Rec(vec![def("movement_scale", C::Float, json!(0.0)), def("base", C::Lazy(super::defs::float_provider_codec), json!(0.0))])
}

fn location_effect() -> C {
    fn variant(ty: &str) -> Option<C> {
        if ty == "minecraft:attribute" {
            return Some(C::Rec(attribute_effect_fields()));
        }
        if ty == "minecraft:all_of" {
            return Some(C::Rec(all_of(location_effect)));
        }
        entity_effect_variant_fields(ty)
    }
    C::Dispatch("type", variant)
}
fn entity_effect_variant_fields(ty: &str) -> Option<C> {
    // all entity effects are valid location-based effects (EnchantmentLocationBasedEffect)
    match entity_effect() {
        C::Dispatch(_, f) => f(ty),
        _ => None,
    }
}

fn attribute_effect_fields() -> Vec<F> {
    vec![
        req("id", C::Id),
        req("attribute", C::Id),
        req("amount", lbv()),
        req("operation", C::Enum(&["add_value", "add_multiplied_base", "add_multiplied_total"])),
    ]
}

// ---- predicates ----

/// `MinMaxBounds.Ints.CODEC`
fn ints() -> C {
    C::Custom(|v| bounds_value(v, false))
}
/// `MinMaxBounds.Doubles.CODEC`
fn doubles() -> C {
    C::Custom(|v| bounds_value(v, true))
}
fn bounds_value(v: &Value, double: bool) -> Result<Tag> {
    let n = |x: &Value| -> Result<Tag> { if double { Ok(Tag::Double(num(x)?)) } else { Ok(Tag::Int(to_i32(x)?)) } };
    match v {
        Value::Number(_) => n(v),
        Value::Object(o) => {
            let min = o.get("min").filter(|x| !x.is_null());
            let max = o.get("max").filter(|x| !x.is_null());
            // asPoint(): equal bounds collapse to the bare number
            if let (Some(a), Some(b)) = (min, max)
                && n(a)? == n(b)?
            {
                return n(a);
            }
            let mut c = Compound::new();
            if let Some(a) = min {
                c.insert("min".into(), n(a)?);
            }
            if let Some(b) = max {
                c.insert("max".into(), n(b)?);
            }
            Ok(Tag::Compound(c))
        }
        _ => err("invalid bounds"),
    }
}

fn location_predicate() -> C {
    C::Rec(vec![
        opt("position", C::Rec(vec![def("x", doubles(), json!({})), def("y", doubles(), json!({})), def("z", doubles(), json!({}))])),
        opt("biomes", C::HolderSet),
        opt("structures", C::HolderSet),
        opt("dimension", C::Id),
        opt("smokey", C::Bool),
        opt("light", C::Rec(vec![def("light", ints(), json!({}))])),
        opt("block", block_predicate_adv()),
        opt("fluid", C::Rec(vec![opt("fluids", C::HolderSet), opt("state", state_properties())])),
        opt("can_see_sky", C::Bool),
    ])
}
fn state_properties() -> C {
    C::Map(Box::new(C::Custom(|v| match v {
        Value::String(s) => Ok(Tag::String(s.clone())),
        Value::Object(_) => encode(&C::Rec(vec![opt("min", C::Str), opt("max", C::Str)]), v),
        _ => err("invalid property matcher"),
    })))
}
fn block_predicate_adv() -> C {
    C::Rec(vec![opt("blocks", C::HolderSet), opt("state", state_properties())])
}

fn entity_predicate() -> C {
    C::Custom(|v| {
        let o = v.as_object().ok_or_else(|| Error("entity predicate must be an object".into()))?;
        let mut out = Compound::new();
        for (k, e) in o {
            let id = normalize_id(k)?;
            let tag = match id.as_str() {
                "minecraft:entity_type" => encode(&C::HolderSet, e)?,
                "minecraft:flags" => encode(
                    &C::Rec(
                        [
                            "is_on_ground",
                            "is_on_fire",
                            "is_sneaking",
                            "is_sprinting",
                            "is_swimming",
                            "is_flying",
                            "is_baby",
                            "is_in_water",
                            "is_fall_flying",
                        ]
                        .iter()
                        .map(|n| opt(n, C::Bool))
                        .collect(),
                    ),
                    e,
                )?,
                "minecraft:location" | "minecraft:movement_affected_by" | "minecraft:stepping_on" => encode(&location_predicate(), e)?,
                "minecraft:vehicle" | "minecraft:passenger" | "minecraft:targeted_entity" => encode(&C::Lazy(entity_predicate), e)?,
                "minecraft:movement" => encode(
                    &C::Rec(
                        ["x", "y", "z", "speed", "horizontal_speed", "vertical_speed", "fall_distance"]
                            .iter()
                            .map(|n| def(n, doubles(), json!({})))
                            .collect(),
                    ),
                    e,
                )?,
                "minecraft:periodic_tick" => encode(&C::IntRange(1, i32::MAX), e)?,
                "minecraft:distance" => {
                    encode(&C::Rec(["x", "y", "z", "horizontal", "absolute"].iter().map(|n| def(n, doubles(), json!({}))).collect()), e)?
                }
                "minecraft:type_specific/player" => {
                    if ["stats", "recipes", "advancements", "looking_at", "input"].iter().any(|k| e.get(k).is_some()) {
                        return err("unsupported: player predicate stats/recipes/advancements/looking_at/input");
                    }
                    encode(
                        &C::Rec(vec![
                            def("level", ints(), json!({})),
                            def("food", C::Rec(vec![def("level", ints(), json!({})), def("saturation", doubles(), json!({}))]), json!({})),
                            def("gamemode", list(C::Enum(&["survival", "creative", "adventure", "spectator"])), json!([])),
                        ]),
                        e,
                    )?
                }
                other => return err(format!("unsupported: entity predicate part {other}")),
            };
            out.insert(id, tag);
        }
        Ok(Tag::Compound(out))
    })
}

fn damage_source_predicate() -> C {
    C::Rec(vec![
        def("tags", list(C::Rec(vec![req("id", C::HolderSet), req("expected", C::Bool)])), json!([])),
        opt("direct_entity", C::Lazy(entity_predicate)),
        opt("source_entity", C::Lazy(entity_predicate)),
        opt("is_direct", C::Bool),
    ])
}

fn item_predicate() -> C {
    C::Custom(|v| {
        if v.get("components").is_some() || v.get("predicates").is_some() {
            return err("unsupported: item predicate component matchers");
        }
        encode(&C::Rec(vec![opt("items", C::HolderSet), def("count", ints(), json!({}))]), v)
    })
}

fn context_float() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:enchantment_level" => vec![req("amount", lbv())],
            _ => return None,
        }))
    }
    C::Custom(|v| match v {
        Value::Number(_) => Ok(Tag::Float(num(v)? as f32)),
        Value::String(s) => Ok(Tag::String(normalize_id(s)?)), // registered provider reference
        _ => {
            if v.get("type").and_then(Value::as_str).map(normalize_id).transpose()?.as_deref() == Some("minecraft:constant") {
                return Ok(Tag::Float(num(v.get("value").ok_or_else(|| Error("value".into()))?)? as f32));
            }
            encode(&C::Dispatch("type", variant), v)
        }
    })
}

/// `LootItemCondition.CODEC` (holder of predicate): id or a direct `{type, ...}` condition.
fn condition() -> C {
    fn variant(ty: &str) -> Option<C> {
        let terms = || req("terms", compact_conditions());
        Some(C::Rec(match ty {
            "minecraft:all_of" | "minecraft:any_of" => vec![terms()],
            "minecraft:inverted" => vec![req("term", condition())],
            "minecraft:entity_properties" => vec![
                opt("predicate", entity_predicate()),
                req("entity", C::Enum(&["this", "attacker", "direct_attacker", "attacking_player", "target_entity", "interacting_entity"])),
            ],
            "minecraft:damage_source_properties" => vec![opt("predicate", damage_source_predicate())],
            "minecraft:match_tool" => vec![opt("predicate", item_predicate())],
            "minecraft:random_chance" => vec![req("chance", context_float())],
            "minecraft:weather_check" => vec![opt("raining", C::Bool), opt("thundering", C::Bool)],
            "minecraft:location_check" => vec![
                opt("predicate", location_predicate()),
                def("offsetX", C::Int, json!(0)),
                def("offsetY", C::Int, json!(0)),
                def("offsetZ", C::Int, json!(0)),
            ],
            "minecraft:enchantment_active_check" => vec![req("active", C::Bool)],
            "minecraft:killed_by_player" => vec![],
            _ => return None,
        }))
    }
    holder_or(C::Dispatch("type", variant))
}
/// `HolderSet<LootItemCondition>` with direct elements: compact list.
fn compact_conditions() -> C {
    C::Custom(|v| match v {
        Value::Array(a) if a.len() == 1 => encode(&condition(), &a[0]),
        Value::Array(a) => Ok(list_tag(a.iter().map(|e| encode(&condition(), e)).collect::<Result<Vec<_>>>()?)),
        other => encode(&condition(), other),
    })
}

fn conditional(effect: C) -> C {
    C::Rec(vec![req("effect", effect), opt("requirements", condition())])
}
fn targeted(effect: C) -> C {
    C::Rec(vec![
        req("enchanted", C::Enum(TARGETS)),
        req("affected", C::Enum(TARGETS)),
        req("effect", effect),
        opt("requirements", condition()),
    ])
}

/// `EnchantmentEffectComponents.CODEC`: component id -> value.
fn effects() -> C {
    fn component(name: &str) -> Option<C> {
        let cv = || list(conditional(value_effect()));
        let ce = || list(conditional(entity_effect()));
        Some(match name {
            "damage_protection"
            | "damage"
            | "smash_damage_per_fallen_block"
            | "knockback"
            | "armor_effectiveness"
            | "item_damage"
            | "ammo_use"
            | "projectile_piercing"
            | "projectile_spread"
            | "projectile_count"
            | "trident_return_acceleration"
            | "fishing_time_reduction"
            | "fishing_luck_bonus"
            | "block_experience"
            | "mob_experience"
            | "repair_with_xp" => cv(),
            "damage_immunity" => list(conditional(C::Rec(vec![]))),
            "post_attack" => list(targeted(entity_effect())),
            "post_piercing_attack" | "hit_block" | "tick" | "projectile_spawned" => ce(),
            "equipment_drops" => list(C::Rec(vec![
                req("enchanted", C::Enum(&["attacker", "damaging_entity"])),
                req("effect", value_effect()),
                opt("requirements", condition()),
            ])),
            "location_changed" => list(conditional(location_effect())),
            "attributes" => list(C::Rec(attribute_effect_fields())),
            "crossbow_charge_time" | "trident_spin_attack_strength" => value_effect(),
            "crossbow_charging_sounds" => {
                list(C::Rec(vec![opt("start", sound_event()), opt("mid", sound_event()), opt("end", sound_event())]))
            }
            "trident_sound" => list(sound_event()),
            "prevent_equipment_drop" | "prevent_armor_change" => C::Rec(vec![]),
            _ => return None,
        })
    }
    C::Custom(|v| {
        let o = v.as_object().ok_or_else(|| Error("effects must be an object".into()))?;
        let mut out = Compound::new();
        for (k, e) in o {
            let id = normalize_id(k)?;
            let name = id.strip_prefix("minecraft:").ok_or_else(|| Error(format!("unknown enchantment effect component {id}")))?;
            let c = component(name).ok_or_else(|| Error(format!("unknown enchantment effect component {id}")))?;
            out.insert(id, encode(&c, e).map_err(|er| Error(format!("{k}: {}", er.0)))?);
        }
        Ok(Tag::Compound(out))
    })
}

pub(super) fn enchantment() -> C {
    C::Rec(vec![
        req("description", C::Text),
        req("supported_items", C::HolderSet),
        opt("primary_items", C::HolderSet),
        req("weight", C::IntRange(1, 1024)),
        req("max_level", C::IntRange(1, 255)),
        req("min_cost", C::Rec(vec![req("base", C::Int), req("per_level_above_first", C::Int)])),
        req("max_cost", C::Rec(vec![req("base", C::Int), req("per_level_above_first", C::Int)])),
        req("anvil_cost", C::IntRange(0, i32::MAX)),
        req("slots", list(C::Enum(SLOTS))),
        def("exclusive_set", C::HolderSet, json!([])),
        default_source("effects", effects(), json!({})),
    ])
}
