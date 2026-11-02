//! vanilla: ItemStackComponentizationFix (3818.5)

use super::v1_19::java_hash_order;
use crate::Error;
use crate::ident::ensure_namespaced;
use crate::map;
use crate::text::{is_strictly_valid_json, translatable_component};
use crate::value::{Map, Value};

const POTION_HOLDERS: [&str; 4] = ["minecraft:potion", "minecraft:splash_potion", "minecraft:lingering_potion", "minecraft:tipped_arrow"];
const BUCKETED_MOBS: [&str; 6] = [
    "minecraft:pufferfish_bucket",
    "minecraft:salmon_bucket",
    "minecraft:cod_bucket",
    "minecraft:tropical_fish_bucket",
    "minecraft:axolotl_bucket",
    "minecraft:tadpole_bucket",
];
const BUCKETED_MOB_TAGS: [&str; 10] =
    ["NoAI", "Silent", "NoGravity", "Glowing", "Invulnerable", "Health", "Age", "Variant", "HuntingCooldown", "BucketVariantTag"];
const BOOLEAN_PROPERTIES: [&str; 47] = [
    "attached",
    "bottom",
    "conditional",
    "disarmed",
    "drag",
    "enabled",
    "extended",
    "eye",
    "falling",
    "hanging",
    "has_bottle_0",
    "has_bottle_1",
    "has_bottle_2",
    "has_record",
    "has_book",
    "inverted",
    "in_wall",
    "lit",
    "locked",
    "occupied",
    "open",
    "persistent",
    "powered",
    "short",
    "signal_fire",
    "snowy",
    "triggered",
    "unstable",
    "waterlogged",
    "berries",
    "bloom",
    "shrieking",
    "can_summon",
    "up",
    "down",
    "north",
    "east",
    "south",
    "west",
    "slot_0_occupied",
    "slot_1_occupied",
    "slot_2_occupied",
    "slot_3_occupied",
    "slot_4_occupied",
    "slot_5_occupied",
    "cracked",
    "crafting",
];

struct Stack {
    item: String,
    count: i32,
    components: Map,
    remainder: Value,
    tag: Value,
}

impl Stack {
    fn remove_tag(&mut self, k: &str) -> Option<Value> {
        let v = self.tag.get(k).cloned();
        self.tag.remove(k);
        v
    }
    fn set(&mut self, k: &str, v: Value) {
        self.components.insert(k.to_owned(), v);
    }
    fn set_opt(&mut self, k: &str, v: Option<Value>) {
        if let Some(v) = v {
            self.set(k, v);
        }
    }
    fn move_into(&mut self, from: &str, target: &mut Map, to: &str) {
        if let Some(v) = self.remove_tag(from) {
            target.insert(to.to_owned(), v);
        }
    }
    fn move_to_component_default(&mut self, k: &str, ty: &str, default: &Value) {
        if let Some(v) = self.remove_tag(k)
            && !v.same(default)
        {
            self.set(ty, v);
        }
    }
    fn move_to_component(&mut self, k: &str, ty: &str) {
        if let Some(v) = self.remove_tag(k) {
            self.set(ty, v);
        }
    }
    fn fix_sub_tag(&mut self, k: &str, skip_missing: bool, f: impl FnOnce(&mut Stack, Value) -> Result<Value, Error>) -> Result<(), Error> {
        let v = self.tag.get(k).cloned();
        if skip_missing && v.is_none() {
            return Ok(());
        }
        let out = f(self, v.unwrap_or_else(Value::empty_map))?;
        if is_empty_map(&out) {
            self.tag.remove(k);
        } else {
            self.tag.set(k, out);
        }
        Ok(())
    }
    fn is(&self, id: &str) -> bool {
        self.item == id
    }
}

fn is_empty_map(v: &Value) -> bool {
    matches!(v, Value::Compound(m) if m.is_empty())
}

/// `DynamicLike.asList(identity)` / `asStream`: elements of a collection, empty otherwise.
fn elements(v: Option<&Value>) -> Vec<Value> {
    v.and_then(Value::stream).unwrap_or_default()
}

pub fn componentize(v: &mut Value) -> Result<(), Error> {
    // ItemStackData.read
    let (Some(id), Some(count)) = (v.get_str("id").map(str::to_owned), v.get("Count").and_then(Value::as_number)) else {
        return Ok(());
    };
    let mut remainder = v.clone();
    remainder.remove("id");
    remainder.remove("Count");
    let tag = remainder.get("tag").cloned().unwrap_or_else(Value::empty_map);
    remainder.remove("tag");
    let mut s = Stack { item: ensure_namespaced(&id), count: count.int_value(), components: Map::new(), remainder, tag };
    fix_item_stack(&mut s)?;
    // ItemStackData.write
    let mut result = map! { "id" => s.item.clone(), "count" => Value::Int(s.count) };
    if !is_empty_map(&s.tag) {
        s.components.insert("minecraft:custom_data".into(), s.tag.clone());
    }
    if !s.components.is_empty() {
        result.set("components", Value::Compound(std::mem::take(&mut s.components)));
    }
    // mergeRemainder: remainder overlaid with the stack's own fields
    let mut merged = s.remainder;
    match (&mut merged, result) {
        (Value::Compound(m), Value::Compound(r)) => {
            for (k, val) in r {
                m.insert(k, val);
            }
            *v = merged;
        }
        (_, r) => *v = r,
    }
    Ok(())
}

fn fix_item_stack(s: &mut Stack) -> Result<(), Error> {
    let hide = s.remove_tag("HideFlags").and_then(|v| v.as_int()).unwrap_or(0);
    s.move_to_component_default("Damage", "minecraft:damage", &Value::Int(0));
    s.move_to_component_default("RepairCost", "minecraft:repair_cost", &Value::Int(0));
    s.move_to_component("CustomModelData", "minecraft:custom_model_data");
    if let Some(bst) = s.remove_tag("BlockStateTag") {
        s.set("minecraft:block_state", fix_block_state_tag(bst));
    }
    s.move_to_component("EntityTag", "minecraft:entity_data");
    s.fix_sub_tag("BlockEntityTag", false, |s, be| {
        let id = ensure_namespaced(be.get_str("id").unwrap_or(""));
        let be = fix_block_entity_tag(s, be, &id);
        let mut without_id = be.clone();
        without_id.remove("id");
        Ok(if is_empty_map(&without_id) { without_id } else { be })
    })?;
    s.move_to_component("BlockEntityTag", "minecraft:block_entity_data");
    if s.remove_tag("Unbreakable").and_then(|v| v.as_bool()).unwrap_or(false) {
        let mut c = Map::new();
        if hide & 4 != 0 {
            c.insert("show_in_tooltip".into(), Value::bool(false));
        }
        s.set("minecraft:unbreakable", Value::Compound(c));
    }
    fix_enchantments(s, "Enchantments", "minecraft:enchantments", hide & 1 != 0);
    if s.is("minecraft:enchanted_book") {
        fix_enchantments(s, "StoredEnchantments", "minecraft:stored_enchantments", hide & 32 != 0);
    }
    s.fix_sub_tag("display", false, |s, d| Ok(fix_display(s, d, hide)))?;
    fix_predicates(s, "CanDestroy", "minecraft:can_break", hide & 8 != 0)?;
    fix_predicates(s, "CanPlaceOn", "minecraft:can_place_on", hide & 16 != 0)?;
    if let Some(mods) = s.remove_tag("AttributeModifiers") {
        let list: Vec<Value> = elements(Some(&mods)).iter().map(fix_attribute_modifier).collect();
        let mut c = map! { "modifiers" => Value::List(list) };
        if hide & 2 != 0 {
            c.set("show_in_tooltip", Value::bool(false));
        }
        s.set("minecraft:attribute_modifiers", c);
    }
    if let Some(mut trim) = s.remove_tag("Trim") {
        if hide & 128 != 0 {
            trim.set("show_in_tooltip", Value::bool(false));
        }
        s.set("minecraft:trim", trim);
    }
    if hide & 32 != 0 {
        s.set("minecraft:hide_additional_tooltip", Value::empty_map());
    }
    if s.is("minecraft:crossbow") {
        s.remove_tag("Charged");
        s.move_to_component_default("ChargedProjectiles", "minecraft:charged_projectiles", &Value::List(vec![]));
    }
    if s.is("minecraft:bundle") {
        s.move_to_component_default("Items", "minecraft:bundle_contents", &Value::List(vec![]));
    }
    if s.is("minecraft:filled_map") {
        s.move_to_component("map", "minecraft:map_id");
        let decorations = elements(s.remove_tag("Decorations").as_ref());
        let mut out = Map::new();
        for d in &decorations {
            let id = d.get("id").cloned().unwrap_or_else(|| Value::str(""));
            let Value::String(key) = id else {
                return Err(Error::msg("Cannot create map with non-string key"));
            };
            if out.contains_key(&key) {
                continue;
            }
            let value = map! {
                "type" => map_decoration_type(d.get("type").and_then(Value::as_int).unwrap_or(0)),
                "x" => Value::Double(d.get("x").and_then(Value::as_double).unwrap_or(0.0)),
                "z" => Value::Double(d.get("z").and_then(Value::as_double).unwrap_or(0.0)),
                "rotation" => Value::Float(d.get("rot").and_then(Value::as_double).unwrap_or(0.0) as f32),
            };
            out.insert(key, value);
        }
        if !out.is_empty() {
            s.set("minecraft:map_decorations", Value::Compound(out));
        }
    }
    if POTION_HOLDERS.contains(&s.item.as_str()) {
        let mut c = Map::new();
        if let Some(p) = s.remove_tag("Potion").and_then(|p| p.as_str().map(str::to_owned))
            && p != "minecraft:empty"
        {
            c.insert("potion".into(), Value::String(p));
        }
        s.move_into("CustomPotionColor", &mut c, "custom_color");
        s.move_into("custom_potion_effects", &mut c, "custom_effects");
        if !c.is_empty() {
            s.set("minecraft:potion_contents", Value::Compound(c));
        }
    }
    if s.is("minecraft:writable_book")
        && let Some(pages) = book_pages(s)
    {
        s.set("minecraft:writable_book_content", map! { "pages" => pages });
    }
    if s.is("minecraft:written_book") {
        let pages = book_pages(s);
        let title = s.remove_tag("title").and_then(|t| t.as_str().map(str::to_owned)).unwrap_or_default();
        let filtered_title = s.remove_tag("filtered_title").and_then(|t| t.as_str().map(str::to_owned));
        let mut c = Map::new();
        c.insert("title".into(), filtered_text(&title, filtered_title.as_deref()));
        s.move_into("author", &mut c, "author");
        s.move_into("resolved", &mut c, "resolved");
        s.move_into("generation", &mut c, "generation");
        if let Some(p) = pages {
            c.insert("pages".into(), p);
        }
        s.set("minecraft:written_book_content", Value::Compound(c));
    }
    if s.is("minecraft:suspicious_stew") {
        s.move_to_component("effects", "minecraft:suspicious_stew_effects");
    }
    if s.is("minecraft:debug_stick") {
        s.move_to_component("DebugProperty", "minecraft:debug_stick_state");
    }
    if BUCKETED_MOBS.contains(&s.item.as_str()) {
        let mut data = Map::new();
        for k in BUCKETED_MOB_TAGS {
            s.move_into(k, &mut data, k);
        }
        if !data.is_empty() {
            s.set("minecraft:bucket_entity_data", Value::Compound(data));
        }
    }
    if s.is("minecraft:goat_horn") {
        s.move_to_component("instrument", "minecraft:instrument");
    }
    if s.is("minecraft:knowledge_book") {
        s.move_to_component("Recipes", "minecraft:recipes");
    }
    if s.is("minecraft:compass") {
        let pos = s.remove_tag("LodestonePos");
        let dim = s.remove_tag("LodestoneDimension");
        if pos.is_some() || dim.is_some() {
            let tracked = s.remove_tag("LodestoneTracked").and_then(|v| v.as_bool()).unwrap_or(true);
            let mut c = Map::new();
            if let (Some(p), Some(d)) = (pos, dim) {
                c.insert("target".into(), map! { "pos" => p, "dimension" => d });
            }
            if !tracked {
                c.insert("tracked".into(), Value::bool(false));
            }
            s.set("minecraft:lodestone_tracker", Value::Compound(c));
        }
    }
    if s.is("minecraft:firework_rocket") {
        s.fix_sub_tag("Fireworks", true, |s, mut fw| {
            let explosions: Vec<Value> = elements(fw.get("Explosions")).into_iter().map(fix_firework_explosion).collect();
            let flight = fw.get("Flight").and_then(Value::as_int).unwrap_or(0);
            s.set("minecraft:fireworks", map! { "explosions" => Value::List(explosions), "flight_duration" => Value::Byte(flight as i8) });
            fw.remove("Explosions");
            fw.remove("Flight");
            Ok(fw)
        })?;
    }
    if s.is("minecraft:firework_star") {
        s.fix_sub_tag("Explosion", true, |s, mut ex| {
            s.set("minecraft:firework_explosion", fix_firework_explosion(ex.clone()));
            for k in ["Type", "Colors", "FadeColors", "Trail", "Flicker"] {
                ex.remove(k);
            }
            Ok(ex)
        })?;
    }
    if s.is("minecraft:player_head")
        && let Some(owner) = s.remove_tag("SkullOwner")
    {
        s.set("minecraft:profile", fix_profile(&owner));
    }
    Ok(())
}

/// Java `Number.toString` of a boxed NBT number.
fn number_to_string(n: crate::value::Number) -> String {
    use crate::value::Number::*;
    match n {
        Byte(v) => v.to_string(),
        Short(v) => v.to_string(),
        Int(v) => v.to_string(),
        Long(v) => v.to_string(),
        Float(v) => crate::text::java_float_string(v),
        Double(v) => crate::text::java_double_string(v),
    }
}

fn fix_block_state_tag(v: Value) -> Value {
    let Value::Compound(m) = v else { return v };
    let mut out = Map::new();
    for (key, value) in m {
        let nv = if BOOLEAN_PROPERTIES.contains(&key.as_str())
            && let Some(b) = value.as_bool()
        {
            Value::str(if b { "true" } else { "false" })
        } else if let Some(n) = value.as_number() {
            Value::String(number_to_string(n))
        } else {
            value
        };
        out.insert(key, nv);
    }
    Value::Compound(out)
}

fn fix_display(s: &mut Stack, mut d: Value, hide: i32) -> Value {
    if let Some(name) = d.get("Name")
        && is_strictly_valid_json(name)
    {
        let name = name.clone();
        s.set("minecraft:custom_name", name);
    }
    if d.get("Lore").is_some() {
        let lore: Vec<Value> = elements(d.get("Lore")).into_iter().filter(is_strictly_valid_json).collect();
        s.set("minecraft:lore", Value::List(lore));
    }
    let color = d.get("color").and_then(Value::as_int);
    let hide_dye = hide & 64 != 0;
    if color.is_some() || hide_dye {
        let mut c = map! { "rgb" => Value::Int(color.unwrap_or(10511680)) };
        if hide_dye {
            c.set("show_in_tooltip", Value::bool(false));
        }
        s.set("minecraft:dyed_color", c);
    }
    if let Some(loc) = d.get_str("LocName") {
        let t = translatable_component(loc);
        s.set("minecraft:item_name", t);
    }
    if s.is("minecraft:filled_map") {
        s.set_opt("minecraft:map_color", d.get("MapColor").cloned());
        d.remove("MapColor");
    }
    for k in ["Name", "Lore", "color", "LocName"] {
        d.remove(k);
    }
    d
}

fn fix_block_entity_tag(s: &mut Stack, mut be: Value, id: &str) -> Value {
    s.set_opt("minecraft:lock", be.get("Lock").cloned());
    be.remove("Lock");
    if let Some(lt) = be.get("LootTable").cloned() {
        let mut c = map! { "loot_table" => lt };
        let seed = be.get("LootTableSeed").and_then(Value::as_long).unwrap_or(0);
        if seed != 0 {
            c.set("seed", Value::Long(seed));
        }
        s.set("minecraft:container_loot", c);
        be.remove("LootTable");
        be.remove("LootTableSeed");
    }
    match id {
        "minecraft:skull" => {
            s.set_opt("minecraft:note_block_sound", be.get("note_block_sound").cloned());
            be.remove("note_block_sound");
        }
        "minecraft:decorated_pot" => {
            s.set_opt("minecraft:pot_decorations", be.get("sherds").cloned());
            if let Some(item) = be.get("item").cloned() {
                s.set("minecraft:container", Value::List(vec![map! { "slot" => Value::Int(0), "item" => item }]));
            }
            be.remove("sherds");
            be.remove("item");
        }
        "minecraft:banner" => {
            s.set_opt("minecraft:banner_patterns", be.get("patterns").cloned());
            if let Some(b) = be.get("Base").and_then(Value::as_number) {
                s.set("minecraft:base_color", Value::str(super::util::dye_color_name(b.int_value())));
            }
            be.remove("patterns");
            be.remove("Base");
        }
        "minecraft:shulker_box"
        | "minecraft:chest"
        | "minecraft:trapped_chest"
        | "minecraft:furnace"
        | "minecraft:ender_chest"
        | "minecraft:dispenser"
        | "minecraft:dropper"
        | "minecraft:brewing_stand"
        | "minecraft:hopper"
        | "minecraft:barrel"
        | "minecraft:smoker"
        | "minecraft:blast_furnace"
        | "minecraft:campfire"
        | "minecraft:chiseled_bookshelf"
        | "minecraft:crafter" => {
            let items: Vec<Value> = elements(be.get("Items"))
                .into_iter()
                .map(|mut d| {
                    let slot = d.get("Slot").and_then(Value::as_number).map(|n| n.byte_value()).unwrap_or(0) as i32 & 255;
                    d.remove("Slot");
                    map! { "slot" => Value::Int(slot), "item" => d }
                })
                .collect();
            if !items.is_empty() {
                s.set("minecraft:container", Value::List(items));
            }
            be.remove("Items");
        }
        "minecraft:beehive" => {
            s.set_opt("minecraft:bees", be.get("bees").cloned());
            be.remove("bees");
        }
        _ => {}
    }
    be
}

fn fix_enchantments(s: &mut Stack, key: &str, ty: &str, hide: bool) {
    let raw = s.remove_tag(key);
    let list: Vec<(String, i32)> = elements(raw.as_ref())
        .iter()
        .filter_map(|e| {
            let id = e.get_str("id")?.to_owned();
            let lvl = e.get("lvl")?.as_number()?;
            Some((id, lvl.int_value().clamp(0, 255)))
        })
        .filter(|(_, l)| *l > 0)
        .collect();
    if !list.is_empty() || hide {
        let mut levels = Map::new();
        for (id, l) in &list {
            levels.insert(id.clone(), Value::Int(*l));
        }
        let mut c = map! { "levels" => Value::Compound(levels) };
        if hide {
            c.set("show_in_tooltip", Value::bool(false));
        }
        s.set(ty, c);
    }
    if raw.is_some() && list.is_empty() {
        s.set("minecraft:enchantment_glint_override", Value::bool(true));
    }
}

fn fix_predicates(s: &mut Stack, tag: &str, id: &str, hide: bool) -> Result<(), Error> {
    let Some(old) = s.remove_tag(tag) else { return Ok(()) };
    let mut preds = Vec::new();
    for v in elements(Some(&old)) {
        preds.push(match v.as_str() {
            Some(st) => block_state_predicate(st)?,
            None => v,
        });
    }
    let mut c = map! { "predicates" => Value::List(preds) };
    if hide {
        c.set("show_in_tooltip", Value::bool(false));
    }
    s.set(id, c);
    Ok(())
}

/// Java `String.trim`.
fn jtrim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// vanilla: ItemStackComponentizationFix.fixBlockStatePredicate
pub fn block_state_predicate(s: &str) -> Result<Value, Error> {
    let sp = s.find('[');
    let sn = s.find('{');
    let mut end = s.len();
    if let Some(p) = sp {
        end = p;
    }
    if let Some(n) = sn {
        end = end.min(n);
    }
    let mut pred = map! { "blocks" => jtrim(&s[..end]).to_owned() };
    let ep = s.find(']');
    if let (Some(p), Some(e)) = (sp, ep) {
        if e < p + 1 {
            return Err(Error::msg(format!("malformed block predicate {s:?}")));
        }
        let mut props = Map::new();
        for prop in s[p + 1..e].split(',') {
            if let Some(a) = prop.find('=') {
                props.insert(jtrim(&prop[..a]).to_owned(), Value::str(jtrim(&prop[a + 1..])));
            }
        }
        pred.set("state", Value::Compound(props));
    }
    let en = s.find('}');
    if let (Some(n), Some(e)) = (sn, en) {
        if e < n {
            return Err(Error::msg(format!("malformed block predicate {s:?}")));
        }
        pred.set("nbt", Value::str(&s[n..=e]));
    }
    Ok(pred)
}

fn fix_attribute_modifier(input: &Value) -> Value {
    let mut r = map! { "name" => "", "amount" => Value::Double(0.0), "operation" => "add_value" };
    for (from, to) in [("AttributeName", "type"), ("Slot", "slot"), ("UUID", "uuid"), ("Name", "name"), ("Amount", "amount")] {
        if let Some(v) = input.get(from) {
            r.set(to, v.clone());
        }
    }
    if let Some(op) = input.get("Operation") {
        let s = match op.as_int().unwrap_or(0) {
            1 => "add_multiplied_base",
            2 => "add_multiplied_total",
            _ => "add_value",
        };
        r.set("operation", Value::str(s));
    }
    r
}

fn map_decoration_type(id: i32) -> &'static str {
    const NAMES: [&str; 34] = [
        "player",
        "frame",
        "red_marker",
        "blue_marker",
        "target_x",
        "target_point",
        "player_off_map",
        "player_off_limits",
        "mansion",
        "monument",
        "banner_white",
        "banner_orange",
        "banner_magenta",
        "banner_light_blue",
        "banner_yellow",
        "banner_lime",
        "banner_pink",
        "banner_gray",
        "banner_light_gray",
        "banner_cyan",
        "banner_purple",
        "banner_blue",
        "banner_brown",
        "banner_green",
        "banner_red",
        "banner_black",
        "red_x",
        "village_desert",
        "village_plains",
        "village_savanna",
        "village_snowy",
        "village_taiga",
        "jungle_temple",
        "swamp_hut",
    ];
    if (0..34).contains(&id) { NAMES[id as usize] } else { "player" }
}

fn filtered_text(text: &str, filtered: Option<&str>) -> Value {
    let mut p = map! { "raw" => text };
    if let Some(f) = filtered {
        p.set("filtered", Value::str(f));
    }
    p
}

fn book_pages(s: &mut Stack) -> Option<Value> {
    let pages: Vec<String> = elements(s.remove_tag("pages").as_ref()).iter().map(|p| p.as_str().unwrap_or("").to_owned()).collect();
    let filtered: Vec<(String, String)> = match s.remove_tag("filtered_pages") {
        Some(Value::Compound(m)) => m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned())).collect(),
        _ => Vec::new(),
    };
    if pages.is_empty() {
        return None;
    }
    let out = pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let f = filtered.iter().rev().find(|(k, _)| *k == i.to_string()).map(|(_, v)| v.as_str());
            filtered_text(p, f)
        })
        .collect();
    Some(Value::List(out))
}

fn fix_firework_explosion(mut e: Value) -> Value {
    let shape = match e.get("Type").and_then(Value::as_int).unwrap_or(0) {
        1 => "large_ball",
        2 => "star",
        3 => "creeper",
        4 => "burst",
        _ => "small_ball",
    };
    e.set("shape", Value::str(shape));
    e.remove("Type");
    e.rename_field("Colors", "colors");
    e.rename_field("FadeColors", "fade_colors");
    e.rename_field("Trail", "has_trail");
    e.rename_field("Flicker", "has_twinkle");
    e
}

fn valid_player_name(n: &str) -> bool {
    n.encode_utf16().count() <= 16 && !n.encode_utf16().any(|c| c <= 32 || c >= 127)
}

/// vanilla: ItemStackComponentizationFix.fixProfile
pub fn fix_profile(v: &Value) -> Value {
    if let Some(name) = v.as_str() {
        return if valid_player_name(name) {
            map! { "name" => name }
        } else {
            Value::empty_map()
        };
    }
    let name = v.get_str("Name").unwrap_or("").to_owned();
    let id = v.get("Id").cloned();
    let props = fix_profile_properties(v.get("Properties"));
    let mut p = Map::new();
    if valid_player_name(&name) {
        p.insert("name".into(), Value::String(name));
    }
    if let Some(id) = id {
        p.insert("id".into(), id);
    }
    if let Some(props) = props {
        p.insert("properties".into(), props);
    }
    Value::Compound(p)
}

fn fix_profile_properties(v: Option<&Value>) -> Option<Value> {
    let Some(Value::Compound(m)) = v else { return None };
    if m.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for (k, list) in java_hash_order(m) {
        for prop in elements(Some(list)) {
            let mut e = map! { "name" => k.clone(), "value" => prop.get_str("Value").unwrap_or("").to_owned() };
            if let Some(sig) = prop.get_str("Signature") {
                e.set("signature", Value::str(sig));
            }
            out.push(e);
        }
    }
    Some(Value::List(out))
}
