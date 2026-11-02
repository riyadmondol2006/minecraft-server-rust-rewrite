//! Per-type data component codecs: persistent NBT (`Codec` + `NbtOps`) ⇄ network bytes
//! (`StreamCodec`). Ported from `net.minecraft.core.component.DataComponents` and the component
//! records' codecs. Types without an entry here are preserved opaquely (see `item/mod.rs`).
//!
//! OWNERSHIP: agent C. Adding a codec = one `codec_of` arm + (if new) a `Codec` variant with its
//! two conversion functions + a round-trip unit test.

use mc_nbt::{Compound, List, Tag};
use mc_protocol::codec::{Reader, WriteExt};

/// Registry id lookups needed by component codecs (holders are sent as registry ids).
pub trait Registries {
    fn id(&self, registry: &str, name: &str) -> Option<i32>;
    fn name(&self, registry: &str, id: i32) -> Option<String>;
}

/// Static registries only (enough for tests and for components that need no dynamic registry).
pub struct StaticRegistries;

impl Registries for StaticRegistries {
    fn id(&self, registry: &str, name: &str) -> Option<i32> {
        mc_data::registry::by_name(registry)?.id_of(name).map(|v| v as i32)
    }
    fn name(&self, registry: &str, id: i32) -> Option<String> {
        mc_data::registry::by_name(registry)?.name_of(u32::try_from(id).ok()?).map(str::to_owned)
    }
}

impl Registries for crate::data::GameData {
    fn id(&self, registry: &str, name: &str) -> Option<i32> {
        match mc_data::registry::by_name(registry) {
            Some(r) => r.id_of(name).map(|v| v as i32),
            None => crate::data::GameData::id(self, registry, &mc_registry::qualified(name)),
        }
    }
    fn name(&self, registry: &str, id: i32) -> Option<String> {
        match mc_data::registry::by_name(registry) {
            Some(r) => r.name_of(u32::try_from(id).ok()?).map(str::to_owned),
            None => self.name_of(registry, id).map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CodecError {
    /// No codec for this component type yet.
    Unimplemented,
    Invalid(String),
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CodecError::Unimplemented => write!(f, "unimplemented codec"),
            CodecError::Invalid(e) => write!(f, "{e}"),
        }
    }
}

fn invalid(e: impl Into<String>) -> CodecError {
    CodecError::Invalid(e.into())
}

/// The network/persistent shape of a component type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    /// No explicit network codec: the network form is the persistent value as network NBT
    /// (`ByteBufCodecs.fromCodecWithRegistries`); also text components (`ComponentSerialization`).
    Nbt,
    /// NBT Int ⇄ VarInt
    VarInt,
    /// NBT Int ⇄ 4-byte int
    Int,
    /// `Unit` (`{}`) ⇄ nothing
    Unit,
    /// NBT Byte (0/1) ⇄ bool
    Bool,
    /// NBT Float ⇄ float
    Float,
    /// NBT String (identifier/string) ⇄ UTF-8 string
    Str,
    /// `ItemLore`: list of text components ⇄ list(256) of NBT
    Lore,
    /// enum by name ⇄ varint id (`ByIdMap`)
    Enum(&'static [&'static str]),
    /// `ItemEnchantments`: {name: level} ⇄ map(holder id, varint)
    Enchantments,
    /// `BlockItemStateProperties`: {k: v} ⇄ map(string, string)
    StringMap,
    /// `TypedEntityData`: {id, ...} ⇄ registry id + compound (without `id`)
    TypedData(&'static str),
    /// `ItemContainerContents`: [{slot, item}] ⇄ list(256) of optional templates
    Container,
    /// `BundleContents` / `ChargedProjectiles`: [template] ⇄ list of templates
    TemplateList,
    /// `TooltipDisplay`
    TooltipDisplay,
    /// `CustomModelData`
    CustomModelData,
    /// `PotionContents`
    PotionContents,
    /// `SuspiciousStewEffects` (list of {mob effect holder, duration})
    StewEffects,
    /// Network-only (transient) component with a VarInt value
    TransientVarInt,
    /// Network-only (transient) unit component
    TransientUnit,
}

const RARITY: &[&str] = &["common", "uncommon", "rare", "epic"];
/// vanilla: DyeColor ids
pub const DYE_COLORS: &[&str] = &[
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// Codec of a component type (by registry name); `None` = not implemented (opaque).
pub fn codec_of(name: &str) -> Option<Codec> {
    use Codec::*;
    Some(match name.strip_prefix("minecraft:")? {
        "custom_data"
        | "intangible_projectile"
        | "map_decorations"
        | "debug_stick_state"
        | "recipes"
        | "container_loot"
        | "bucket_entity_data"
        | "custom_name"
        | "item_name" => Nbt,
        "max_stack_size" | "max_damage" | "damage" | "repair_cost" | "map_id" | "ominous_bottle_amplifier" => VarInt,
        "dyed_color" => Int,
        "unbreakable" | "glider" | "waxed" => Unit,
        "enchantment_glint_override" => Bool,
        "minimum_attack_charge" | "potion_duration_scale" => Float,
        "item_model" | "tooltip_style" | "note_block_sound" => Str,
        "lore" => Lore,
        "rarity" => Enum(RARITY),
        "dye"
        | "base_color"
        | "wolf/collar"
        | "cat/collar"
        | "sheep/color"
        | "shulker/color"
        | "tropical_fish/base_color"
        | "tropical_fish/pattern_color"
        | "cushion/color" => Enum(DYE_COLORS),
        "enchantments" | "stored_enchantments" => Enchantments,
        "block_state" => StringMap,
        "entity_data" => TypedData("minecraft:entity_type"),
        "block_entity_data" => TypedData("minecraft:block_entity_type"),
        "container" => Container,
        "bundle_contents" | "charged_projectiles" => TemplateList,
        "tooltip_display" => TooltipDisplay,
        "custom_model_data" => CustomModelData,
        "potion_contents" => PotionContents,
        "suspicious_stew_effects" => StewEffects,
        "additional_trade_cost" => TransientVarInt,
        "creative_slot_lock" => TransientUnit,
        _ => return None,
    })
}

/// vanilla `DataComponentType.isTransient` (no persistent codec).
pub fn is_transient(name: &str) -> bool {
    matches!(name, "minecraft:creative_slot_lock" | "minecraft:map_post_processing" | "minecraft:additional_trade_cost")
}

fn codec_by_id(type_id: i32) -> Result<(Codec, &'static str), CodecError> {
    let name = super::component_type_name(type_id).ok_or_else(|| invalid(format!("unknown component type {type_id}")))?;
    codec_of(name).map(|c| (c, name)).ok_or(CodecError::Unimplemented)
}

/// Persistent value → network bytes (non-delimited, as inside `OPTIONAL_STREAM_CODEC`).
pub fn nbt_to_net(type_id: i32, value: &Tag, reg: &dyn Registries) -> Result<Vec<u8>, CodecError> {
    let (codec, _) = codec_by_id(type_id)?;
    let mut w = Vec::new();
    encode(codec, value, reg, &mut w)?;
    Ok(w)
}

/// Network bytes → persistent value. `Ok(None)` for transient components (nothing to save).
pub fn net_to_nbt(type_id: i32, data: &[u8], reg: &dyn Registries) -> Result<Option<Tag>, CodecError> {
    let (codec, name) = codec_by_id(type_id)?;
    if is_transient(name) {
        return Ok(None);
    }
    let mut r = Reader::new(data);
    let t = decode(codec, &mut r, reg)?;
    if !r.is_empty() {
        return Err(invalid(format!("{} trailing bytes in {name}", r.remaining())));
    }
    Ok(Some(t))
}

/// Read one non-delimited component value of `type_id` (needed to parse
/// `OPTIONAL_STREAM_CODEC` stacks); returns its raw bytes.
pub fn read_raw(type_id: i32, r: &mut Reader<'_>, reg: &dyn Registries) -> Result<Vec<u8>, CodecError> {
    let (codec, _) = codec_by_id(type_id)?;
    let start = r.peek_rest();
    decode(codec, r, reg)?;
    let used = start.len() - r.peek_rest().len();
    Ok(start[..used].to_vec())
}

fn pe(e: mc_protocol::ProtoError) -> CodecError {
    invalid(e.to_string())
}

fn as_int(t: &Tag) -> Result<i32, CodecError> {
    t.as_i32().ok_or_else(|| invalid("expected an int"))
}

fn as_str(t: &Tag) -> Result<&str, CodecError> {
    t.as_str().ok_or_else(|| invalid("expected a string"))
}

fn list_elems(t: &Tag) -> Result<Vec<Tag>, CodecError> {
    match t {
        Tag::List(l) => Ok(l.iter().map(super::unwrap_list_element).collect()),
        Tag::IntArray(v) => Ok(v.iter().map(|i| Tag::Int(*i)).collect()),
        Tag::ByteArray(v) => Ok(v.iter().map(|i| Tag::Byte(*i)).collect()),
        Tag::LongArray(v) => Ok(v.iter().map(|i| Tag::Long(*i)).collect()),
        _ => Err(invalid("expected a list")),
    }
}

fn read_nbt(r: &mut Reader<'_>) -> Result<Tag, CodecError> {
    r.nbt().map_err(pe)?.ok_or_else(|| invalid("empty NBT where a value is required"))
}

/// NbtOps.createList: homogeneous numeric lists become arrays, mixed lists get wrapped.
fn make_list(tags: Vec<Tag>) -> Tag {
    Tag::List(List::from_tags(tags))
}

fn encode(codec: Codec, v: &Tag, reg: &dyn Registries, w: &mut Vec<u8>) -> Result<(), CodecError> {
    match codec {
        Codec::Nbt => w.put_nbt(v),
        Codec::VarInt | Codec::TransientVarInt => w.put_varint(as_int(v)?),
        Codec::Int => w.put_i32(as_int(v)?),
        Codec::Unit | Codec::TransientUnit => {}
        Codec::Bool => w.put_bool(v.as_bool().ok_or_else(|| invalid("expected a boolean"))?),
        Codec::Float => w.put_f32(v.as_f64().ok_or_else(|| invalid("expected a float"))? as f32),
        Codec::Str => w.put_str(as_str(v)?),
        Codec::Lore => {
            let lines = list_elems(v)?;
            if lines.len() > 256 {
                return Err(invalid("lore longer than 256 lines"));
            }
            w.put_varint(lines.len() as i32);
            for l in &lines {
                w.put_nbt(l);
            }
        }
        Codec::Enum(names) => {
            let n = as_str(v)?;
            let i = names.iter().position(|x| *x == n).ok_or_else(|| invalid(format!("unknown value {n}")))?;
            w.put_varint(i as i32);
        }
        Codec::StewEffects => {
            // SuspiciousStewEffects.Entry: MobEffect holder (static registry id), VarInt duration
            let l = v.as_list().ok_or_else(|| invalid("expected a list"))?;
            let entries = l.as_compounds();
            w.put_varint(entries.len() as i32);
            for e in entries {
                let id = e.get("id").and_then(|t| t.as_str()).ok_or_else(|| invalid("missing id"))?;
                let eid = mc_data::registries::MOB_EFFECT
                    .id_of(&mc_registry::qualified(id))
                    .ok_or_else(|| invalid(format!("unknown mob effect {id}")))?;
                w.put_varint(eid as i32);
                w.put_varint(e.get("duration").map(as_int).transpose()?.unwrap_or(160));
            }
        }
        Codec::Enchantments => {
            let c = v.as_compound().ok_or_else(|| invalid("expected a compound"))?;
            w.put_varint(c.len() as i32);
            for (k, lvl) in c {
                let id = reg
                    .id("minecraft:enchantment", &mc_registry::qualified(k))
                    .ok_or_else(|| invalid(format!("unknown enchantment {k}")))?;
                w.put_varint(id);
                w.put_varint(as_int(lvl)?);
            }
        }
        Codec::StringMap => {
            let c = v.as_compound().ok_or_else(|| invalid("expected a compound"))?;
            w.put_varint(c.len() as i32);
            for (k, s) in c {
                w.put_str(k);
                w.put_str(as_str(s)?);
            }
        }
        Codec::TypedData(registry) => {
            let c = v.as_compound().ok_or_else(|| invalid("expected a compound"))?;
            let id = c.get("id").and_then(|t| t.as_str()).ok_or_else(|| invalid("missing id"))?;
            let rid = reg.id(registry, &mc_registry::qualified(id)).ok_or_else(|| invalid(format!("unknown {registry} {id}")))?;
            w.put_varint(rid);
            let mut data = c.clone();
            data.shift_remove("id");
            w.put_nbt(&Tag::Compound(data));
        }
        Codec::Container => {
            // ItemContainerContents.fromSlots: list sized to the highest slot + 1
            let entries = list_elems(v)?;
            let mut slots: Vec<Option<&Compound>> = Vec::new();
            for e in &entries {
                let c = e.as_compound().ok_or_else(|| invalid("expected a slot compound"))?;
                let slot = c.get("slot").and_then(|t| t.as_i32()).ok_or_else(|| invalid("missing slot"))?;
                if !(0..256).contains(&slot) {
                    return Err(invalid("container slot out of range"));
                }
                let item = c.get("item").and_then(|t| t.as_compound()).ok_or_else(|| invalid("missing item"))?;
                if slots.len() <= slot as usize {
                    slots.resize(slot as usize + 1, None);
                }
                slots[slot as usize] = Some(item);
            }
            w.put_varint(slots.len() as i32);
            for s in slots {
                match s {
                    None => w.put_bool(false),
                    Some(t) => {
                        w.put_bool(true);
                        encode_template(&Tag::Compound(t.clone()), reg, w)?;
                    }
                }
            }
        }
        Codec::TemplateList => {
            let items = list_elems(v)?;
            w.put_varint(items.len() as i32);
            for it in &items {
                encode_template(it, reg, w)?;
            }
        }
        Codec::TooltipDisplay => {
            let c = v.as_compound().ok_or_else(|| invalid("expected a compound"))?;
            w.put_bool(c.get("hide_tooltip").and_then(|t| t.as_bool()).unwrap_or(false));
            let hidden = c.get("hidden_components").map(list_elems).transpose()?.unwrap_or_default();
            w.put_varint(hidden.len() as i32);
            for h in &hidden {
                let id = super::component_type_id(&mc_registry::qualified(as_str(h)?)).ok_or_else(|| invalid("unknown component type"))?;
                w.put_varint(id);
            }
        }
        Codec::CustomModelData => {
            let c = v.as_compound().ok_or_else(|| invalid("expected a compound"))?;
            let get = |k: &str| c.get(k).map(list_elems).transpose().map(|o| o.unwrap_or_default());
            let floats = get("floats")?;
            w.put_varint(floats.len() as i32);
            for f in &floats {
                w.put_f32(f.as_f64().ok_or_else(|| invalid("float"))? as f32);
            }
            let flags = get("flags")?;
            w.put_varint(flags.len() as i32);
            for f in &flags {
                w.put_bool(f.as_bool().ok_or_else(|| invalid("bool"))?);
            }
            let strings = get("strings")?;
            w.put_varint(strings.len() as i32);
            for s in &strings {
                w.put_str(as_str(s)?);
            }
            let colors = get("colors")?;
            w.put_varint(colors.len() as i32);
            for col in &colors {
                w.put_i32(as_int(col)?);
            }
        }
        Codec::PotionContents => {
            // CODEC = withAlternative(FULL_CODEC, Potion.CODEC): a bare string is a potion id
            let (potion, color, effects, name) = match v {
                Tag::String(s) => (Some(s.as_str()), None, Vec::new(), None),
                Tag::Compound(c) => (
                    c.get("potion").and_then(|t| t.as_str()),
                    c.get("custom_color").and_then(|t| t.as_i32()),
                    c.get("custom_effects").map(list_elems).transpose()?.unwrap_or_default(),
                    c.get("custom_name").and_then(|t| t.as_str()),
                ),
                _ => return Err(invalid("expected potion contents")),
            };
            match potion {
                Some(p) => {
                    w.put_bool(true);
                    w.put_varint(
                        reg.id("minecraft:potion", &mc_registry::qualified(p)).ok_or_else(|| invalid(format!("unknown potion {p}")))?,
                    );
                }
                None => w.put_bool(false),
            }
            match color {
                Some(c) => {
                    w.put_bool(true);
                    w.put_i32(c);
                }
                None => w.put_bool(false),
            }
            w.put_varint(effects.len() as i32);
            for e in &effects {
                let c = e.as_compound().ok_or_else(|| invalid("expected an effect"))?;
                let id = c.get("id").and_then(|t| t.as_str()).ok_or_else(|| invalid("effect id"))?;
                w.put_varint(
                    reg.id("minecraft:mob_effect", &mc_registry::qualified(id)).ok_or_else(|| invalid(format!("unknown effect {id}")))?,
                );
                encode_effect_details(c, w)?;
            }
            match name {
                Some(n) => {
                    w.put_bool(true);
                    w.put_str(n);
                }
                None => w.put_bool(false),
            }
        }
    }
    Ok(())
}

/// vanilla MobEffectInstance.Details.STREAM_CODEC from the MAP_CODEC fields (with defaults).
fn encode_effect_details(c: &Compound, w: &mut Vec<u8>) -> Result<(), CodecError> {
    let amplifier = c.get("amplifier").and_then(|t| t.as_i32()).unwrap_or(0) & 0xFF;
    let duration = c.get("duration").and_then(|t| t.as_i32()).unwrap_or(0);
    let ambient = c.get("ambient").and_then(|t| t.as_bool()).unwrap_or(false);
    let particles = c.get("show_particles").and_then(|t| t.as_bool()).unwrap_or(true);
    let icon = c.get("show_icon").and_then(|t| t.as_bool()).unwrap_or(particles);
    w.put_varint(amplifier);
    w.put_varint(duration);
    w.put_bool(ambient);
    w.put_bool(particles);
    w.put_bool(icon);
    match c.get("hidden_effect").and_then(|t| t.as_compound()) {
        Some(h) => {
            w.put_bool(true);
            encode_effect_details(h, w)?;
        }
        None => w.put_bool(false),
    }
    Ok(())
}

fn decode_effect_details(r: &mut Reader<'_>, depth: usize) -> Result<Compound, CodecError> {
    if depth > 16 {
        return Err(invalid("hidden effects nested too deeply"));
    }
    let mut c = Compound::new();
    let amplifier = r.varint().map_err(pe)?;
    let duration = r.varint().map_err(pe)?;
    let ambient = r.bool().map_err(pe)?;
    let particles = r.bool().map_err(pe)?;
    let icon = r.bool().map_err(pe)?;
    // MAP_CODEC writes non-default optional fields; show_icon is always written (optional wrapper)
    if amplifier != 0 {
        c.insert("amplifier".into(), Tag::Byte(amplifier as i8));
    }
    if duration != 0 {
        c.insert("duration".into(), Tag::Int(duration));
    }
    if ambient {
        c.insert("ambient".into(), Tag::Byte(1));
    }
    if !particles {
        c.insert("show_particles".into(), Tag::Byte(0));
    }
    c.insert("show_icon".into(), Tag::Byte(icon as i8));
    if r.bool().map_err(pe)? {
        c.insert("hidden_effect".into(), Tag::Compound(decode_effect_details(r, depth + 1)?));
    }
    Ok(c)
}

/// ItemStackTemplate.STREAM_CODEC (item varint, count varint, non-delimited patch) from the
/// persistent template (`{id, count?, components?}` or a bare item id).
fn encode_template(t: &Tag, reg: &dyn Registries, w: &mut Vec<u8>) -> Result<(), CodecError> {
    let stack = match t {
        Tag::String(id) => super::ItemStack::of(&mc_registry::qualified(id), 1).ok_or_else(|| invalid(format!("unknown item {id}")))?,
        Tag::Compound(c) => super::ItemStack::from_nbt(c).ok_or_else(|| invalid("invalid item template"))?,
        _ => return Err(invalid("expected an item template")),
    };
    w.put_varint(stack.item);
    w.put_varint(stack.count);
    let net = stack.to_network(reg);
    if net.added.len() != stack.added.len() {
        // a nested component could not be encoded: refuse rather than send a partial patch
        return Err(CodecError::Unimplemented);
    }
    w.put_varint(net.added.len() as i32);
    w.put_varint(net.removed.len() as i32);
    for c in &net.added {
        w.put_varint(c.type_id);
        w.extend_from_slice(&c.data);
    }
    for r in &net.removed {
        w.put_varint(*r);
    }
    Ok(())
}

fn decode_template(r: &mut Reader<'_>, reg: &dyn Registries) -> Result<Tag, CodecError> {
    let item = r.varint().map_err(pe)?;
    let count = r.varint().map_err(pe)?;
    let name = mc_data::registries::ITEM.name_of(item as u32).ok_or_else(|| invalid(format!("invalid item {item}")))?;
    let n_add = r.count("component patch", 256, 0).map_err(pe)?;
    let n_rem = r.count("component patch", 256, 0).map_err(pe)?;
    let mut comps = Compound::new();
    for _ in 0..n_add {
        let t = r.varint().map_err(pe)?;
        let tname = super::component_type_name(t).ok_or_else(|| invalid("unknown component type"))?;
        let raw = read_raw(t, r, reg)?;
        if let Some(v) = net_to_nbt(t, &raw, reg)? {
            comps.insert(tname.to_owned(), v);
        }
    }
    for _ in 0..n_rem {
        let t = r.varint().map_err(pe)?;
        let tname = super::component_type_name(t).ok_or_else(|| invalid("unknown component type"))?;
        comps.insert(format!("!{tname}"), Tag::Compound(Compound::new()));
    }
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(name.into()));
    // ItemStackTemplate MAP_CODEC: count optional with default 1
    if count != 1 {
        c.insert("count".into(), Tag::Int(count));
    }
    if !comps.is_empty() {
        c.insert("components".into(), Tag::Compound(comps));
    }
    Ok(Tag::Compound(c))
}

fn decode(codec: Codec, r: &mut Reader<'_>, reg: &dyn Registries) -> Result<Tag, CodecError> {
    Ok(match codec {
        Codec::Nbt => read_nbt(r)?,
        Codec::VarInt | Codec::TransientVarInt => Tag::Int(r.varint().map_err(pe)?),
        Codec::Int => Tag::Int(r.i32().map_err(pe)?),
        Codec::Unit | Codec::TransientUnit => Tag::Compound(Compound::new()),
        Codec::Bool => Tag::Byte(r.bool().map_err(pe)? as i8),
        Codec::Float => Tag::Float(r.f32().map_err(pe)?),
        Codec::Str => Tag::String(r.string(32767).map_err(pe)?),
        Codec::Lore => {
            let n = r.count("lore", 256, 1).map_err(pe)?;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(read_nbt(r)?);
            }
            make_list(v)
        }
        Codec::Enum(names) => {
            // ByIdMap: unknown ids map to the first value
            let i = r.varint().map_err(pe)?;
            Tag::String(names.get(i as usize).copied().unwrap_or(names[0]).into())
        }
        Codec::StewEffects => {
            let n = r.count("stew effects", 1024, 2).map_err(pe)?;
            let mut l = Vec::new();
            for _ in 0..n {
                let id = r.varint().map_err(pe)?;
                let name = u32::try_from(id)
                    .ok()
                    .and_then(|i| mc_data::registries::MOB_EFFECT.name_of(i))
                    .ok_or_else(|| invalid(format!("unknown mob effect id {id}")))?;
                let duration = r.varint().map_err(pe)?;
                let mut c = Compound::new();
                c.insert("id".into(), Tag::String(name.to_owned()));
                // lenientOptionalFieldOf("duration", 160): the default is not written
                if duration != 160 {
                    c.insert("duration".into(), Tag::Int(duration));
                }
                l.push(Tag::Compound(c));
            }
            Tag::List(mc_nbt::List::from_tags(l))
        }
        Codec::Enchantments => {
            let n = r.count("enchantments", 1024, 2).map_err(pe)?;
            let mut c = Compound::new();
            for _ in 0..n {
                let id = r.varint().map_err(pe)?;
                let name = reg.name("minecraft:enchantment", id).ok_or_else(|| invalid(format!("unknown enchantment id {id}")))?;
                c.insert(name, Tag::Int(r.varint().map_err(pe)?));
            }
            Tag::Compound(c)
        }
        Codec::StringMap => {
            let n = r.count("properties", 256, 2).map_err(pe)?;
            let mut c = Compound::new();
            for _ in 0..n {
                let k = r.string(32767).map_err(pe)?;
                c.insert(k, Tag::String(r.string(32767).map_err(pe)?));
            }
            Tag::Compound(c)
        }
        Codec::TypedData(registry) => {
            let id = r.varint().map_err(pe)?;
            let name = reg.name(registry, id).ok_or_else(|| invalid(format!("unknown {registry} id {id}")))?;
            let mut c = match read_nbt(r)? {
                Tag::Compound(c) => c,
                _ => return Err(invalid("expected a compound")),
            };
            c.shift_remove("id");
            let mut out = Compound::new();
            out.insert("id".into(), Tag::String(name));
            out.extend(c);
            Tag::Compound(out)
        }
        Codec::Container => {
            let n = r.count("container", 256, 1).map_err(pe)?;
            let mut v = Vec::new();
            for slot in 0..n {
                if r.bool().map_err(pe)? {
                    let mut e = Compound::new();
                    e.insert("slot".into(), Tag::Int(slot as i32));
                    e.insert("item".into(), decode_template(r, reg)?);
                    v.push(e);
                }
            }
            if v.is_empty() { Tag::List(List::Empty) } else { Tag::List(List::Compound(v)) }
        }
        Codec::TemplateList => {
            let n = r.count("items", 4096, 3).map_err(pe)?;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(decode_template(r, reg)?);
            }
            make_list(v)
        }
        Codec::TooltipDisplay => {
            let hide = r.bool().map_err(pe)?;
            let n = r.count("hidden components", 1024, 1).map_err(pe)?;
            let mut names = Vec::with_capacity(n);
            for _ in 0..n {
                let t = r.varint().map_err(pe)?;
                names.push(super::component_type_name(t).ok_or_else(|| invalid("unknown component type"))?.to_owned());
            }
            let mut c = Compound::new();
            if hide {
                c.insert("hide_tooltip".into(), Tag::Byte(1));
            }
            if !names.is_empty() {
                c.insert("hidden_components".into(), Tag::List(List::String(names)));
            }
            Tag::Compound(c)
        }
        Codec::CustomModelData => {
            let mut c = Compound::new();
            let n = r.count("floats", 65536, 4).map_err(pe)?;
            let f: Vec<f32> = (0..n).map(|_| r.f32()).collect::<Result<_, _>>().map_err(pe)?;
            let n = r.count("flags", 65536, 1).map_err(pe)?;
            let b: Vec<i8> = (0..n).map(|_| r.bool().map(|v| v as i8)).collect::<Result<_, _>>().map_err(pe)?;
            let n = r.count("strings", 65536, 1).map_err(pe)?;
            let s: Vec<String> = (0..n).map(|_| r.string(32767)).collect::<Result<_, _>>().map_err(pe)?;
            let n = r.count("colors", 65536, 4).map_err(pe)?;
            let col: Vec<i32> = (0..n).map(|_| r.i32()).collect::<Result<_, _>>().map_err(pe)?;
            if !f.is_empty() {
                c.insert("floats".into(), Tag::List(List::Float(f)));
            }
            // NbtOps collects homogeneous byte/int lists into arrays (ByteArrayTag/IntArrayTag)
            if !b.is_empty() {
                c.insert("flags".into(), Tag::ByteArray(b));
            }
            if !s.is_empty() {
                c.insert("strings".into(), Tag::List(List::String(s)));
            }
            if !col.is_empty() {
                c.insert("colors".into(), Tag::IntArray(col));
            }
            Tag::Compound(c)
        }
        Codec::PotionContents => {
            let mut c = Compound::new();
            if r.bool().map_err(pe)? {
                let id = r.varint().map_err(pe)?;
                c.insert("potion".into(), Tag::String(reg.name("minecraft:potion", id).ok_or_else(|| invalid("unknown potion"))?));
            }
            if r.bool().map_err(pe)? {
                c.insert("custom_color".into(), Tag::Int(r.i32().map_err(pe)?));
            }
            let n = r.count("effects", 4096, 6).map_err(pe)?;
            let mut effects = Vec::with_capacity(n);
            for _ in 0..n {
                let id = r.varint().map_err(pe)?;
                let mut e = Compound::new();
                e.insert("id".into(), Tag::String(reg.name("minecraft:mob_effect", id).ok_or_else(|| invalid("unknown effect"))?));
                e.extend(decode_effect_details(r, 0)?);
                effects.push(e);
            }
            if !effects.is_empty() {
                c.insert("custom_effects".into(), Tag::List(List::Compound(effects)));
            }
            if r.bool().map_err(pe)? {
                c.insert("custom_name".into(), Tag::String(r.string(32767).map_err(pe)?));
            }
            Tag::Compound(c)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> i32 {
        super::super::component_type_id(name).unwrap()
    }

    fn round_trip(name: &str, v: Tag) {
        let reg = StaticRegistries;
        let bytes = nbt_to_net(id(name), &v, &reg).unwrap_or_else(|e| panic!("{name}: {e}"));
        let back = net_to_nbt(id(name), &bytes, &reg).unwrap().unwrap();
        assert_eq!(back, v, "{name}");
        let mut r = Reader::new(&bytes);
        assert_eq!(read_raw(id(name), &mut r, &reg).unwrap(), bytes);
    }

    #[test]
    fn simple_codecs() {
        round_trip("minecraft:damage", Tag::Int(42));
        round_trip("minecraft:custom_name", Tag::String("Bob".into()));
        round_trip("minecraft:unbreakable", Tag::Compound(Compound::new()));
        round_trip("minecraft:enchantment_glint_override", Tag::Byte(1));
        round_trip("minecraft:rarity", Tag::String("epic".into()));
        round_trip("minecraft:base_color", Tag::String("light_blue".into()));
        round_trip("minecraft:dyed_color", Tag::Int(0x00FF8040));
        round_trip("minecraft:item_model", Tag::String("minecraft:stick".into()));
        round_trip("minecraft:lore", Tag::List(List::String(vec!["a".into(), "b".into()])));
        let mut bs = Compound::new();
        bs.insert("facing".into(), Tag::String("north".into()));
        round_trip("minecraft:block_state", Tag::Compound(bs));
        let mut cd = Compound::new();
        cd.insert("anything".into(), Tag::Long(5));
        round_trip("minecraft:custom_data", Tag::Compound(cd));
        // wire format checks
        let reg = StaticRegistries;
        assert_eq!(nbt_to_net(id("minecraft:damage"), &Tag::Int(300), &reg).unwrap(), vec![0xAC, 0x02]);
        assert_eq!(nbt_to_net(id("minecraft:rarity"), &Tag::String("rare".into()), &reg).unwrap(), vec![2]);
    }

    #[test]
    fn nested_containers_and_potions() {
        let mut item = Compound::new();
        item.insert("id".into(), Tag::String("minecraft:stone".into()));
        item.insert("count".into(), Tag::Int(5));
        let mut comps = Compound::new();
        comps.insert("minecraft:damage".into(), Tag::Int(3));
        item.insert("components".into(), Tag::Compound(comps));
        let mut slot = Compound::new();
        slot.insert("slot".into(), Tag::Int(2));
        slot.insert("item".into(), Tag::Compound(item.clone()));
        round_trip("minecraft:container", Tag::List(List::Compound(vec![slot])));
        round_trip("minecraft:bundle_contents", Tag::List(List::Compound(vec![item])));
        let mut p = Compound::new();
        p.insert("potion".into(), Tag::String("minecraft:swiftness".into()));
        p.insert("custom_color".into(), Tag::Int(123));
        let mut e = Compound::new();
        e.insert("id".into(), Tag::String("minecraft:speed".into()));
        e.insert("amplifier".into(), Tag::Byte(1));
        e.insert("duration".into(), Tag::Int(200));
        e.insert("show_icon".into(), Tag::Byte(1));
        p.insert("custom_effects".into(), Tag::List(List::Compound(vec![e])));
        round_trip("minecraft:potion_contents", Tag::Compound(p));
        // bare-id form encodes like {potion: id}
        let reg = StaticRegistries;
        let a = nbt_to_net(id("minecraft:potion_contents"), &Tag::String("minecraft:swiftness".into()), &reg).unwrap();
        let mut only = Compound::new();
        only.insert("potion".into(), Tag::String("minecraft:swiftness".into()));
        assert_eq!(a, nbt_to_net(id("minecraft:potion_contents"), &Tag::Compound(only), &reg).unwrap());
    }

    #[test]
    fn unimplemented_types_are_reported() {
        let reg = StaticRegistries;
        assert_eq!(nbt_to_net(id("minecraft:trim"), &Tag::Compound(Compound::new()), &reg), Err(CodecError::Unimplemented));
        assert!(is_transient("minecraft:creative_slot_lock"));
        assert_eq!(net_to_nbt(id("minecraft:creative_slot_lock"), &[], &reg), Ok(None));
    }
}
