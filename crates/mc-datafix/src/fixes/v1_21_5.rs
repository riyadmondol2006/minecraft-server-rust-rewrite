//! Fixes 4290 - 4314 (1.21.5): text components as NBT, equipment format, ...

use super::util::*;
use crate::engine::{Fix, decodes};
use crate::ident::ensure_namespaced;
use crate::map;
use crate::text::{Json, json_to_value, parse_lenient, to_stable_string, value_to_json};
use crate::types::{T, TypeRef as R};
use crate::value::{Map, Value};

/// Hidden key holding typed fields of an entity as of its last decode. DFU keeps a stale
/// remainder copy of every typed field; fixes that drop a typed field by a type cast
/// (EquipmentFormatFix 4301, AreaEffectCloudCustomParticleFix 4420) leave that copy in the output.
/// Removed before the record leaves the engine.
pub const STALE: &str = "\u{1}mcrs:stale";
const EQUIPMENT_FIELDS: [&str; 4] = ["ArmorItems", "HandItems", "body_armor_item", "saddle"];

/// Called by the read pass for every decoded entity (schema key `key`).
pub fn snapshot_stale(v: &mut Value, key: u32) {
    if key >= 44200 {
        return;
    }
    let aec = crate::engine::choice_key(v).as_deref() == Some("minecraft:area_effect_cloud");
    let Value::Compound(m) = v else { return };
    let mut snap = Map::new();
    if key < 43010 {
        for f in EQUIPMENT_FIELDS {
            if let Some(x) = m.get(f) {
                snap.insert(f.to_owned(), x.clone());
            }
        }
    }
    if aec && let Some(x) = m.get("Particle") {
        snap.insert("Particle".to_owned(), x.clone());
    }
    if snap.is_empty() {
        m.shift_remove(STALE);
    } else {
        m.insert(STALE.to_owned(), Value::Compound(snap));
    }
}

/// Removes `fields` from the snapshot and returns the stale values that were recorded.
fn take_stale(v: &mut Value, fields: &[&str]) -> Map {
    let mut out = Map::new();
    let Some(Value::Compound(snap)) = v.get_mut(STALE) else { return out };
    for f in fields {
        if let Some(x) = snap.shift_remove(*f) {
            out.insert((*f).to_owned(), x);
        }
    }
    if snap.is_empty() {
        v.remove(STALE);
    }
    out
}

/// Removes every snapshot left in `v`.
pub fn strip_snapshots(v: &mut Value) {
    match v {
        Value::Compound(m) => {
            m.shift_remove(STALE);
            m.values_mut().for_each(strip_snapshots);
        }
        Value::List(l) => l.iter_mut().for_each(strip_snapshots),
        _ => {}
    }
}

/// vanilla: NamedEntityConvertUncheckedFix "AreaEffectCloudCustomParticleFix" (4420): the typed
/// `Particle` field is re-keyed to `custom_particle` by the type cast; the stale copy stays.
pub fn aec_custom_particle(v: &mut Value) {
    let stale = take_stale(v, &["Particle"]);
    if let Some(p) = v.remove("Particle") {
        v.set("custom_particle", p);
    }
    for (k, x) in stale {
        v.set(&k, x);
    }
}

/// 4420 when `Particle` did not decode: it stays as it is (the snapshot is dropped).
pub fn aec_custom_particle_untyped(v: &mut Value) {
    take_stale(v, &["Particle"]);
}

pub fn fixes(out: &mut Vec<Fix>) {
    out.push(fix_t(
        k(4290, 0),
        "UnflattenTextComponentFix",
        vec![on(R::TextComponent, |v, cx| {
            if let Some(s) = v.as_str() {
                match parse_lenient(s) {
                    Ok(Json::Null) | Err(_) => {}
                    Ok(j) => {
                        if let Some(n) = json_to_value(&j) {
                            *v = n;
                        }
                    }
                }
            }
            cx.reread(v, R::TextComponent);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4291, 0),
        "LegacyHoverEventFix",
        vec![on(R::TextComponent, |v, cx| {
            let Value::Compound(_) = v else { return Ok(()) };
            let Some(hover) = v.get("hoverEvent").cloned() else { return Ok(()) };
            if hover.get("value").is_none() {
                return Ok(());
            }
            let hover_t = hover_event_type_4290(cx.input);
            let action = if decodes(&hover, &hover_t, cx.input) { hover.get_str("action").unwrap_or("").to_owned() } else { String::new() };
            let mut new = if action == "show_text" {
                let mut h = hover.clone();
                h.rename_field("value", "contents");
                h
            } else {
                let json = to_stable_string(&value_to_json(&hover));
                map! { "action" => "show_text", "contents" => map! { "text" => format!("Legacy hoverEvent: {json}") } }
            };
            cx.read_input_as(&mut new, &hover_t);
            v.set("hoverEvent", new);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4291, 0),
        "TextComponentStringyFlagsFix",
        vec![on(R::TextComponent, |v, _| {
            if !v.is_map() {
                return Ok(());
            }
            for f in ["bold", "italic", "underlined", "strikethrough", "obfuscated"] {
                v.update(f, |x| {
                    if let Some(s) = x.as_str() {
                        *x = Value::bool(s.eq_ignore_ascii_case("true"));
                    }
                });
            }
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4292, 0),
        "TextComponentHoverAndClickEventFix",
        vec![on(R::TextComponent, |v, cx| {
            if !v.is_map() {
                return Ok(());
            }
            let hover_t = hover_event_type_4290(cx.input);
            let has_hover = v.get("hoverEvent").is_some_and(|h| decodes(h, &hover_t, cx.input));
            let has_click = v.get("clickEvent").is_some();
            if !has_hover && !has_click {
                return Ok(());
            }
            if let Some(h) = v.remove("hoverEvent") {
                v.set("hover_event", fix_hover_event(h));
            }
            if let Some(c) = v.remove("clickEvent")
                && let Some(c) = fix_click_event(c)
            {
                v.set("click_event", c);
            }
            cx.reread(v, R::TextComponent);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4293, 0),
        "DropChancesFormatFix",
        vec![on(R::Entity, |v, _| {
            let parse = |x: Option<&Value>| -> Vec<f32> {
                x.and_then(Value::stream).unwrap_or_default().iter().map(|d| d.as_float().unwrap_or(0.085)).collect()
            };
            let armor = parse(v.get("ArmorDropChances"));
            let hand = parse(v.get("HandDropChances"));
            let body = v.get("body_armor_drop_chance").and_then(Value::as_float).unwrap_or(0.085);
            v.remove("ArmorDropChances");
            v.remove("HandDropChances");
            v.remove("body_armor_drop_chance");
            let mut chances = Map::new();
            for (names, list) in [(&["feet", "legs", "chest", "head"][..], &armor), (&["mainhand", "offhand"][..], &hand)] {
                for (i, n) in names.iter().enumerate() {
                    if let Some(c) = list.get(i)
                        && *c != 0.085
                    {
                        chances.insert((*n).to_owned(), Value::Float(*c));
                    }
                }
            }
            if body != 0.085 {
                chances.insert("body".into(), Value::Float(body));
            }
            if !chances.is_empty() {
                v.set("drop_chances", Value::Compound(chances));
            }
            Ok(())
        })],
    ));
    out.push(legacy_block_property(
        k(4294, 0),
        "CreakingHeartBlockStateFix",
        "minecraft:creaking_heart",
        "active",
        "creaking_heart_state",
        |s| {
            if s == "true" { "awake".into() } else { "uprooted".into() }
        },
    ));
    out.push(fix(
        k(4296, 0),
        "AreaEffectCloudDurationScaleFix",
        vec![on_named(R::Entity, "minecraft:area_effect_cloud", |v, _| {
            v.set("potion_duration_scale", Value::Float(0.25));
            Ok(())
        })],
    ));
    out.push(fix(k(4297, 0), "ForcedChunkToTicketFix", vec![on(R::SavedDataTickets, |v, _| {
        v.update("data", |d| {
            if let Some(forced) = d.remove("Forced") {
                let longs: Vec<i64> = long_stream(&forced);
                let tickets = longs
                    .into_iter()
                    .map(|l| map! { "type" => "minecraft:forced", "level" => Value::Int(31), "ticks_left" => Value::Long(0), "chunk_pos" => Value::Long(l) })
                    .collect();
                d.set("tickets", Value::List(tickets));
            }
        });
        Ok(())
    })]));
    out.push(super::variants::entity_spawner_item_variant_component_fix(k(4299, 0)));
    out.push(fix_t(
        k(4300, 0),
        "SaddleEquipmentSlotFix",
        vec![on(R::Entity, |v, cx| {
            const WITH_ITEM: [&str; 8] = [
                "minecraft:horse",
                "minecraft:skeleton_horse",
                "minecraft:zombie_horse",
                "minecraft:donkey",
                "minecraft:mule",
                "minecraft:camel",
                "minecraft:llama",
                "minecraft:trader_llama",
            ];
            let id = crate::engine::choice_key(v).unwrap_or_default();
            if WITH_ITEM.contains(&id.as_str()) {
                if v.get("SaddleItem").is_some() {
                    v.rename_field("SaddleItem", "saddle");
                    saddle_drop_chance(v);
                }
            } else if id == "minecraft:pig" || id == "minecraft:strider" {
                let has = as_bool_or(v.get("Saddle"), false);
                v.remove("Saddle");
                if has {
                    v.set("saddle", map! { "id" => "minecraft:saddle", "count" => Value::Int(1) });
                    saddle_drop_chance(v);
                }
            } else {
                return Ok(());
            }
            cx.reread(v, R::Entity);
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4301, 0),
        "EquipmentFormatFix",
        vec![on(R::EntityEquipment, |v, cx| {
            equipment_format(v, cx);
            Ok(())
        })],
    ));
    out.push(add_choices(k(4302, 0), "Added Test and Test Instance Block Entities", R::BlockEntity));
    out.push(fix(
        k(4303, 0),
        "EntityFallDistanceFloatToDoubleFixForentity",
        vec![on(R::Entity, |v, _| {
            fall_distance(v);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4303, 0),
        "EntityFallDistanceFloatToDoubleFixForplayer",
        vec![on(R::Player, |v, _| {
            fall_distance(v);
            Ok(())
        })],
    ));
    out.push(legacy_block_property(k(4305, 0), "rename test block mode", "minecraft:test_block", "test_block_mode", "mode", |s| {
        s.to_owned()
    }));
    out.push(fix_t(
        k(4306, 0),
        "ThrownPotionSplitFix",
        vec![on_named(R::Entity, "minecraft:potion", |v, cx| {
            let item_t = T::Ref(R::ItemStack);
            let item_id = v
                .get("Item")
                .filter(|i| decodes(i, &item_t, cx.input))
                .and_then(|i| i.get_str("id"))
                .map(ensure_namespaced)
                .unwrap_or_default();
            let new = if item_id == "minecraft:lingering_potion" { "minecraft:lingering_potion" } else { "minecraft:splash_potion" };
            v.set("id", Value::str(new));
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4307, 0),
        "TooltipDisplayComponentFix",
        vec![on(R::DataComponents, |v, cx| {
            tooltip_display(v, cx);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4309, 0),
        "RaidRenamesDataFix",
        vec![on(R::SavedDataRaids, |v, _| {
            v.update("data", |d| {
                if let Some(raids) = d.remove("Raids") {
                    let l: Vec<Value> = raids.stream().unwrap_or_default().into_iter().map(fix_raid).collect();
                    d.set("raids", Value::List(l));
                }
                d.rename_field("Tick", "tick");
                d.rename_field("NextAvailableID", "next_id");
            });
            Ok(())
        })],
    ));
    out.push(fix(
        k(4309, 0),
        "ChunkTicketUnpackPosFix",
        vec![on(R::SavedDataTickets, |v, _| {
            v.update("data", |d| {
                d.update("tickets", |t| {
                    let mut l = t.stream().unwrap_or_default();
                    for ticket in &mut l {
                        ticket.update("chunk_pos", |p| {
                            let key = p.as_long().unwrap_or(0);
                            let x = (key as u64 & 0xffff_ffff) as u32 as i32;
                            let z = ((key as u64 >> 32) & 0xffff_ffff) as u32 as i32;
                            *p = Value::IntArray(vec![x, z]);
                        });
                    }
                    *t = Value::List(l);
                })
            });
            Ok(())
        })],
    ));
    out.push(advancements_rename(
        k(4311, 0),
        "Use lodestone category change",
        renamer1("minecraft:nether/use_lodestone", "minecraft:adventure/use_lodestone"),
    ));
    out.push(fix_t(
        k(4312, 0),
        "Player Equipment Fix",
        vec![on(R::Player, |v, cx| {
            let mut equipment = Map::new();
            v.update("Inventory", |inv| {
                let l = inv.stream().unwrap_or_default();
                let mut keep = Vec::new();
                for item in l {
                    let slot = item.get("Slot").and_then(Value::as_int).unwrap_or(-1);
                    let name = match slot {
                        100 => Some("feet"),
                        101 => Some("legs"),
                        102 => Some("chest"),
                        103 => Some("head"),
                        -106 => Some("offhand"),
                        _ => None,
                    };
                    match name {
                        Some(n) => {
                            let mut it = item.clone();
                            it.remove("Slot");
                            equipment.insert(n.to_owned(), it);
                        }
                        None => keep.push(item),
                    }
                }
                *inv = Value::List(keep);
            });
            v.set("equipment", Value::Compound(equipment));
            cx.reread(v, R::Player);
            Ok(())
        })],
    ));
    out.push(super::blockpos_inline::inline_block_pos_format_fix(k(4314, 0)));
}

fn long_stream(v: &Value) -> Vec<i64> {
    match v {
        Value::LongArray(a) => a.clone(),
        _ => {
            let els = v.stream().unwrap_or_default();
            if els.iter().all(Value::is_number) { els.iter().filter_map(Value::as_long).collect() } else { Vec::new() }
        }
    }
}

fn saddle_drop_chance(v: &mut Value) {
    let mut dc = v.get("drop_chances").cloned().unwrap_or_else(Value::empty_map);
    dc.set("saddle", Value::Float(2.0));
    v.set("drop_chances", dc);
}

fn fall_distance(v: &mut Value) {
    if let Some(f) = v.remove("FallDistance") {
        v.set("fall_distance", Value::Double(f.as_float().unwrap_or(0.0) as f64));
    }
}

/// The `hoverEvent` template of the V4290 text component.
fn hover_event_type_4290(s: &crate::schema::Schema) -> T {
    if let T::Or(_, full) = s.template(R::TextComponent)
        && let T::And(parts) = &**full
    {
        for p in parts {
            if let T::Opt("hoverEvent", h) = p {
                return (**h).clone();
            }
        }
    }
    T::Remainder
}

fn copy_fields(target: &mut Value, source: &Value, fields: &[&str]) {
    for f in fields {
        if let Some(x) = source.get(f) {
            target.set(f, x.clone());
        }
    }
}

fn fix_hover_event(mut h: Value) -> Value {
    match h.get_str("action").unwrap_or("") {
        "show_text" => h.rename_field("contents", "value"),
        "show_item" => {
            let contents = h.get("contents").cloned().unwrap_or_else(Value::empty_map);
            h.remove("contents");
            copy_fields(&mut h, &contents, &["id", "count", "components"]);
        }
        "show_entity" => {
            let contents = h.get("contents").cloned().unwrap_or_else(Value::empty_map);
            h.remove("contents");
            copy_fields(&mut h, &contents, &["id", "type", "name"]);
            h.rename_field("id", "uuid");
            h.rename_field("type", "id");
        }
        _ => {}
    }
    h
}

fn fix_click_event(mut c: Value) -> Option<Value> {
    let action = c.get_str("action").unwrap_or("").to_owned();
    let value = c.get_str("value").unwrap_or("").to_owned();
    match action.as_str() {
        "open_url" => {
            if !valid_uri(&value) {
                return None;
            }
            c.rename_field("value", "url");
        }
        "open_file" => c.rename_field("value", "path"),
        "run_command" | "suggest_command" => {
            if !value.chars().all(|ch| ch != '\u{a7}' && ch >= ' ' && ch != '\u{7f}') {
                return None;
            }
            c.rename_field("value", "command");
        }
        "change_page" => {
            let old = c.get("value").and_then(|x| match x.as_number() {
                Some(n) => Some(n.int_value()),
                None => x.as_str().unwrap_or("").parse::<i32>().ok(),
            })?;
            c.remove("value");
            c.set("page", Value::Int(old.max(1)));
        }
        _ => {}
    }
    Some(c)
}

/// `new java.net.URI(s)` succeeds and the scheme is http(s).
fn valid_uri(s: &str) -> bool {
    let Some(colon) = s.find(':') else { return false };
    let scheme = &s[..colon];
    let mut sc = scheme.chars();
    if !sc.next().is_some_and(|c| c.is_ascii_alphabetic()) || !sc.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return false;
    }
    let lower = scheme.to_ascii_lowercase();
    if lower != "http" && lower != "https" {
        return false;
    }
    let rest = &s[colon + 1..];
    if rest.is_empty() {
        return false;
    }
    if let Some(auth) = rest.strip_prefix("//") {
        let end = auth.find(['/', '?', '#']).unwrap_or(auth.len());
        if end == 0 && auth.len() == end {
            return false; // "http://" : expected authority
        }
    }
    let b: Vec<char> = rest.chars().collect();
    let mut hashes = 0;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            '%' => {
                if !(b.get(i + 1).is_some_and(|x| x.is_ascii_hexdigit()) && b.get(i + 2).is_some_and(|x| x.is_ascii_hexdigit())) {
                    return false;
                }
                i += 3;
                continue;
            }
            '#' => hashes += 1,
            ' ' | '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}' | '[' | ']' => return false,
            c if (c as u32) < 0x20 || c as u32 == 0x7f => return false,
            c if !c.is_ascii() && (c.is_whitespace() || c.is_control()) => return false,
            _ => {}
        }
        if hashes > 1 {
            return false;
        }
        i += 1;
    }
    true
}

/// vanilla: LegacyBlockPropertyRenameAndFix (via LegacyAbstractBlockPropertyFix)
fn legacy_block_property(
    key: u32,
    name: &'static str,
    block: &'static str,
    old: &'static str,
    new: &'static str,
    f: fn(&str) -> String,
) -> Fix {
    fix(
        key,
        name,
        vec![on(R::BlockState, move |v, _| {
            if v.get_str("Name").map(ensure_namespaced).as_deref() == Some(block) {
                v.update("Properties", |p| {
                    if let Some(x) = p.remove(old) {
                        let s = f(x.as_str().unwrap_or(""));
                        p.set(new, Value::String(s));
                    }
                });
            }
            Ok(())
        })],
    )
}

/// vanilla: AdvancementsRenameFix
pub fn advancements_rename(key: u32, name: &'static str, r: Renamer) -> Fix {
    fix(
        key,
        name,
        vec![on(R::Advancements, move |v, _| {
            rename_keys(v, |k| r(k));
            Ok(())
        })],
    )
}

fn equipment_format(v: &mut Value, cx: &crate::engine::Cx) {
    let Value::Compound(_) = v else { return };
    let list_t = crate::types::list(T::Ref(R::ItemStack));
    let item_t = T::Ref(R::ItemStack);
    let typed_list = |v: &Value, f: &str| -> Vec<Value> {
        match v.get(f) {
            Some(l) if decodes(l, &list_t, cx.input) => l.stream().unwrap_or_default(),
            _ => Vec::new(),
        }
    };
    let armor = typed_list(v, "ArmorItems");
    let hand = typed_list(v, "HandItems");
    let pick = |l: &[Value], i: usize| -> Option<Value> {
        let it = l.get(i)?;
        // a stack without a typed id is a placeholder
        if it.get("id").is_some_and(Value::is_string) { Some(it.clone()) } else { None }
    };
    let single = |f: &str| -> Option<Value> {
        let it = v.get(f).filter(|x| decodes(x, &item_t, cx.input))?;
        if it.get("id").is_some_and(Value::is_string) { Some(it.clone()) } else { None }
    };
    let slots = [
        ("mainhand", pick(&hand, 0)),
        ("offhand", pick(&hand, 1)),
        ("feet", pick(&armor, 0)),
        ("legs", pick(&armor, 1)),
        ("chest", pick(&armor, 2)),
        ("head", pick(&armor, 3)),
        ("body", single("body_armor_item")),
        ("saddle", single("saddle")),
    ];
    // the typed fields are consumed; what remains is the stale remainder copy
    let stale = take_stale(v, &EQUIPMENT_FIELDS);
    for f in EQUIPMENT_FIELDS {
        v.remove(f);
    }
    for (k, x) in stale {
        v.set(&k, x);
    }
    if slots.iter().any(|(_, x)| x.is_some()) {
        let mut eq = Map::new();
        for (n, x) in slots {
            if let Some(x) = x {
                eq.insert(n.to_owned(), x);
            }
        }
        v.set("equipment", Value::Compound(eq));
    }
}

fn tooltip_display(v: &mut Value, cx: &crate::engine::Cx) {
    let mut hidden: Vec<String> = Vec::new();
    let add = |h: &mut Vec<String>, s: &str| {
        if !h.iter().any(|x| x == s) {
            h.push(s.to_owned());
        }
    };
    let pred_t = |s: &crate::schema::Schema, id: &str| -> Option<T> {
        if let T::And(parts) = s.template(R::DataComponents) {
            for p in parts {
                if let T::Opt(n, t) = p
                    && *n == id
                {
                    return Some((**t).clone());
                }
            }
        }
        None
    };
    for id in ["minecraft:can_place_on", "minecraft:can_break"] {
        let Some(t) = pred_t(cx.input, id) else { continue };
        if let Some(c) = v.get_mut(id)
            && decodes(c, &t, cx.input)
        {
            if let Some(p) = c.get("predicates").cloned() {
                if !as_bool_or(c.get("show_in_tooltip"), true) {
                    add(&mut hidden, id);
                }
                *c = p;
            }
            if let Some(nt) = pred_t(&cx.output, id) {
                cx.read_as(c, &nt);
            }
        }
    }
    let mut simple = |v: &mut Value, id: &str, unwrap: Option<&str>| {
        v.update(id, |c| {
            if !as_bool_or(c.get("show_in_tooltip"), true) {
                add(&mut hidden, id);
            }
            c.remove("show_in_tooltip");
            if let Some(f) = unwrap
                && let Some(inner) = c.get(f).cloned()
            {
                *c = inner;
            }
        });
    };
    simple(v, "minecraft:trim", None);
    simple(v, "minecraft:unbreakable", None);
    simple(v, "minecraft:dyed_color", Some("rgb"));
    simple(v, "minecraft:attribute_modifiers", Some("modifiers"));
    simple(v, "minecraft:enchantments", Some("levels"));
    simple(v, "minecraft:stored_enchantments", Some("levels"));
    simple(v, "minecraft:jukebox_playable", Some("song"));
    let hide_tooltip = v.remove("minecraft:hide_tooltip").is_some();
    let hide_additional = v.remove("minecraft:hide_additional_tooltip").is_some();
    if hide_additional {
        for id in [
            "minecraft:banner_patterns",
            "minecraft:bees",
            "minecraft:block_entity_data",
            "minecraft:block_state",
            "minecraft:bundle_contents",
            "minecraft:charged_projectiles",
            "minecraft:container",
            "minecraft:container_loot",
            "minecraft:firework_explosion",
            "minecraft:fireworks",
            "minecraft:instrument",
            "minecraft:map_id",
            "minecraft:painting/variant",
            "minecraft:pot_decorations",
            "minecraft:potion_contents",
            "minecraft:tropical_fish/pattern",
            "minecraft:written_book_content",
        ] {
            if v.get(id).is_some() {
                add(&mut hidden, id);
            }
        }
    }
    if hidden.is_empty() && !hide_tooltip {
        return;
    }
    let ordered = java_hash_set_order(&hidden);
    v.set(
        "minecraft:tooltip_display",
        map! { "hide_tooltip" => Value::bool(hide_tooltip), "hidden_components" => Value::List(ordered.into_iter().map(Value::String).collect()) },
    );
}

/// Iteration order of a Java `HashSet<String>` filled in `items` order.
pub fn java_hash_set_order(items: &[String]) -> Vec<String> {
    let mut cap = 16usize;
    // HashMap resizes when size exceeds 0.75 * capacity
    while items.len() > cap * 3 / 4 {
        cap *= 2;
    }
    let mut e: Vec<(usize, usize, &String)> = items
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let h = super::v1_19::java_string_hash(s);
            let h = h ^ (h >> 16);
            ((h as usize) & (cap - 1), i, s)
        })
        .collect();
    e.sort_by_key(|(b, i, _)| (*b, *i));
    e.into_iter().map(|(_, _, s)| s.clone()).collect()
}

fn fix_raid(mut r: Value) -> Value {
    fix_inline_block_pos(&mut r, "CX", "CY", "CZ", "center");
    for (a, b) in [
        ("Id", "id"),
        ("Started", "started"),
        ("Active", "active"),
        ("TicksActive", "ticks_active"),
        ("BadOmenLevel", "raid_omen_level"),
        ("GroupsSpawned", "groups_spawned"),
        ("PreRaidTicks", "cooldown_ticks"),
        ("PostRaidTicks", "post_raid_ticks"),
        ("TotalHealth", "total_health"),
        ("NumGroups", "group_count"),
        ("Status", "status"),
        ("HeroesOfTheVillage", "heroes_of_the_village"),
    ] {
        r.rename_field(a, b);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uris() {
        assert!(valid_uri("https://example.com/a?b=c#d"));
        assert!(valid_uri("HTTP://x"));
        assert!(!valid_uri("ftp://x"));
        assert!(!valid_uri("https://"));
        assert!(!valid_uri("https://a b"));
        assert!(!valid_uri("example.com"));
        assert!(!valid_uri("http:"));
    }
}
