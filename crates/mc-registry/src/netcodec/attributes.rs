//! `EnvironmentAttributeMap.NETWORK_CODEC` (26.3): attribute id -> value or `{modifier, argument}`,
//! restricted to syncable attributes. Attribute table from `EnvironmentAttributes`.
use super::*;
use serde_json::json;

/// Attribute value types (`AttributeTypes`); `Int` has no 26.3 attribute but has a codec.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq)]
enum T {
    Bool,
    TriState,
    Float,
    Angle,
    Rgb,
    Argb,
    Int,
    MoonPhase,
    Activity,
    BedRule,
    Particle,
    AmbientParticles,
    BackgroundMusic,
    AmbientSounds,
    MobSpawn,
}

/// (path, type, syncable)
const ATTRS: &[(&str, T, bool)] = &[
    ("visual/fog_color", T::Rgb, true),
    ("visual/fog_start_distance", T::Float, true),
    ("visual/fog_end_distance", T::Float, true),
    ("visual/sky_fog_end_distance", T::Float, true),
    ("visual/cloud_fog_end_distance", T::Float, true),
    ("visual/water_fog_color", T::Rgb, true),
    ("visual/water_fog_start_distance", T::Float, true),
    ("visual/water_fog_end_distance", T::Float, true),
    ("visual/sky_color", T::Rgb, true),
    ("visual/sunrise_sunset_color", T::Argb, true),
    ("visual/cloud_color", T::Argb, true),
    ("visual/cloud_height", T::Float, true),
    ("visual/sun_angle", T::Angle, true),
    ("visual/moon_angle", T::Angle, true),
    ("visual/star_angle", T::Angle, true),
    ("visual/moon_phase", T::MoonPhase, true),
    ("visual/star_brightness", T::Float, true),
    ("visual/block_light_tint", T::Rgb, true),
    ("visual/sky_light_color", T::Rgb, true),
    ("visual/sky_light_factor", T::Float, true),
    ("visual/night_vision_color", T::Rgb, true),
    ("visual/ambient_light_color", T::Rgb, true),
    ("visual/default_dripstone_particle", T::Particle, true),
    ("visual/ambient_particles", T::AmbientParticles, true),
    ("audio/background_music", T::BackgroundMusic, true),
    ("audio/music_volume", T::Float, true),
    ("audio/ambient_sounds", T::AmbientSounds, true),
    ("audio/firefly_bush_sounds", T::Bool, true),
    ("gameplay/sky_light_level", T::Float, true),
    ("gameplay/can_start_raid", T::Bool, false),
    ("gameplay/water_evaporates", T::Bool, true),
    ("gameplay/bed_rule", T::BedRule, false),
    ("gameplay/straw_bed_rule", T::BedRule, false),
    ("gameplay/respawn_anchor_works", T::Bool, false),
    ("gameplay/nether_portal_spawns_piglin", T::Bool, false),
    ("gameplay/fast_lava", T::Bool, true),
    ("gameplay/increased_fire_burnout", T::Bool, false),
    ("gameplay/eyeblossom_open", T::TriState, false),
    ("gameplay/turtle_egg_hatch_chance", T::Float, false),
    ("gameplay/piglins_zombify", T::Bool, true),
    ("gameplay/snow_golem_melts", T::Bool, false),
    ("gameplay/creaking_active", T::Bool, true),
    ("gameplay/surface_slime_spawn_chance", T::Float, false),
    ("gameplay/cat_waking_up_gift_chance", T::Float, false),
    ("gameplay/bees_stay_in_hive", T::Bool, false),
    ("gameplay/monsters_burn", T::Bool, false),
    ("gameplay/can_pillager_patrol_spawn", T::Bool, false),
    ("gameplay/natural_mob_spawns", T::MobSpawn, false),
    ("gameplay/creature_world_gen_spawn_probability", T::Float, false),
    ("gameplay/villager_activity", T::Activity, false),
    ("gameplay/baby_villager_activity", T::Activity, false),
];

fn f32c(v: &Value) -> Result<f32> {
    Ok(num(v)? as f32)
}

fn as8(f: f32) -> i32 {
    // ARGB.as8BitChannel: Mth.floor(value * 255.0f)
    let x = f * 255.0f32;
    let t = x as i32;
    if (t as f32) > x { t - 1 } else { t }
}

/// Parse a color JSON value to float channels `[r, g, b, a]` (vanilla codec alternatives).
fn color_channels(v: &Value, digits: usize) -> Result<[f32; 4]> {
    let from8 = |c: i32| c as f32 / 255.0f32;
    match v {
        Value::String(s) => {
            let hex = s.strip_prefix('#').ok_or_else(|| Error("Hex color must begin with #".into()))?;
            if hex.len() != digits {
                return err(format!("Hex color is wrong size, expected {digits} digits but got {}", hex.len()));
            }
            let n = u64::from_str_radix(hex, 16).map_err(|_| Error(format!("Invalid color value: {s}")))? as u32;
            let (a, rgb) = if digits == 8 { (n >> 24, n) } else { (255, n) };
            Ok([from8(((rgb >> 16) & 255) as i32), from8(((rgb >> 8) & 255) as i32), from8((rgb & 255) as i32), from8(a as i32)])
        }
        Value::Number(_) => {
            let n = to_i32(v)? as u32;
            let a = if digits == 8 { (n >> 24) & 255 } else { 255 };
            Ok([from8(((n >> 16) & 255) as i32), from8(((n >> 8) & 255) as i32), from8((n & 255) as i32), from8(a as i32)])
        }
        Value::Array(a) if a.len() == if digits == 8 { 4 } else { 3 } => {
            let f = |i: usize| f32c(&a[i]);
            Ok([f(0)?, f(1)?, f(2)?, if a.len() == 4 { f(3)? } else { 1.0 }])
        }
        _ => err("invalid color"),
    }
}

fn hex(value: i32, digits: usize) -> String {
    let v = value as u32 as u64;
    format!("#{:0width$x}", v & ((1u64 << (digits * 4)) - 1), width = digits)
}

/// `ExtraCodecs.STRING_RGB_VEC3_COLOR` (attribute `rgb_color`).
fn rgb_vec3(v: &Value) -> Result<Tag> {
    let c = color_channels(v, 6)?;
    let argb = (255 << 24) | (as8(c[0]) << 16) | (as8(c[1]) << 8) | as8(c[2]);
    Ok(Tag::String(hex(argb & 0x00FF_FFFF, 6)))
}
/// `ExtraCodecs.STRING_ARGB_VEC4_COLOR` (attribute `argb_color`).
fn argb_vec4(v: &Value) -> Result<Tag> {
    let c = color_channels(v, 8)?;
    let argb = (as8(c[3]) << 24) | (as8(c[0]) << 16) | (as8(c[1]) << 8) | as8(c[2]);
    Ok(Tag::String(hex(argb, 8)))
}
/// `ExtraCodecs.STRING_RGB_COLOR` (integer colors written as `#rrggbb`).
pub(super) fn rgb_string(v: &Value) -> Result<Tag> {
    match v {
        Value::String(_) => {
            let c = color_channels(v, 6)?;
            // hexColor.xmap(opaque, transparent): exact digits, no float round trip
            let n = if let Value::String(s) = v { u32::from_str_radix(&s[1..], 16).unwrap_or(0) } else { 0 };
            let _ = c;
            Ok(Tag::String(hex(n as i32, 6)))
        }
        Value::Number(_) => Ok(Tag::String(hex(to_i32(v)? & 0x00FF_FFFF, 6))),
        Value::Array(a) if a.len() == 3 => {
            let q = |i: usize| f32c(&a[i]).map(as8);
            Ok(Tag::String(hex((q(0)? << 16) | (q(1)? << 8) | q(2)?, 6)))
        }
        _ => err("invalid RGB color"),
    }
}

fn simple_particle(name: &str) -> bool {
    !matches!(
        name,
        "block"
            | "block_marker"
            | "falling_dust"
            | "dust_pillar"
            | "dust"
            | "dust_color_transition"
            | "entity_effect"
            | "tinted_leaves"
            | "item"
            | "sculk_charge"
            | "shriek"
            | "vibration"
            | "trail"
            | "effect"
            | "instant_effect"
            | "flash"
            | "dragon_breath"
            | "gust"
            | "small_gust"
            | "geyser"
            | "base_geyser"
    )
}

pub(super) fn particle_value(v: &Value) -> Result<Tag> {
    particle(v)
}

fn particle(v: &Value) -> Result<Tag> {
    let o = v.as_object().ok_or_else(|| Error("particle must be an object".into()))?;
    let ty = normalize_id(o.get("type").and_then(Value::as_str).ok_or_else(|| Error("particle without type".into()))?)?;
    let name = ty.strip_prefix("minecraft:").unwrap_or(&ty);
    if mc_data::registries::PARTICLE_TYPE.id_of(&ty).is_none() {
        return err(format!("unknown particle type {ty}"));
    }
    let mut out = Compound::new();
    match name {
        "dust" => {
            let scale = f32c(o.get("scale").ok_or_else(|| Error("dust scale".into()))?)?;
            if !(0.01..=4.0).contains(&scale) {
                return err("dust scale out of range");
            }
            out.insert("color".into(), rgb_int_or_vec(o.get("color"))?);
            out.insert("scale".into(), Tag::Float(scale));
        }
        "sculk_charge" => {
            out.insert("roll".into(), Tag::Float(f32c(o.get("roll").ok_or_else(|| Error("roll".into()))?)?));
        }
        n if simple_particle(n) => {}
        n => return err(format!("unsupported: particle options of {n}")),
    }
    out.insert("type".into(), Tag::String(ty));
    Ok(Tag::Compound(out))
}

/// `ExtraCodecs.RGB_COLOR_CODEC`: int (or [r,g,b] floats) -> Int tag.
fn rgb_int_or_vec(v: Option<&Value>) -> Result<Tag> {
    match v.ok_or_else(|| Error("missing color".into()))? {
        x @ Value::Number(_) => Ok(Tag::Int(to_i32(x)?)),
        Value::Array(a) if a.len() == 3 => {
            let q = |i: usize| f32c(&a[i]).map(as8);
            Ok(Tag::Int((255 << 24) | (q(0)? << 16) | (q(1)? << 8) | q(2)?))
        }
        _ => err("invalid color"),
    }
}

fn sound_event_c() -> C {
    holder_or(C::Rec(vec![req("sound_id", C::Id), opt("range", C::Float)]))
}

fn music() -> C {
    C::Rec(vec![
        req("sound", sound_event_c()),
        req("min_delay", C::IntRange(0, i32::MAX)),
        req("max_delay", C::IntRange(0, i32::MAX)),
        def("replace_current_music", C::Bool, json!(false)),
    ])
}

fn value_codec(t: T) -> C {
    match t {
        T::Bool => C::Bool,
        T::TriState => C::Custom(|v| match v {
            Value::Bool(b) => Ok(Tag::Byte(*b as i8)),
            Value::String(s) if ["true", "false", "default"].contains(&s.as_str()) => Ok(Tag::String(s.clone())),
            _ => err("invalid tri_state"),
        }),
        T::Float | T::Angle => C::Float,
        T::Rgb => C::Custom(rgb_vec3),
        T::Argb => C::Custom(argb_vec4),
        T::Int => C::Int,
        T::MoonPhase => C::Enum(&[
            "full_moon",
            "waning_gibbous",
            "third_quarter",
            "waning_crescent",
            "new_moon",
            "waxing_crescent",
            "first_quarter",
            "waxing_gibbous",
        ]),
        T::Activity => C::Id,
        T::BedRule => C::Rec(vec![
            req("can_sleep", C::Enum(&["always", "when_dark", "never"])),
            req("can_set_spawn", C::Enum(&["always", "when_dark", "never"])),
            def("destroy_on_use", C::Bool, json!(false)),
            def("destroy_on_leave", C::Bool, json!(false)),
            opt("error_message", C::Text),
        ]),
        T::Particle => C::Custom(particle),
        T::AmbientParticles => list(C::Rec(vec![req("particle", C::Custom(particle)), req("probability", C::Float)])),
        T::BackgroundMusic => C::Rec(vec![opt("default", music()), opt("creative", music()), opt("underwater", music())]),
        T::AmbientSounds => C::Rec(vec![
            opt("loop", sound_event_c()),
            opt(
                "mood",
                C::Rec(vec![
                    req("sound", sound_event_c()),
                    req("tick_delay", C::Int),
                    req("block_search_extent", C::Int),
                    req("offset", C::Double),
                ]),
            ),
            def("additions", compact(C::Rec(vec![req("sound", sound_event_c()), req("tick_chance", C::Double)])), json!([])),
        ]),
        T::MobSpawn => C::Custom(|_| err("unsupported: mob spawn settings")),
    }
}

/// `FloatWithAlpha.CODEC`: a bare float when alpha is 1, else `{value, alpha}`.
fn float_with_alpha(v: &Value) -> Result<Tag> {
    match v {
        Value::Number(_) => Ok(Tag::Float(f32c(v)?)),
        Value::Object(o) => {
            let value = f32c(o.get("value").ok_or_else(|| Error("missing value".into()))?)?;
            let alpha = o.get("alpha").map(f32c).transpose()?.unwrap_or(1.0);
            if !(0.0..=1.0).contains(&alpha) {
                return err("alpha outside 0..=1");
            }
            if alpha == 1.0 {
                return Ok(Tag::Float(value));
            }
            let mut c = Compound::new();
            c.insert("value".into(), Tag::Float(value));
            c.insert("alpha".into(), Tag::Float(alpha));
            Ok(Tag::Compound(c))
        }
        _ => err("invalid float argument"),
    }
}

fn unit_float(v: &Value) -> Result<Tag> {
    let f = f32c(v)?;
    if !(0.0..=1.0).contains(&f) {
        return err("value outside 0..=1");
    }
    Ok(Tag::Float(f))
}

/// (modifier id, argument codec) for a type, per `AttributeModifier.*_LIBRARY` and the
/// `FloatModifier`/`ColorModifier`/`IntegerModifier`/`ListModifier` argument codecs.
fn modifier_arg(t: T, op: &str) -> Option<C> {
    match (t, op) {
        (T::Bool, "and" | "nand" | "or" | "nor" | "xor" | "xnor") => Some(C::Bool),
        (T::Float | T::Angle, "alpha_blend") => Some(C::Custom(float_with_alpha)),
        (T::Float | T::Angle, "add" | "subtract" | "multiply" | "minimum" | "maximum") => Some(C::Float),
        (T::Rgb | T::Argb, "blend_to_gray") => {
            Some(C::Rec(vec![req("brightness", C::Custom(unit_float)), req("factor", C::Custom(unit_float))]))
        }
        (T::Rgb | T::Argb, "alpha_blend") | (T::Argb, "multiply") => Some(C::Custom(argb_vec4)),
        (T::Rgb, "add" | "subtract" | "multiply") | (T::Argb, "add" | "subtract") => Some(C::Custom(rgb_vec3)),
        (T::Int, "add" | "subtract" | "multiply" | "minimum" | "maximum") => Some(C::Int),
        (T::AmbientParticles, "append") => Some(value_codec(t)),
        _ => None,
    }
}

/// `Codec.dispatchedMap(EnvironmentAttributes.CODEC, ...)` followed by `filterSyncable`.
pub(super) fn network_map(v: &Value) -> Result<Tag> {
    let o = v.as_object().ok_or_else(|| Error("attributes must be an object".into()))?;
    let mut out = Compound::new();
    for (key, val) in o {
        let id = normalize_id(key)?;
        let path = id.strip_prefix("minecraft:").ok_or_else(|| Error(format!("unknown attribute {id}")))?;
        let (_, t, syncable) =
            ATTRS.iter().find(|(p, _, _)| *p == path).ok_or_else(|| Error(format!("unknown environment attribute {id}")))?;
        // the full codec parses every entry; only syncable ones are written
        let entry = entry_tag(*t, val).map_err(|e| Error(format!("{id}: {}", e.0)));
        if *t == T::MobSpawn && !syncable {
            continue;
        }
        let entry = entry?;
        if *syncable {
            out.insert(id, entry);
        }
    }
    Ok(Tag::Compound(out))
}

fn entry_tag(t: T, val: &Value) -> Result<Tag> {
    if let Value::Object(m) = val
        && let (Some(Value::String(op)), Some(arg)) = (m.get("modifier"), m.get("argument"))
    {
        if op != "override" {
            let arg_codec = modifier_arg(t, op).ok_or_else(|| Error(format!("modifier {op} not valid for this attribute")))?;
            let mut c = Compound::new();
            c.insert("argument".into(), encode(&arg_codec, arg)?);
            c.insert("modifier".into(), Tag::String(op.clone()));
            return Ok(Tag::Compound(c));
        }
        return encode(&value_codec(t), arg);
    }
    encode(&value_codec(t), val)
}

const EASINGS: &[&str] = &[
    "constant",
    "linear",
    "in_back",
    "in_bounce",
    "in_circ",
    "in_cubic",
    "in_elastic",
    "in_expo",
    "in_quad",
    "in_quart",
    "in_quint",
    "in_sine",
    "in_out_back",
    "in_out_bounce",
    "in_out_circ",
    "in_out_cubic",
    "in_out_elastic",
    "in_out_expo",
    "in_out_quad",
    "in_out_quart",
    "in_out_quint",
    "in_out_sine",
    "out_back",
    "out_bounce",
    "out_circ",
    "out_cubic",
    "out_elastic",
    "out_expo",
    "out_quad",
    "out_quart",
    "out_quint",
    "out_sine",
];

/// `AttributeTrack.createCodec`: `{modifier?, keyframes, ease?}`.
fn track_tag(t: T, v: &Value) -> Result<Tag> {
    let o = v.as_object().ok_or_else(|| Error("track must be an object".into()))?;
    let op = o.get("modifier").and_then(Value::as_str).unwrap_or("override");
    let arg = if op == "override" {
        value_codec(t)
    } else {
        modifier_arg(t, op).ok_or_else(|| Error(format!("modifier {op} not valid for this attribute")))?
    };
    let keyframes = C::Rec(vec![req("ticks", C::IntRange(0, i32::MAX)), req("value", arg)]);
    let mut out = Compound::new();
    out.insert("keyframes".into(), encode(&list(keyframes), o.get("keyframes").ok_or_else(|| Error("track without keyframes".into()))?)?);
    if let Some(e) = o.get("ease") {
        let tag = match e {
            Value::String(s) => {
                let s = normalize_id(s)?;
                let n = s.strip_prefix("minecraft:").unwrap_or(&s).to_string();
                if !EASINGS.contains(&n.as_str()) {
                    return err(format!("unknown easing {s}"));
                }
                Tag::String(n)
            }
            Value::Object(_) => encode(&C::Rec(vec![req("cubic_bezier", list(C::Float))]), e)?,
            _ => return err("invalid easing"),
        };
        if tag != Tag::String("linear".into()) {
            out.insert("ease".into(), tag);
        }
    }
    if op != "override" {
        out.insert("modifier".into(), Tag::String(op.to_string()));
    }
    Ok(Tag::Compound(out))
}

/// `Timeline.NETWORK_CODEC`: only syncable tracks are written; empty maps are omitted.
pub(super) fn timeline(v: &Value) -> Result<Tag> {
    let o = v.as_object().ok_or_else(|| Error("timeline must be an object".into()))?;
    let mut out = Compound::new();
    out.insert("clock".into(), encode(&C::Id, o.get("clock").ok_or_else(|| Error("timeline without clock".into()))?)?);
    if let Some(p) = o.get("period_ticks").filter(|p| !p.is_null()) {
        out.insert("period_ticks".into(), encode(&C::IntRange(1, i32::MAX), p)?);
    }
    let mut tracks = Compound::new();
    if let Some(t) = o.get("tracks").and_then(Value::as_object) {
        for (key, val) in t {
            let id = normalize_id(key)?;
            let path = id.strip_prefix("minecraft:").unwrap_or(&id);
            let (_, ty, syncable) =
                ATTRS.iter().find(|(p, _, _)| *p == path).ok_or_else(|| Error(format!("unknown environment attribute {id}")))?;
            let tag = track_tag(*ty, val).map_err(|e| Error(format!("{id}: {}", e.0)));
            if *ty == T::MobSpawn && !syncable {
                continue;
            }
            let tag = tag?;
            if *syncable {
                tracks.insert(id, tag);
            }
        }
    }
    if !tracks.is_empty() {
        out.insert("tracks".into(), Tag::Compound(tracks));
    }
    let mut markers = Compound::new();
    if let Some(m) = o.get("time_markers").and_then(Value::as_object) {
        for (key, val) in m {
            let id = normalize_id(key)?;
            let tag = match val {
                Value::Number(_) => encode(&C::IntRange(0, i32::MAX), val)?,
                Value::Object(_) => {
                    let rec = encode(
                        &C::Rec(vec![req("ticks", C::IntRange(0, i32::MAX)), def("show_in_commands", C::Bool, serde_json::json!(false))]),
                        val,
                    )?;
                    // TimeMarkerInfo.CODEC writes the bare int when show_in_commands is false
                    match &rec {
                        Tag::Compound(c) if c.len() == 1 => c["ticks"].clone(),
                        _ => rec,
                    }
                }
                _ => return err("invalid time marker"),
            };
            markers.insert(id, tag);
        }
    }
    if !markers.is_empty() {
        out.insert("time_markers".into(), Tag::Compound(markers));
    }
    Ok(Tag::Compound(out))
}
