//! Network codec definitions for the synchronized registries (26.3 `RegistryDataLoader`).
use super::*;
use serde_json::json;

fn sound_event() -> C {
    // SoundEvent.CODEC: holder of Identifier or direct {sound_id, range?}
    holder_or(C::Rec(vec![req("sound_id", C::Id), opt("range", C::Float)]))
}

fn sounds(names: &[&'static str]) -> C {
    C::Rec(names.iter().map(|n| req(n, sound_event())).collect())
}

fn adult_baby(set: C) -> C {
    C::Rec(vec![req("adult_sounds", set.clone()), req("baby_sounds", set)])
}

fn model_and_texture(models: &'static [&'static str]) -> Vec<F> {
    vec![def("model", C::Enum(models), json!("normal")), req("asset_id", C::Id)]
}

fn decoration() -> C {
    C::Rec(vec![
        req("translation_key", C::Str),
        req("parameters", list(C::Enum(&["sender", "target", "content"]))),
        def("style", C::Custom(style_only), json!({})),
    ])
}

/// `Style.Serializer.CODEC` on its own (a record of optional fields).
fn style_only(v: &Value) -> Result<Tag> {
    let mut obj = v.clone();
    // reuse the component encoder: style fields live next to an empty literal
    if let Value::Object(m) = &mut obj {
        m.insert("text".into(), Value::String(String::new()));
    }
    match encode_component(&obj)? {
        Tag::Compound(mut c) => {
            c.shift_remove("text");
            Ok(Tag::Compound(c))
        }
        Tag::String(_) => Ok(Tag::Compound(Compound::new())),
        _ => err("style"),
    }
}

/// `IntProviders.CODEC`: a constant is a bare int, everything else is `{type, ...}`.
pub(super) fn int_provider() -> C {
    C::Custom(|v| {
        if let Value::Number(_) = v {
            return Ok(Tag::Int(to_i32(v)?));
        }
        let ty = v.get("type").and_then(Value::as_str).map(normalize_id).transpose()?;
        if ty.as_deref() == Some("minecraft:constant") {
            return Ok(Tag::Int(to_i32(v.get("value").ok_or_else(|| Error("missing value".into()))?)?));
        }
        encode(&C::Dispatch("type", int_provider_variant), v)
    })
}
fn int_provider_variant(ty: &str) -> Option<C> {
    Some(C::Rec(match ty {
        "minecraft:uniform" | "minecraft:biased_to_bottom" | "minecraft:very_biased_to_bottom" => {
            vec![req("min_inclusive", C::Int), req("max_inclusive", C::Int)]
        }
        "minecraft:clamped" => vec![req("source", C::Lazy(int_provider)), req("min_inclusive", C::Int), req("max_inclusive", C::Int)],
        "minecraft:clamped_normal" => {
            vec![req("mean", C::Float), req("deviation", C::Float), req("min_inclusive", C::Int), req("max_inclusive", C::Int)]
        }
        "minecraft:weighted_list" => {
            vec![req("distribution", list(C::Rec(vec![req("data", C::Lazy(int_provider)), req("weight", C::IntRange(0, i32::MAX))])))]
        }
        "minecraft:trapezoid" => vec![req("min", C::Int), req("max", C::Int), req("plateau", C::Int)],
        _ => return None,
    }))
}

/// `FloatProviders.CODEC`: a constant is a bare float, everything else is `{type, ...}`.
pub(super) fn float_provider() -> C {
    C::Custom(|v| {
        if let Value::Number(_) = v {
            return Ok(Tag::Float(num(v)? as f32));
        }
        let ty = v.get("type").and_then(Value::as_str).map(normalize_id).transpose()?;
        if ty.as_deref() == Some("minecraft:constant") {
            return Ok(Tag::Float(num(v.get("value").ok_or_else(|| Error("missing value".into()))?)? as f32));
        }
        encode(&C::Dispatch("type", float_provider_variant), v)
    })
}
fn float_provider_variant(ty: &str) -> Option<C> {
    Some(C::Rec(match ty {
        "minecraft:uniform" => vec![req("min_inclusive", C::Float), req("max_exclusive", C::Float)],
        "minecraft:clamped_normal" => vec![req("mean", C::Float), req("deviation", C::Float), req("min", C::Float), req("max", C::Float)],
        "minecraft:trapezoid" => vec![req("min", C::Float), req("max", C::Float), req("plateau", C::Float)],
        _ => return None,
    }))
}

/// `AttributeModifier.MAP_CODEC` fields.
fn attribute_modifier_fields() -> Vec<F> {
    vec![
        req("id", C::Id),
        req("amount", C::Double),
        req("operation", C::Enum(&["add_value", "add_multiplied_base", "add_multiplied_total"])),
    ]
}

fn sulfur_cube_archetype() -> C {
    C::Rec(vec![
        req("items", C::HolderSet),
        req(
            "attribute_modifiers",
            list(C::Rec({
                let mut f = vec![req("attribute", C::Id)];
                f.extend(attribute_modifier_fields());
                f
            })),
        ),
        def("buoyant", C::Bool, json!(false)),
        opt(
            "explosion",
            C::Rec(vec![req("power", C::IntRange(0, i32::MAX)), req("causes_fire", C::Bool), req("fuse", C::IntRange(1, i32::MAX))]),
        ),
        opt(
            "contact_damage",
            C::Rec(vec![req("damage_type", holder()), req("amount", C::Lazy(float_provider)), req("attribute_to_source", C::Bool)]),
        ),
        req("knockback_modifiers", C::Rec(vec![req("horizontal_power", C::Float), req("vertical_power", C::Float)])),
        req(
            "sound_settings",
            C::Rec(vec![
                req("hit_sound", sound_event()),
                req("push_sound", sound_event()),
                req("push_sound_impulse_threshold", C::Float),
                req("push_sound_cooldown", C::Float),
            ]),
        ),
    ])
}

fn attributes() -> C {
    C::Custom(attributes::network_map)
}

fn dimension_type() -> C {
    C::Rec(vec![
        def("has_fixed_time", C::Bool, json!(false)),
        req("has_skylight", C::Bool),
        req("has_ceiling", C::Bool),
        req("has_ender_dragon_fight", C::Bool),
        req(
            "coordinate_scale",
            C::Custom(|v| {
                let d = num(v)?;
                if !(9.999999747378752E-6..=3.0E7).contains(&d) {
                    return err("coordinate_scale out of range");
                }
                Ok(Tag::Double(d))
            }),
        ),
        req("min_y", C::IntRange(-2032, 2031)),
        req("height", C::IntRange(16, 4064)),
        req("logical_height", C::IntRange(0, 4064)),
        req("infiniburn", C::HolderSet),
        req("ambient_light", C::Float),
        req("monster_spawn_light_level", C::Lazy(int_provider)),
        req("monster_spawn_block_light_limit", C::IntRange(0, 15)),
        def("skybox", C::Enum(&["none", "overworld", "end"]), json!("overworld")),
        def("cardinal_light", C::Enum(&["default", "nether"]), json!("default")),
        default_source("attributes", attributes(), json!({})),
        def("timelines", C::HolderSet, json!([])),
        opt("default_clock", C::Id),
    ])
}

fn biome() -> C {
    C::Rec(vec![
        req("has_precipitation", C::Bool),
        req("temperature", C::Float),
        def("temperature_modifier", C::Enum(&["none", "frozen"]), json!("none")),
        req("downfall", C::Float),
        default_source("attributes", attributes(), json!({})),
        req(
            "effects",
            C::Rec(vec![
                req("water_color", C::Custom(attributes::rgb_string)),
                opt("foliage_color", C::Custom(attributes::rgb_string)),
                opt("dry_foliage_color", C::Custom(attributes::rgb_string)),
                opt("grass_color", C::Custom(attributes::rgb_string)),
                def("grass_color_modifier", C::Enum(&["none", "dark_forest", "swamp"]), json!("none")),
            ]),
        ),
    ])
}

pub(super) fn float_provider_codec() -> C {
    float_provider()
}
pub(super) fn block_predicate_codec() -> C {
    block_predicate()
}
pub(super) fn provider_holder_codec() -> C {
    provider_holder()
}

/// The network codec (`SYNCHRONIZED_REGISTRIES` element codec) of a registry, if implemented.
pub fn network_codec(registry: &str) -> Option<C> {
    let r = registry.strip_prefix("minecraft:").unwrap_or(registry);
    Some(match r {
        "chat_type" => C::Rec(vec![req("chat", decoration()), req("narration", decoration())]),
        "trim_pattern" => C::Rec(vec![req("asset_id", C::Id), req("description", C::Text), always("decal", C::Bool, json!(false))]),
        "trim_material" => C::Rec(vec![req("palette_id", C::Id), req("description", C::Text)]),
        "wolf_variant" => {
            let assets = || C::Rec(vec![req("wild", C::Id), req("tame", C::Id), req("angry", C::Id)]);
            C::Rec(vec![req("assets", assets()), req("baby_assets", assets())])
        }
        "wolf_sound_variant" => {
            adult_baby(sounds(&["ambient_sound", "death_sound", "growl_sound", "hurt_sound", "pant_sound", "whine_sound", "step_sound"]))
        }
        "pig_variant" => {
            let mut f = model_and_texture(&["normal", "cold"]);
            f.push(req("baby_asset_id", C::Id));
            C::Rec(f)
        }
        "pig_sound_variant" => adult_baby(sounds(&["ambient_sound", "hurt_sound", "death_sound", "step_sound", "eat_sound"])),
        "frog_variant" => C::Rec(vec![req("asset_id", C::Id)]),
        "cat_variant" => C::Rec(vec![req("asset_id", C::Id), req("baby_asset_id", C::Id)]),
        "cat_sound_variant" => adult_baby(sounds(&[
            "ambient_sound",
            "stray_ambient_sound",
            "hiss_sound",
            "hurt_sound",
            "death_sound",
            "eat_sound",
            "beg_for_food_sound",
            "purr_sound",
            "purreow_sound",
        ])),
        "cow_variant" => {
            let mut f = model_and_texture(&["normal", "cold", "warm"]);
            f.push(req("baby_asset_id", C::Id));
            C::Rec(f)
        }
        "cow_sound_variant" => sounds(&["ambient_sound", "hurt_sound", "death_sound", "step_sound"]),
        "chicken_variant" => {
            let mut f = model_and_texture(&["normal", "cold"]);
            f.push(req("baby_asset_id", C::Id));
            C::Rec(f)
        }
        "chicken_sound_variant" => adult_baby(sounds(&["ambient_sound", "hurt_sound", "death_sound", "step_sound"])),
        "zombie_nautilus_variant" => C::Rec(model_and_texture(&["normal", "warm"])),
        "painting_variant" => C::Rec(vec![
            req("width", C::IntRange(1, 16)),
            req("height", C::IntRange(1, 16)),
            req("asset_id", C::Id),
            opt("title", C::Text),
            opt("author", C::Text),
        ]),
        "damage_type" => C::Rec(vec![
            req("message_id", C::Str),
            req("scaling", C::Enum(&["never", "when_caused_by_living_non_player", "always"])),
            req("exhaustion", C::Float),
            def("effects", C::Enum(&["hurt", "thorns", "drowning", "burning", "poking", "freezing"]), json!("hurt")),
            def("death_message_type", C::Enum(&["default", "fall_variants", "intentional_game_design"]), json!("default")),
        ]),
        "banner_pattern" => C::Rec(vec![req("asset_id", C::Id), req("translation_key", C::Str)]),
        "jukebox_song" => C::Rec(vec![
            req("sound_event", sound_event()),
            req("description", C::Text),
            req("length_in_seconds", C::FloatMin { min: 0.0, inclusive: false }),
            req("comparator_output", C::IntRange(0, 15)),
        ]),
        "instrument" => C::Rec(vec![
            req("sound_event", sound_event()),
            req("use_duration", C::FloatMin { min: 0.0, inclusive: true }),
            req("range", C::FloatMin { min: 0.0, inclusive: false }),
            def("durability_damage", C::IntRange(0, i32::MAX), json!(0)),
            req("description", C::Text),
        ]),
        "worldgen/biome" => biome(),
        "dimension_type" => dimension_type(),
        "sulfur_cube_archetype" => sulfur_cube_archetype(),
        "timeline" => C::Custom(attributes::timeline),
        "dialog" => dialog(),
        "test_environment" => test_environment(),
        "test_instance" => test_instance(),
        "worldgen/block_state_provider" => block_state_provider(),
        "block_transformer" => block_transformer(),
        "enchantment" => enchant::enchantment(),
        "world_clock" => C::Rec(vec![]),
        "decorated_pot_pattern" => C::Rec(vec![req("asset_id", C::Id)]),
        _ => return None,
    })
}

/// Alias used by callers that already hold a normalized registry id.
pub fn codec_for(registry: &str) -> Option<C> {
    network_codec(registry)
}

// ---- dialogs (server.dialog.*) ----

fn dialog_width() -> C {
    C::IntRange(1, 1024)
}

fn click_action(ty: &str) -> Option<C> {
    Some(C::Rec(match ty {
        "minecraft:open_url" => vec![req("url", C::Str)],
        "minecraft:run_command" | "minecraft:suggest_command" => vec![req("command", C::Str)],
        "minecraft:change_page" => vec![req("page", C::IntRange(1, i32::MAX))],
        "minecraft:copy_to_clipboard" => vec![req("value", C::Str)],
        "minecraft:show_dialog" => vec![req("dialog", dialog_holder())],
        "minecraft:custom" => vec![req("id", C::Id), opt("payload", C::Custom(generic_nbt))],
        "minecraft:dynamic/run_command" => vec![req("template", C::Str)],
        "minecraft:dynamic/custom" => vec![req("id", C::Id), opt("additions", C::Custom(generic_nbt))],
        _ => return None,
    }))
}

/// `ExtraCodecs.NBT`: JSON -> NBT through `JsonOps.convertTo`.
fn generic_nbt(v: &Value) -> Result<Tag> {
    json_to_nbt(v)
}

fn action() -> C {
    C::Dispatch("type", click_action)
}

fn button_fields() -> Vec<F> {
    vec![req("label", C::Text), opt("tooltip", C::Text), def("width", dialog_width(), json!(150))]
}

fn action_button() -> C {
    let mut f = button_fields();
    f.push(opt("action", action()));
    C::Rec(f)
}

fn dialog_input() -> C {
    // Input.CODEC: {key, <control dispatched on "type">}
    C::Custom(|v| {
        let o = v.as_object().ok_or_else(|| Error("input must be an object".into()))?;
        let key = o.get("key").and_then(Value::as_str).ok_or_else(|| Error("input without key".into()))?;
        let mut c = match encode(&C::Dispatch("type", dialog_input_table), v)? {
            Tag::Compound(c) => c,
            _ => return err("input"),
        };
        c.insert("key".into(), Tag::String(key.to_string()));
        Ok(Tag::Compound(c))
    })
}

fn dialog_input_table(ty: &str) -> Option<C> {
    Some(C::Rec(match ty {
        "minecraft:boolean" => vec![
            req("label", C::Text),
            def("initial", C::Bool, json!(false)),
            def("on_true", C::Str, json!("true")),
            def("on_false", C::Str, json!("false")),
        ],
        "minecraft:number_range" => vec![
            def("width", dialog_width(), json!(200)),
            req("label", C::Text),
            def("label_format", C::Str, json!("options.generic_value")),
            req("start", C::Float),
            req("end", C::Float),
            opt("initial", C::Float),
            opt("step", C::FloatMin { min: 0.0, inclusive: false }),
        ],
        "minecraft:single_option" => vec![
            def("width", dialog_width(), json!(200)),
            req(
                "options",
                list(C::Custom(|v| {
                    // Entry.CODEC = withAlternative(FULL_CODEC, STRING): always encoded as the full record
                    let full = C::Rec(vec![req("id", C::Str), opt("display", C::Text), def("initial", C::Bool, json!(false))]);
                    match v {
                        Value::String(s) => encode(&full, &json!({ "id": s })),
                        _ => encode(&full, v),
                    }
                })),
            ),
            req("label", C::Text),
            def("label_visible", C::Bool, json!(true)),
        ],
        "minecraft:text" => vec![
            def("width", dialog_width(), json!(200)),
            req("label", C::Text),
            def("label_visible", C::Bool, json!(true)),
            def("initial", C::Str, json!("")),
            def("max_length", C::IntRange(1, i32::MAX), json!(32)),
            opt("multiline", C::Rec(vec![opt("max_lines", C::IntRange(1, i32::MAX)), opt("height", C::IntRange(1, 512))])),
        ],
        _ => return None,
    }))
}

fn dialog_body() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:plain_message" => vec![req("contents", C::Text), def("width", dialog_width(), json!(200))],
            _ => return None,
        }))
    }
    compact(C::Dispatch("type", variant))
}

fn common_dialog_data() -> Vec<F> {
    vec![
        req("title", C::Text),
        opt("external_title", C::Text),
        def("can_close_with_escape", C::Bool, json!(true)),
        def("pause", C::Bool, json!(true)),
        def("after_action", C::Enum(&["close", "none", "wait_for_response"]), json!("close")),
        def("body", dialog_body(), json!([])),
        def("inputs", list(C::Lazy(dialog_input)), json!([])),
    ]
}

fn dialog_variant(ty: &str) -> Option<C> {
    let mut f = common_dialog_data();
    match ty {
        "minecraft:notice" => f.push(def("action", action_button(), json!({"label": {"translate": "gui.ok"}}))),
        "minecraft:confirmation" => {
            f.push(req("yes", action_button()));
            f.push(req("no", action_button()));
        }
        "minecraft:multi_action" => {
            f.push(req("actions", list(action_button())));
            f.push(opt("exit_action", action_button()));
            f.push(def("columns", C::IntRange(1, i32::MAX), json!(2)));
        }
        "minecraft:server_links" => {
            f.push(opt("exit_action", action_button()));
            f.push(def("columns", C::IntRange(1, i32::MAX), json!(2)));
            f.push(def("button_width", dialog_width(), json!(150)));
        }
        "minecraft:dialog_list" => {
            f.push(req("dialogs", C::HolderSet));
            f.push(opt("exit_action", action_button()));
            f.push(def("columns", C::IntRange(1, i32::MAX), json!(2)));
            f.push(def("button_width", dialog_width(), json!(150)));
        }
        _ => return None,
    }
    Some(C::Rec(f))
}

fn dialog() -> C {
    C::Dispatch("type", dialog_variant)
}
fn dialog_holder() -> C {
    holder_or(C::Lazy(dialog))
}

// ---- gametest registries ----

fn test_environment() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:all_of" => vec![req("definitions", list(holder_or(C::Lazy(test_environment))))],
            "minecraft:clock_time" => vec![req("clock", holder()), req("time", C::IntRange(0, i32::MAX))],
            "minecraft:difficulty" => vec![req("difficulty", C::Enum(&["peaceful", "easy", "normal", "hard"]))],
            "minecraft:function" => vec![opt("setup", C::Id), opt("teardown", C::Id)],
            "minecraft:game_rules" => vec![req("rules", C::Custom(game_rule_map))],
            "minecraft:timeline_attributes" => vec![req("timelines", list(holder_or(C::Custom(attributes::timeline))))],
            "minecraft:weather" => vec![req("weather", C::Enum(&["clear", "rain", "thunder"]))],
            _ => return None,
        }))
    }
    C::Dispatch("type", variant)
}

/// `GameRuleMap.CODEC`: rule id -> boolean (byte) or integer.
fn game_rule_map(v: &Value) -> Result<Tag> {
    let o = v.as_object().ok_or_else(|| Error("rules must be an object".into()))?;
    let mut out = Compound::new();
    for (k, e) in o {
        let id = normalize_id(k)?;
        let name = id.strip_prefix("minecraft:").unwrap_or(&id);
        let def = mc_data::registries::GAME_RULE.id_of(&id).map(|_| name);
        let Some(name) = def else { return err(format!("unknown game rule {id}")) };
        let int_rule = !matches!(e, Value::Bool(_));
        let _ = name;
        out.insert(id, if int_rule { encode(&C::Int, e)? } else { encode(&C::Bool, e)? });
    }
    Ok(Tag::Compound(out))
}

fn test_data() -> Vec<F> {
    vec![
        req("environment", holder_or(C::Lazy(test_environment))),
        def("dimension", C::Id, json!("minecraft:overworld")),
        req("structure", C::Id),
        req("max_ticks", C::IntRange(1, i32::MAX)),
        def("setup_ticks", C::IntRange(0, i32::MAX), json!(0)),
        def("required", C::Bool, json!(true)),
        def("rotation", C::Enum(&["none", "clockwise_90", "180", "counterclockwise_90"]), json!("none")),
        def("manual_only", C::Bool, json!(false)),
        def("max_attempts", C::IntRange(1, i32::MAX), json!(1)),
        def("required_successes", C::IntRange(1, i32::MAX), json!(1)),
        def("sky_access", C::Bool, json!(false)),
        def("padding", C::IntRange(0, 128), json!(0)),
    ]
}

fn test_instance() -> C {
    fn variant(ty: &str) -> Option<C> {
        Some(C::Rec(match ty {
            "minecraft:block_based" => test_data(),
            "minecraft:function" => {
                let mut f = vec![req("function", C::Id)];
                f.extend(test_data());
                f
            }
            _ => return None,
        }))
    }
    C::Dispatch("type", variant)
}

// ---- block states, predicates, providers, transformers ----

const DIRECTIONS: &[&str] = &["down", "up", "north", "south", "west", "east"];

/// `BlockState.FULL_CODEC`: `{id, properties?}`, all properties written for non-singleton blocks.
fn block_state_full(v: &Value) -> Result<Tag> {
    let (block, state) = parse_block_state(v)?;
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(block.name().to_string()));
    let props: Vec<(&str, &str)> = state.properties().collect();
    if !props.is_empty() {
        let mut p = Compound::new();
        for (k, val) in props {
            p.insert(k.to_string(), Tag::String(val.to_string()));
        }
        c.insert("properties".into(), Tag::Compound(p));
    }
    Ok(Tag::Compound(c))
}

/// `BlockState.CODEC`: a bare block id when the state is the default one, else the full form.
fn block_state_compact(v: &Value) -> Result<Tag> {
    let (block, state) = parse_block_state(v)?;
    if state == block.default_state() {
        return Ok(Tag::String(block.name().to_string()));
    }
    block_state_full(v)
}

fn parse_block_state(v: &Value) -> Result<(mc_data::Block, mc_data::BlockState)> {
    let (id, props) = match v {
        Value::String(s) => (s.as_str(), None),
        Value::Object(o) => (
            o.get("id").and_then(Value::as_str).ok_or_else(|| Error("block state without id".into()))?,
            o.get("properties").and_then(Value::as_object),
        ),
        _ => return err("invalid block state"),
    };
    let id = normalize_id(id)?;
    let block = mc_data::Block::from_name(&id).ok_or_else(|| Error(format!("unknown block {id}")))?;
    let mut state = block.default_state();
    if let Some(p) = props {
        for (k, val) in p {
            let val = match val {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                _ => return err("invalid property value"),
            };
            state = state.with(k, &val).ok_or_else(|| Error(format!("invalid property {k}={val} for {id}")))?;
        }
    }
    Ok((block, state))
}

fn offset16() -> C {
    C::Custom(|v| match v {
        Value::Array(a) if a.len() == 3 => {
            let n = a.iter().map(to_i32).collect::<Result<Vec<_>>>()?;
            if n.iter().any(|x| x.abs() > 16) {
                return err("Position out of range, expected at most 16");
            }
            Ok(Tag::IntArray(n))
        }
        _ => err("offset must be an int[3]"),
    })
}
fn vec3i() -> C {
    C::Custom(|v| match v {
        Value::Array(a) if a.len() == 3 => Ok(Tag::IntArray(a.iter().map(to_i32).collect::<Result<Vec<_>>>()?)),
        _ => err("expected int[3]"),
    })
}
fn zero_offset() -> Value {
    json!([0, 0, 0])
}

fn vertical_anchor() -> C {
    C::Custom(|v| {
        let o = v.as_object().ok_or_else(|| Error("vertical anchor must be an object".into()))?;
        for k in ["absolute", "above_bottom", "below_top", "relative_to_sea_level"] {
            if let Some(n) = o.get(k) {
                let mut c = Compound::new();
                c.insert(k.into(), encode(&C::IntRange(-2032, 2031), n)?);
                return Ok(Tag::Compound(c));
            }
        }
        err("invalid vertical anchor")
    })
}

fn block_predicate() -> C {
    fn variant(ty: &str) -> Option<C> {
        let state_testing = || default_offset();
        Some(C::Rec(match ty {
            "minecraft:matching_blocks" => vec![state_testing(), req("blocks", C::HolderSet)],
            "minecraft:matching_block_tag" => vec![
                state_testing(),
                req(
                    "tag",
                    C::Custom(|v| match v {
                        Value::String(s) => Ok(Tag::String(normalize_id(s.trim_start_matches('#'))?)),
                        _ => err("tag"),
                    }),
                ),
            ],
            "minecraft:matching_fluids" => vec![state_testing(), req("fluids", C::HolderSet)],
            "minecraft:matching_biomes" => vec![req("biomes", C::HolderSet)],
            "minecraft:has_sturdy_face" => vec![default_offset(), req("direction", C::Enum(DIRECTIONS))],
            "minecraft:solid" | "minecraft:replaceable" => vec![state_testing()],
            "minecraft:would_survive" => vec![default_offset(), req("state", C::Custom(block_state_compact))],
            "minecraft:inside_world_bounds" => vec![default_offset()],
            "minecraft:any_of" | "minecraft:all_of" => vec![req("predicates", list(C::Lazy(block_predicate)))],
            "minecraft:not" => vec![req("predicate", C::Lazy(block_predicate))],
            "minecraft:true" => vec![],
            "minecraft:unobstructed" => vec![def("offset", vec3i(), zero_offset())],
            "minecraft:height_range" => vec![req("min_inclusive", vertical_anchor()), req("max_inclusive", vertical_anchor())],
            "minecraft:volume_match" => vec![req("min", offset16()), req("max", offset16()), req("match", C::Lazy(block_predicate))],
            _ => return None,
        }))
    }
    fn default_offset() -> F {
        def("offset", offset16(), zero_offset())
    }
    C::Dispatch("type", variant)
}

/// `NormalNoise.Parameters.CODEC`
fn noise_parameters() -> C {
    C::Rec(vec![
        def("base_amplitude", C::Double, json!(1.0)),
        req("base_octave", C::IntRange(-32, 32)),
        def("octave_count", C::IntRange(1, 32), json!(1)),
        def(
            "normalize",
            C::Custom(|v| match v {
                Value::Bool(b) => Ok(Tag::Byte(*b as i8)),
                Value::String(s) if s == "legacy" => Ok(Tag::String(s.clone())),
                _ => err("Invalid normalization type"),
            }),
            json!(true),
        ),
        def("amplitude_modifiers", list(C::Double), json!([])),
    ])
}

fn noise_fields() -> Vec<F> {
    vec![req("seed", C::Long), req("noise", noise_parameters()), req("scale", C::FloatMin { min: 0.0, inclusive: false })]
}

fn block_state_provider_variant(ty: &str) -> Option<C> {
    let states = || list(C::Custom(block_state_compact));
    Some(C::Rec(match ty {
        "minecraft:copy_properties" => vec![req("source", C::Lazy(provider_holder))],
        "minecraft:simple" => vec![req("state", C::Custom(block_state_compact))],
        "minecraft:weighted" => {
            vec![req("entries", list(C::Rec(vec![req("data", C::Custom(block_state_compact)), req("weight", C::IntRange(0, i32::MAX))])))]
        }
        "minecraft:noise" => {
            let mut f = noise_fields();
            f.push(req("states", states()));
            f
        }
        "minecraft:dual_noise" => {
            let mut f = vec![
                req(
                    "variety",
                    C::Custom(|v| {
                        // InclusiveRange: [min, max] list or {min_inclusive, max_inclusive}
                        let (lo, hi) = match v {
                            Value::Array(a) if a.len() == 2 => (to_i32(&a[0])?, to_i32(&a[1])?),
                            Value::Object(o) => (
                                to_i32(o.get("min_inclusive").ok_or_else(|| Error("variety".into()))?)?,
                                to_i32(o.get("max_inclusive").ok_or_else(|| Error("variety".into()))?)?,
                            ),
                            _ => return err("invalid range"),
                        };
                        if lo < 1 || hi > 64 || lo > hi {
                            return err("variety out of range");
                        }
                        Ok(list_tag(vec![Tag::Int(lo), Tag::Int(hi)]))
                    }),
                ),
                req("slow_noise", noise_parameters()),
                req("slow_scale", C::FloatMin { min: 0.0, inclusive: false }),
            ];
            f.extend(noise_fields());
            f.push(req("states", states()));
            f
        }
        "minecraft:noise_threshold" => {
            let mut f = noise_fields();
            f.extend([
                req("threshold", C::Float),
                req("high_chance", C::Float),
                req("default_state", C::Custom(block_state_compact)),
                req("low_states", states()),
                req("high_states", states()),
            ]);
            f
        }
        "minecraft:random_block" => vec![req("blocks", C::HolderSet)],
        "minecraft:randomized_int" => {
            vec![req("source", C::Lazy(provider_holder)), req("property", C::Str), req("values", C::Lazy(int_provider))]
        }
        "minecraft:rotated" => vec![req("state", C::Lazy(provider_holder)), opt("direction", C::Enum(DIRECTIONS))],
        "minecraft:rule_based" => vec![
            opt("fallback", C::Lazy(provider_holder)),
            req("rules", list(C::Rec(vec![req("if_true", block_predicate()), req("then", C::Lazy(provider_holder))]))),
        ],
        _ => return None,
    }))
}

/// `BlockStateProvider.DIRECT_CODEC`: a bare `{id, properties}` is a simple provider; typed
/// providers use `{type, ...}`.
fn block_state_provider() -> C {
    C::Custom(|v| {
        if v.get("type").and_then(Value::as_str).map(normalize_id).transpose()?.as_deref() == Some("minecraft:simple") {
            // SimpleStateProvider encodes as the bare FULL_CODEC state
            return block_state_full(v.get("state").ok_or_else(|| Error("simple provider without state".into()))?);
        }
        if v.get("type").is_some() { encode(&C::Dispatch("type", block_state_provider_variant), v) } else { block_state_full(v) }
    })
}
/// `BlockStateProvider.CODEC` (holder): registered provider id or a direct definition.
fn provider_holder() -> C {
    holder_or(C::Lazy(block_state_provider))
}

fn block_transformer() -> C {
    list(C::Rec(vec![
        req("block_state_provider", provider_holder()),
        def("sound", sound_event(), json!("minecraft:intentionally_empty")),
        def("particle", C::Enum(&["none", "scrape", "wax_on", "wax_off"]), json!("none")),
        def("disallowed_faces", list(C::Enum(DIRECTIONS)), json!([])),
        opt("loot", C::Id),
        def("drop_strategy", C::Enum(&["clicked_face", "from_middle"]), json!("from_middle")),
        def("update_from_neighbors", C::Bool, json!(true)),
        def("transform_type", C::Enum(&["single_block", "copper_chest"]), json!("single_block")),
        def("consume_on_use", C::Bool, json!(true)),
        def("item_damage_per_use", C::IntRange(0, i32::MAX), json!(0)),
    ]))
}
