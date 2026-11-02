//! Argument types (vanilla `net.minecraft.commands.arguments` + Brigadier's built-ins): parse
//! from the reader exactly as vanilla consumes input, with vanilla error keys. Values that
//! depend on the source (coordinates, selectors) are resolved at execution.
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, Tag};
use mc_protocol::Component;
use serde_json::Value;

use super::nbt_path::NbtPath;
use super::reader::{CResult, CmdError, StringReader, ex};
use super::selector::{self, Selector};
use super::source::CmdSource;
use crate::predicate::{Doubles, Ints};

fn t(s: impl Into<String>) -> Component {
    Component::text(s)
}

fn err(r: &StringReader, key: &str) -> CmdError {
    CmdError::tr(key, vec![]).with_context(r)
}

fn err1(r: &StringReader, key: &str, a: impl Into<String>) -> CmdError {
    CmdError::tr(key, vec![t(a)]).with_context(r)
}

/// One coordinate (vanilla `WorldCoordinate`)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coord {
    pub relative: bool,
    pub value: f64,
}

impl Coord {
    pub fn get(&self, base: f64) -> f64 {
        if self.relative { self.value + base } else { self.value }
    }
}

/// vanilla `Coordinates` (`WorldCoordinates` or `LocalCoordinates`)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coordinates {
    World(Coord, Coord, Coord),
    /// left, up, forwards
    Local(f64, f64, f64),
}

/// A parsed argument value (short-lived: built per parse, read once by the command).
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Arg {
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(String),
    Entity(Selector),
    /// game_profile: a selector or a player name
    Profile(Selector),
    Coords(Coordinates),
    /// block_state: state + explicitly given property names + NBT
    Block {
        state: mc_data::BlockState,
        props: Vec<(String, String)>,
        nbt: Option<Compound>,
    },
    /// block_predicate: block or `#tag` with property filters and NBT
    BlockPredicate {
        tag: Option<String>,
        block: Option<mc_data::Block>,
        props: Vec<(String, String)>,
        nbt: Option<Compound>,
    },
    /// item_stack: item + component patch
    Item {
        item: i32,
        added: Vec<(String, Tag)>,
        removed: Vec<String>,
    },
    /// item_predicate (raw text kept; tested by `item_predicate::test`)
    ItemPredicate(super::item_predicate::ItemPredicateArg),
    /// text component (persistent NBT form)
    Component(Tag),
    Style(Tag),
    /// message: raw text and the selectors inside it (start, end, selector)
    Message(String, Vec<(usize, usize, Selector)>),
    Nbt(Tag),
    Compound(Compound),
    Path(NbtPath),
    /// identifiers: resource_location, function, dimension, resource, resource_key, …
    Id(String),
    /// `#tag` of resource_or_tag / function tags
    TagId(String),
    /// inline value of a holder argument (loot table/predicate/modifier, providers, …)
    Inline(Tag),
    ScoreHolder(ScoreHolder),
    Time(i32),
    GameMode(crate::config::properties::GameMode),
    IntRange(Ints),
    FloatRange(Doubles),
    /// entity_anchor: `eyes` = true
    Anchor(bool),
    Swizzle(Vec<char>),
    Uuid(uuid::Uuid),
    /// item_slot / item_slots
    Slots(Vec<i32>),
    /// angle (relative flag, degrees)
    Angle(bool, f32),
    /// named values (heightmap, mirror, rotation, color, scoreboard slot, operation, …)
    Name(String),
    HexColor(i32),
}

/// vanilla `ScoreHolderArgument` result
#[derive(Clone, Debug)]
pub enum ScoreHolder {
    /// `*` (all tracked holders)
    All,
    Selector(Box<Selector>),
    Name(String),
}

/// vanilla `Identifier.isAllowedInIdentifier`
pub fn is_identifier_char(c: char) -> bool {
    c.is_ascii_digit() || c.is_ascii_lowercase() || matches!(c, '_' | ':' | '/' | '.' | '-')
}

/// vanilla `Identifier.read(reader)`: `namespace:path` (namespace defaults to `minecraft`)
pub fn read_identifier(r: &mut StringReader) -> CResult<String> {
    let start = r.cursor;
    while r.can_read() && is_identifier_char(r.peek()) {
        r.skip();
    }
    let s = r.slice(start, r.cursor);
    match parse_identifier(&s) {
        Some(id) => Ok(id),
        None => {
            r.cursor = start;
            Err(err(r, "argument.id.invalid"))
        }
    }
}

/// Validate an identifier string (vanilla `Identifier.tryParse` rules).
pub fn parse_identifier(s: &str) -> Option<String> {
    let (ns, path) = match s.split_once(':') {
        Some((a, b)) => (if a.is_empty() { "minecraft" } else { a }, b),
        None => ("minecraft", s),
    };
    let ns_ok = ns.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || matches!(c, '_' | '.' | '-'));
    let path_ok = path.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || matches!(c, '_' | '/' | '.' | '-'));
    (ns_ok && path_ok).then(|| format!("{ns}:{path}"))
}

// ---- min/max bounds from the reader (vanilla MinMaxBounds.Bounds.fromReader) ---------------------

fn bounds_char(r: &StringReader) -> bool {
    let c = r.peek();
    if c.is_ascii_digit() || c == '-' {
        return true;
    }
    if c != '.' {
        return false;
    }
    !r.can_read_n(2) || r.peek_at(1) != '.'
}

fn read_bound<T>(r: &mut StringReader, parse: impl Fn(&str) -> Option<T>, invalid: &str) -> CResult<Option<T>> {
    let start = r.cursor;
    while r.can_read() && bounds_char(r) {
        r.skip();
    }
    let n = r.slice(start, r.cursor);
    if n.is_empty() {
        return Ok(None);
    }
    match parse(&n) {
        Some(v) => Ok(Some(v)),
        None => {
            r.cursor = start;
            Err(err1(r, invalid, n))
        }
    }
}

fn read_bounds<T: Copy>(r: &mut StringReader, parse: impl Fn(&str) -> Option<T> + Copy, invalid: &str) -> CResult<(Option<T>, Option<T>)> {
    if !r.can_read() {
        return Err(err(r, "argument.range.empty"));
    }
    let start = r.cursor;
    let min = read_bound(r, parse, invalid)?;
    let max = if r.can_read_n(2) && r.peek() == '.' && r.peek_at(1) == '.' {
        r.skip();
        r.skip();
        read_bound(r, parse, invalid)?
    } else {
        min
    };
    if min.is_none() && max.is_none() {
        r.cursor = start;
        return Err(err(r, "argument.range.empty"));
    }
    Ok((min, max))
}

/// vanilla `MinMaxBounds.Ints.fromReader`
pub fn read_int_range(r: &mut StringReader) -> CResult<Ints> {
    let start = r.cursor;
    let (min, max) = read_bounds(r, |s| s.parse::<i32>().ok(), "parsing.int.invalid")?;
    if let (Some(a), Some(b)) = (min, max)
        && a > b
    {
        r.cursor = start;
        return Err(err(r, "argument.range.swapped"));
    }
    Ok(Ints { min, max })
}

/// vanilla `MinMaxBounds.Doubles.fromReader`
pub fn read_double_range(r: &mut StringReader) -> CResult<Doubles> {
    let start = r.cursor;
    let (min, max) = read_bounds(r, super::reader::java_parse_double, "parsing.double.invalid")?;
    if let (Some(a), Some(b)) = (min, max)
        && a > b
    {
        r.cursor = start;
        return Err(err(r, "argument.range.swapped"));
    }
    Ok(Doubles { min, max })
}

/// vanilla `MinMaxBounds.FloatDegrees.fromReader` (no swap check)
pub fn read_float_degrees(r: &mut StringReader) -> CResult<(Option<f32>, Option<f32>)> {
    read_bounds(r, |s| super::reader::java_parse_double(s).map(|v| v as f32), "parsing.float.invalid")
}

// ---- coordinates ------------------------------------------------------------------------------

fn read_world_coord(r: &mut StringReader, center: bool, int: bool) -> CResult<Coord> {
    if r.can_read() && r.peek() == '^' {
        return Err(err(r, "argument.pos.mixed"));
    }
    if !r.can_read() {
        return Err(err(r, if int { "argument.pos.missing.int" } else { "argument.pos.missing.double" }));
    }
    let relative = r.peek() == '~';
    if relative {
        r.skip();
    }
    if int {
        let value = if r.can_read() && r.peek() != ' ' { if relative { r.read_double()? } else { r.read_int()? as f64 } } else { 0.0 };
        return Ok(Coord { relative, value });
    }
    let start = r.cursor;
    let mut value = if !r.can_read() || r.peek() == ' ' { 0.0 } else { r.read_double()? };
    let number = r.slice(start, r.cursor);
    if relative && number.is_empty() {
        return Ok(Coord { relative: true, value: 0.0 });
    }
    if !number.contains('.') && !relative && center {
        value += 0.5;
    }
    Ok(Coord { relative, value })
}

fn read_local(r: &mut StringReader, start: usize) -> CResult<f64> {
    if !r.can_read() {
        return Err(err(r, "argument.pos.missing.double"));
    }
    if r.peek() != '^' {
        r.cursor = start;
        return Err(err(r, "argument.pos.mixed"));
    }
    r.skip();
    if !r.can_read() || r.peek() == ' ' {
        return Ok(0.0);
    }
    r.read_double()
}

fn incomplete(r: &mut StringReader, start: usize, key: &str) -> CmdError {
    r.cursor = start;
    err(r, key)
}

/// vanilla `Vec3Argument` / `BlockPosArgument`
pub fn read_vec3(r: &mut StringReader, center: bool, int: bool) -> CResult<Coordinates> {
    let start = r.cursor;
    if r.can_read() && r.peek() == '^' {
        let a = read_local(r, start)?;
        if !r.can_read() || r.peek() != ' ' {
            return Err(incomplete(r, start, "argument.pos3d.incomplete"));
        }
        r.skip();
        let b = read_local(r, start)?;
        if !r.can_read() || r.peek() != ' ' {
            return Err(incomplete(r, start, "argument.pos3d.incomplete"));
        }
        r.skip();
        let c = read_local(r, start)?;
        return Ok(Coordinates::Local(a, b, c));
    }
    let x = read_world_coord(r, center, int)?;
    if !r.can_read() || r.peek() != ' ' {
        return Err(incomplete(r, start, "argument.pos3d.incomplete"));
    }
    r.skip();
    let y = read_world_coord(r, false, int)?;
    if !r.can_read() || r.peek() != ' ' {
        return Err(incomplete(r, start, "argument.pos3d.incomplete"));
    }
    r.skip();
    let z = read_world_coord(r, center, int)?;
    Ok(Coordinates::World(x, y, z))
}

/// vanilla `Vec2Argument` / `ColumnPosArgument` / `RotationArgument` (two world coordinates)
pub fn read_vec2(r: &mut StringReader, center: bool, int: bool, key: &str) -> CResult<Coordinates> {
    let start = r.cursor;
    if !r.can_read() {
        return Err(err(r, key));
    }
    let x = read_world_coord(r, center, int)?;
    if !r.can_read() || r.peek() != ' ' {
        return Err(incomplete(r, start, key));
    }
    r.skip();
    let z = read_world_coord(r, center, int)?;
    Ok(Coordinates::World(x, Coord { relative: true, value: 0.0 }, z))
}

// ---- dispatch by parser ----------------------------------------------------------------------------

fn prop_f64(p: &Value, k: &str) -> Option<f64> {
    p.get(k).and_then(|v| v.as_f64())
}

fn read_string_arg(r: &mut StringReader, ty: &str) -> CResult<String> {
    match ty {
        "greedy" => {
            let s = r.remaining();
            r.cursor = r.total_len();
            Ok(s)
        }
        "phrase" => r.read_string(),
        _ => Ok(r.read_unquoted_string()),
    }
}

/// Whether `id` exists in `registry` (static registries, then the data-pack registries and the
/// reloadable loot registries).
pub fn registry_has(registry: &str, id: &str) -> bool {
    if let Some(r) = mc_data::registry::by_name(registry) {
        return r.id_of(id).is_some();
    }
    let res = crate::item::resources::get();
    match registry {
        "minecraft:loot_table" => res.loot.tables.contains_key(id),
        "minecraft:predicate" => res.loot.predicates.contains_key(id),
        "minecraft:item_modifier" => res.loot.modifiers.contains_key(id),
        "minecraft:context_int_provider" => res.loot.int_providers.contains_key(id),
        "minecraft:context_float_provider" => res.loot.float_providers.contains_key(id),
        _ => res.registry_names.get(registry).is_some_and(|v| v.iter().any(|n| n == id)),
    }
}

/// Registry of a `ResourceOrIdArgument` subtype.
fn holder_registry(parser: &str) -> Option<&'static str> {
    Some(match parser {
        "minecraft:loot_table" => "minecraft:loot_table",
        "minecraft:loot_predicate" => "minecraft:predicate",
        "minecraft:loot_modifier" => "minecraft:item_modifier",
        "minecraft:dialog" => "minecraft:dialog",
        "minecraft:context_int_provider" => "minecraft:context_int_provider",
        "minecraft:context_float_provider" => "minecraft:context_float_provider",
        "minecraft:slot_source" => "minecraft:slot_source",
        "minecraft:feature" => "minecraft:worldgen/feature",
        _ => return None,
    })
}

/// vanilla `ResourceOrIdArgument.parse`: an identifier (looked up) or an inline SNBT value.
fn read_holder(r: &mut StringReader, parser: &str) -> CResult<Arg> {
    let start = r.cursor;
    while r.can_read() && is_identifier_char(r.peek()) {
        r.skip();
    }
    let raw = r.slice(start, r.cursor);
    if !raw.is_empty()
        && let Some(id) = parse_identifier(&raw)
    {
        if let Some(reg) = holder_registry(parser)
            && !registry_has(reg, &id)
        {
            return Err(CmdError::tr("argument.resource_or_id.no_such_element", vec![t(id), t(reg)]).with_context(r));
        }
        return Ok(Arg::Id(id));
    }
    r.cursor = start;
    let tag = super::snbt::read_tag(r)?;
    // vanilla InlineResult.parse: decode with the element codec
    if let Err(m) = validate_inline(parser, &tag) {
        return Err(CmdError::tr("argument.resource_or_id.failed_to_parse", vec![t(m)]).with_context(r));
    }
    Ok(Arg::Inline(tag))
}

/// Decode an inline loot table / predicate / modifier like the vanilla codecs would.
fn validate_inline(parser: &str, tag: &Tag) -> Result<(), String> {
    let res = crate::item::resources::get();
    let tags = crate::predicate::Tags::from_resources(&res);
    let json = crate::item::json_nbt::nbt_to_json(tag);
    match parser {
        "minecraft:loot_predicate" => crate::loot::condition::Condition::parse(&json, &tags).map(|_| ()),
        "minecraft:loot_modifier" => crate::loot::function::Function::parse_direct(&json, &tags).map(|_| ()),
        "minecraft:loot_table" => crate::loot::parse_table(&json, &tags).map(|_| ()),
        _ => Ok(()),
    }
}

/// vanilla `TagParser.parseCompoundAsArgument`: any SNBT value, then it must be a compound.
pub fn read_compound_arg(r: &mut StringReader) -> CResult<Compound> {
    match super::snbt::read_tag(r)? {
        Tag::Compound(c) => Ok(c),
        _ => Err(err(r, "argument.nbt.expected.compound")),
    }
}

/// `ResourceSelectorArgument.matches`: `*` any run, `?` any single character.
fn glob(pattern: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), s.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(st) = star {
            i = st + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

/// vanilla `ArgumentType.parse` for the report's parser `name` with properties `p`.
pub fn parse(_node: usize, name: &str, p: &Value, r: &mut StringReader, src: &CmdSource) -> CResult<Arg> {
    Ok(match name {
        "brigadier:bool" => Arg::Bool(r.read_boolean()?),
        "brigadier:integer" => {
            let start = r.cursor;
            let v = r.read_int()?;
            if let Some(min) = prop_f64(p, "min")
                && (v as f64) < min
            {
                r.cursor = start;
                return Err(ex::int_too_low(r, v as i64, min as i64));
            }
            if let Some(max) = prop_f64(p, "max")
                && (v as f64) > max
            {
                r.cursor = start;
                return Err(ex::int_too_high(r, v as i64, max as i64));
            }
            Arg::Int(v)
        }
        "brigadier:long" => {
            let start = r.cursor;
            let v = r.read_long()?;
            if let Some(min) = p.get("min").and_then(|v| v.as_i64())
                && v < min
            {
                r.cursor = start;
                return Err(ex::long_too_low(r, v, min));
            }
            if let Some(max) = p.get("max").and_then(|v| v.as_i64())
                && v > max
            {
                r.cursor = start;
                return Err(ex::long_too_high(r, v, max));
            }
            Arg::Long(v)
        }
        "brigadier:float" => {
            let start = r.cursor;
            let v = r.read_float()?;
            if let Some(min) = prop_f64(p, "min")
                && v < min as f32
            {
                r.cursor = start;
                return Err(ex::float_too_low(r, v, min as f32));
            }
            if let Some(max) = prop_f64(p, "max")
                && v > max as f32
            {
                r.cursor = start;
                return Err(ex::float_too_high(r, v, max as f32));
            }
            Arg::Float(v)
        }
        "brigadier:double" => {
            let start = r.cursor;
            let v = r.read_double()?;
            if let Some(min) = prop_f64(p, "min")
                && v < min
            {
                r.cursor = start;
                return Err(ex::double_too_low(r, v, min));
            }
            if let Some(max) = prop_f64(p, "max")
                && v > max
            {
                r.cursor = start;
                return Err(ex::double_too_high(r, v, max));
            }
            Arg::Double(v)
        }
        "brigadier:string" => Arg::Str(read_string_arg(r, p.get("type").and_then(|v| v.as_str()).unwrap_or("word"))?),
        "minecraft:entity" => {
            let single = p.get("amount").and_then(|v| v.as_str()) == Some("single");
            let players = p.get("type").and_then(|v| v.as_str()) == Some("players");
            Arg::Entity(selector::parse_entity_argument(r, src, single, players)?)
        }
        "minecraft:game_profile" => Arg::Profile(selector::parse_game_profile(r, src)?),
        "minecraft:block_pos" => Arg::Coords(read_vec3(r, false, true)?),
        "minecraft:vec3" => Arg::Coords(read_vec3(r, true, false)?),
        "minecraft:vec2" => Arg::Coords(read_vec2(r, true, false, "argument.pos2d.incomplete")?),
        "minecraft:column_pos" => Arg::Coords(read_vec2(r, false, true, "argument.pos2d.incomplete")?),
        "minecraft:rotation" => Arg::Coords(read_vec2(r, false, false, "argument.rotation.incomplete")?),
        "minecraft:angle" => {
            if !r.can_read() {
                return Err(err(r, "argument.angle.incomplete"));
            }
            let c = read_world_coord(r, false, false)?;
            if !c.value.is_finite() {
                return Err(err(r, "argument.angle.invalid"));
            }
            Arg::Angle(c.relative, c.value as f32)
        }
        "minecraft:block_state" => super::blocks::read_block_state(r)?,
        "minecraft:block_predicate" => super::blocks::read_block_predicate(r)?,
        "minecraft:item_stack" => super::item_predicate::read_item_stack(r)?,
        "minecraft:item_predicate" => Arg::ItemPredicate(super::item_predicate::read_item_predicate(r)?),
        "minecraft:component" => {
            let start = r.cursor;
            let tag = super::snbt::read_tag(r)?;
            match super::text::tag_to_text(&tag) {
                Some(c) => Arg::Component(c),
                None => {
                    r.cursor = start;
                    return Err(err1(r, "argument.component.invalid", mc_nbt::to_snbt(&tag)));
                }
            }
        }
        "minecraft:style" => {
            let tag = super::snbt::read_tag(r)?;
            if !matches!(tag, Tag::Compound(_)) {
                return Err(err1(r, "argument.style.invalid", mc_nbt::to_snbt(&tag)));
            }
            Arg::Style(tag)
        }
        "minecraft:message" => selector::read_message(r, src)?,
        "minecraft:nbt_compound_tag" => Arg::Compound(read_compound_arg(r)?),
        "minecraft:nbt_tag" => Arg::Nbt(super::snbt::read_tag(r)?),
        "minecraft:nbt_path" => Arg::Path(NbtPath::read(r)?),
        "minecraft:resource_location" | "minecraft:dimension" | "minecraft:resource_key" | "minecraft:loot_predicate_key" => {
            Arg::Id(read_identifier(r)?)
        }
        "minecraft:resource" => {
            // vanilla ResourceArgument: the element must exist
            let id = read_identifier(r)?;
            let reg = p.get("registry").and_then(|v| v.as_str()).unwrap_or("");
            if !registry_has(reg, &id) {
                return Err(CmdError::tr("argument.resource.not_found", vec![t(id), t(reg)]).with_context(r));
            }
            Arg::Id(id)
        }
        "minecraft:function" => {
            if r.can_read() && r.peek() == '#' {
                r.skip();
                Arg::TagId(read_identifier(r)?)
            } else {
                Arg::Id(read_identifier(r)?)
            }
        }
        "minecraft:resource_or_tag" => {
            // vanilla ResourceOrTagArgument: tags and elements must exist
            let reg = p.get("registry").and_then(|v| v.as_str()).unwrap_or("");
            if r.can_read() && r.peek() == '#' {
                let cursor = r.cursor;
                r.skip();
                let id = read_identifier(r).inspect_err(|_| r.cursor = cursor)?;
                if !crate::item::resources::get().tag_exists(reg, &id) {
                    let e = CmdError::tr("argument.resource_tag.not_found", vec![t(id), t(reg)]).with_context(r);
                    r.cursor = cursor;
                    return Err(e);
                }
                Arg::TagId(id)
            } else {
                let id = read_identifier(r)?;
                if !registry_has(reg, &id) {
                    return Err(CmdError::tr("argument.resource.not_found", vec![t(id), t(reg)]).with_context(r));
                }
                Arg::Id(id)
            }
        }
        "minecraft:resource_or_tag_key" => {
            if r.can_read() && r.peek() == '#' {
                r.skip();
                Arg::TagId(read_identifier(r)?)
            } else {
                Arg::Id(read_identifier(r)?)
            }
        }
        "minecraft:resource_selector" => {
            // vanilla ResourceSelectorArgument: an id pattern with `*`/`?`, at least one match
            let start = r.cursor;
            while r.can_read() && (is_identifier_char(r.peek()) || r.peek() == '*' || r.peek() == '?') {
                r.skip();
            }
            let raw = r.slice(start, r.cursor);
            let pattern = if raw.contains(':') { raw } else { format!("minecraft:{raw}") };
            let reg = p.get("registry").and_then(|v| v.as_str()).unwrap_or("");
            let res = crate::item::resources::get();
            let any = res.registry_names.get(reg).is_some_and(|v| v.iter().any(|n| glob(&pattern, n)));
            if !any {
                return Err(CmdError::tr("argument.resource_selector.not_found", vec![t(pattern), t(reg)]).with_context(r));
            }
            Arg::Str(pattern)
        }
        "minecraft:loot_table"
        | "minecraft:loot_predicate"
        | "minecraft:loot_modifier"
        | "minecraft:context_int_provider"
        | "minecraft:context_float_provider"
        | "minecraft:slot_source"
        | "minecraft:dialog"
        | "minecraft:feature" => read_holder(r, name)?,
        "minecraft:objective" | "minecraft:team" => Arg::Name(r.read_unquoted_string()),
        "minecraft:objective_criteria" => {
            let start = r.cursor;
            while r.can_read() && r.peek() != ' ' {
                r.skip();
            }
            let id = r.slice(start, r.cursor);
            if !super::cmds_score::valid_criteria(&id) {
                r.cursor = start;
                return Err(err1(r, "argument.criteria.invalid", id));
            }
            Arg::Name(id)
        }
        "minecraft:score_holder" => {
            let multiple = p.get("amount").and_then(|v| v.as_str()) == Some("multiple");
            Arg::ScoreHolder(selector::read_score_holder(r, src, multiple)?)
        }
        "minecraft:operation" => {
            if !r.can_read() {
                return Err(err(r, "arguments.operation.invalid"));
            }
            let start = r.cursor;
            while r.can_read() && r.peek() != ' ' {
                r.skip();
            }
            let op = r.slice(start, r.cursor);
            if !matches!(op.as_str(), "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<" | ">" | "><") {
                // vanilla getOperation: thrown without context
                return Err(CmdError::tr("arguments.operation.invalid", vec![]));
            }
            Arg::Name(op)
        }
        "minecraft:scoreboard_slot" => {
            let s = r.read_unquoted_string();
            if !super::selector::is_display_slot(&s) {
                return Err(err1(r, "argument.scoreboardDisplaySlot.invalid", s));
            }
            Arg::Name(s)
        }
        "minecraft:team_color" | "minecraft:color" => {
            let s = r.read_unquoted_string();
            if !super::text::is_named_color(&s) {
                return Err(err1(r, "argument.color.invalid", s));
            }
            Arg::Name(s)
        }
        "minecraft:hex_color" => {
            // vanilla HexColorArgument: 3 or 6 hex digits; Integer.parseInt failures surface as
            // Brigadier's `command.exception` (a RuntimeException during parse)
            let s = r.read_unquoted_string();
            let digits: Vec<char> = s.chars().collect();
            let parse = |a: usize, b: usize| -> CResult<i32> {
                let part: String = digits[a..b].iter().collect();
                match part.chars().position(|c| !c.is_ascii_hexdigit()) {
                    None => Ok(i32::from_str_radix(&part, 16).unwrap_or(0)),
                    Some(i) => {
                        Err(CmdError::tr("command.exception", vec![t(format!("Error at index {i} in: \"{part}\""))]).with_context(r))
                    }
                }
            };
            let v = match digits.len() {
                3 => {
                    let (a, b, c) = (parse(0, 1)?, parse(1, 2)?, parse(2, 3)?);
                    (0xff << 24) | ((a * 17) << 16) | ((b * 17) << 8) | (c * 17)
                }
                6 => (0xff << 24) | (parse(0, 2)? << 16) | (parse(2, 4)? << 8) | parse(4, 6)?,
                _ => return Err(err1(r, "argument.hexcolor.invalid", s)),
            };
            Arg::HexColor(v)
        }
        "minecraft:time" => {
            let min = p.get("min").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let v = r.read_float()?;
            let unit = r.read_unquoted_string();
            let mul = match unit.as_str() {
                "" | "t" => 1,
                "s" => 20,
                "d" => 24000,
                _ => return Err(err(r, "argument.time.invalid_unit")),
            };
            let ticks = crate::enchant::java_round_f32(v * mul as f32);
            if ticks < min {
                return Err(
                    CmdError::tr("argument.time.tick_count_too_low", vec![t(min.to_string()), t(ticks.to_string())]).with_context(r)
                );
            }
            Arg::Time(ticks)
        }
        "minecraft:gamemode" => {
            let s = r.read_unquoted_string();
            match crate::config::properties::GameMode::parse(&s).filter(|_| s.parse::<i32>().is_err()) {
                Some(g) => Arg::GameMode(g),
                None => return Err(err1(r, "argument.gamemode.invalid", s)),
            }
        }
        "minecraft:int_range" => Arg::IntRange(read_int_range(r)?),
        "minecraft:float_range" => Arg::FloatRange(read_double_range(r)?),
        "minecraft:entity_anchor" => {
            let start = r.cursor;
            let s = r.read_unquoted_string();
            match s.as_str() {
                "feet" => Arg::Anchor(false),
                "eyes" => Arg::Anchor(true),
                _ => {
                    r.cursor = start;
                    return Err(err1(r, "argument.anchor.invalid", s));
                }
            }
        }
        "minecraft:swizzle" => {
            let mut axes = Vec::new();
            while r.can_read() && r.peek() != ' ' {
                let c = r.read();
                if !matches!(c, 'x' | 'y' | 'z') || axes.contains(&c) {
                    return Err(err(r, "arguments.swizzle.invalid"));
                }
                axes.push(c);
            }
            Arg::Swizzle(axes)
        }
        "minecraft:uuid" => {
            let start = r.cursor;
            while r.can_read() && (r.peek().is_ascii_hexdigit() || r.peek() == '-') {
                r.skip();
            }
            let s = r.slice(start, r.cursor);
            match uuid::Uuid::parse_str(&s) {
                Ok(u) if s.matches('-').count() == 4 => Arg::Uuid(u),
                _ => {
                    r.cursor = start;
                    return Err(err(r, "argument.uuid.invalid"));
                }
            }
        }
        "minecraft:heightmap" => {
            named(r, &["world_surface", "motion_blocking", "motion_blocking_no_leaves", "ocean_floor"], "argument.enum.invalid")?
        }
        "minecraft:template_mirror" => named(r, &["none", "left_right", "front_back"], "argument.enum.invalid")?,
        "minecraft:template_rotation" => named(r, &["none", "clockwise_90", "180", "counterclockwise_90"], "argument.enum.invalid")?,
        "minecraft:swing_animation" => named(r, &["whack", "stab"], "argument.swing_animation.invalid")?,
        "minecraft:item_slot" => {
            let s = read_slot_name(r);
            // vanilla SlotRanges.read: the error context is after the name
            match super::selector::slot_index(&s) {
                Some(v) if v.len() == 1 => Arg::Slots(v),
                Some(_) => return Err(err1(r, "slot.only_single_allowed", s)),
                None => return Err(err1(r, "slot.unknown", s)),
            }
        }
        "minecraft:item_slots" => {
            let s = read_slot_name(r);
            match super::selector::slot_index(&s) {
                Some(v) => Arg::Slots(v),
                None => return Err(err1(r, "slot.unknown", s)),
            }
        }
        "minecraft:particle" => {
            let id = read_identifier(r)?;
            if mc_data::registries::PARTICLE_TYPE.id_of(&id).is_none() {
                return Err(err1(r, "particle.notFound", id));
            }
            let opts = if r.can_read() && r.peek() == '{' { Some(super::snbt::read_compound(r)?) } else { None };
            Arg::Inline(Tag::Compound({
                let mut c = opts.unwrap_or_default();
                c.insert("type".into(), Tag::String(id));
                c
            }))
        }
        other => {
            // a parser type mcrs does not know (new in a later version): consume one word
            crate::predicate::warn_once(&format!("command argument type {other}"));
            Arg::Str(r.read_unquoted_string())
        }
    })
}

/// vanilla `StringRepresentableArgument.parse` (error context after the word)
fn named(r: &mut StringReader, allowed: &[&str], key: &str) -> CResult<Arg> {
    let s = r.read_unquoted_string();
    if !allowed.contains(&s.as_str()) {
        return Err(err1(r, key, s));
    }
    Ok(Arg::Name(s))
}

/// vanilla `SlotArgument`: unquoted chars incl. `.` and `*`
fn read_slot_name(r: &mut StringReader) -> String {
    let start = r.cursor;
    while r.can_read() && r.peek() != ' ' {
        r.skip();
    }
    r.slice(start, r.cursor)
}
