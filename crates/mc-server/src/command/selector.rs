//! Entity selectors (vanilla `EntitySelectorParser`, `EntitySelectorOptions`, `EntitySelector`)
//! and the arguments built on them (`EntityArgument`, `GameProfileArgument`,
//! `ScoreHolderArgument`, `MessageArgument`), plus slot names (`SlotRanges`) and scoreboard
//! display slots.
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, Tag};
use mc_protocol::Component;
use mc_protocol::types::Vec3;

use super::args::{Arg, ScoreHolder, read_double_range, read_float_degrees, read_identifier, read_int_range};
use super::reader::{CResult, CmdError, StringReader};
use super::source::{CmdSource, Target};
use crate::config::properties::GameMode;
use crate::game::Game;
use crate::predicate::{Doubles, Ints};

fn tr(key: &str, args: Vec<Component>) -> CmdError {
    CmdError::tr(key, args)
}
fn t(s: impl Into<String>) -> Component {
    Component::text(s)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Arbitrary,
    Nearest,
    Furthest,
    Random,
}

/// A context-free selector predicate (vanilla `predicates`).
#[derive(Clone, Debug)]
pub enum SelPred {
    Alive,
    Name(String, bool),
    GameMode(GameMode, bool),
    Team(String, bool),
    Type(String, bool),
    TypeTag(String, bool),
    Tag(String, bool),
    Nbt(Compound, bool),
    Scores(Vec<(String, Ints)>),
    /// advancement id → done, or criteria → done
    Advancements(Vec<(String, AdvancementTest)>),
    Predicate(String, bool),
    Level(Ints),
    RotX(f32, f32),
    RotY(f32, f32),
}

/// `advancements={id=done}` (`Ok`) or `{id={criterion=done,...}}` (`Err`)
pub type AdvancementTest = Result<bool, Vec<(String, bool)>>;

/// vanilla `EntitySelector`
#[derive(Clone, Debug)]
pub struct Selector {
    pub max_results: i32,
    pub includes_entities: bool,
    pub world_limited: bool,
    pub predicates: Vec<SelPred>,
    pub range: Option<Doubles>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    /// vanilla `aabb` (relative box from dx/dy/dz)
    pub aabb: Option<[f64; 6]>,
    pub order: Order,
    pub current_entity: bool,
    pub player_name: Option<String>,
    pub uuid: Option<uuid::Uuid>,
    /// `limitToType`
    pub type_limit: Option<String>,
    pub uses_selector: bool,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Limitation {
    #[default]
    None,
    Single,
    Multiple,
}

/// vanilla `InvertableSetOptionState`
#[derive(Default)]
struct Invertable {
    state: Limitation,
    tags: Vec<String>,
}

impl Invertable {
    fn can_parse_element(&self, inverted: bool) -> bool {
        if inverted { self.state != Limitation::Single } else { self.state == Limitation::None }
    }
    fn can_parse_any(&self) -> bool {
        self.state != Limitation::Single
    }
    fn can_parse_tag(&self, tag: &str) -> bool {
        self.state != Limitation::Single && !self.tags.iter().any(|t| t == tag)
    }
    fn mark(&mut self, inverted: bool) {
        self.state = if inverted { Limitation::Multiple } else { Limitation::Single };
    }
    fn mark_tag(&mut self, tag: &str) {
        self.state = Limitation::Multiple;
        self.tags.push(tag.to_owned());
    }
}

/// vanilla `EntitySelectorParser`
struct Parser<'r> {
    r: &'r mut StringReader,
    allow_selectors: bool,
    max_results: i32,
    includes_entities: bool,
    world_limited: bool,
    distance: Option<Doubles>,
    level: Option<Ints>,
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    dx: Option<f64>,
    dy: Option<f64>,
    dz: Option<f64>,
    rot_x: Option<(Option<f32>, Option<f32>)>,
    rot_y: Option<(Option<f32>, Option<f32>)>,
    current_entity: bool,
    player_name: Option<String>,
    uuid: Option<uuid::Uuid>,
    type_limit: Option<String>,
    uses_selectors: bool,
    predicates: Vec<SelPred>,
    order: Order,
    name_opt: Invertable,
    limited: bool,
    sorted: bool,
    gamemode_opt: Invertable,
    team_opt: Invertable,
    type_opt: Invertable,
    scores: bool,
    advancements: bool,
}

/// Which error a selector parse failed with (MessageArgument tolerates the first two).
fn is_selector_type_error(e: &CmdError) -> bool {
    matches!(&e.message.content, mc_protocol::text::Content::Translatable { key, .. } if key == "argument.entity.selector.missing" || key == "argument.entity.selector.unknown")
}

impl<'r> Parser<'r> {
    fn new(r: &'r mut StringReader, allow_selectors: bool) -> Parser<'r> {
        Parser {
            r,
            allow_selectors,
            max_results: 0,
            includes_entities: false,
            world_limited: false,
            distance: None,
            level: None,
            x: None,
            y: None,
            z: None,
            dx: None,
            dy: None,
            dz: None,
            rot_x: None,
            rot_y: None,
            current_entity: false,
            player_name: None,
            uuid: None,
            type_limit: None,
            uses_selectors: false,
            predicates: Vec::new(),
            order: Order::Arbitrary,
            name_opt: Invertable::default(),
            limited: false,
            sorted: false,
            gamemode_opt: Invertable::default(),
            team_opt: Invertable::default(),
            type_opt: Invertable::default(),
            scores: false,
            advancements: false,
        }
    }

    fn err(&self, key: &str) -> CmdError {
        tr(key, vec![]).with_context(self.r)
    }

    fn rollback(&mut self, start: usize, key: &str, arg: Option<&str>) -> CmdError {
        self.r.cursor = start;
        tr(key, arg.map(|a| vec![t(a)]).unwrap_or_default()).with_context(self.r)
    }

    /// vanilla `parse`
    fn parse(mut self) -> CResult<Selector> {
        if self.r.can_read() && self.r.peek() == '@' {
            if !self.allow_selectors {
                return Err(self.err("argument.entity.selector.not_allowed"));
            }
            self.r.skip();
            self.parse_selector()?;
        } else {
            self.parse_name_or_uuid()?;
        }
        self.finalize_predicates();
        Ok(self.selector())
    }

    fn parse_selector(&mut self) -> CResult<()> {
        self.uses_selectors = true;
        if !self.r.can_read() {
            return Err(self.err("argument.entity.selector.missing"));
        }
        let start = self.r.cursor;
        let c = self.r.read();
        let only_alive = match c {
            'a' => {
                self.max_results = i32::MAX;
                self.includes_entities = false;
                self.order = Order::Arbitrary;
                self.type_limit = Some("minecraft:player".into());
                false
            }
            'e' => {
                self.max_results = i32::MAX;
                self.includes_entities = true;
                self.order = Order::Arbitrary;
                true
            }
            'n' => {
                self.max_results = 1;
                self.includes_entities = true;
                self.order = Order::Nearest;
                true
            }
            'p' => {
                self.max_results = 1;
                self.includes_entities = false;
                self.order = Order::Nearest;
                self.type_limit = Some("minecraft:player".into());
                false
            }
            'r' => {
                self.max_results = 1;
                self.includes_entities = false;
                self.order = Order::Random;
                self.type_limit = Some("minecraft:player".into());
                false
            }
            's' => {
                self.max_results = 1;
                self.includes_entities = true;
                self.current_entity = true;
                false
            }
            other => {
                self.r.cursor = start;
                return Err(tr("argument.entity.selector.unknown", vec![t(format!("@{other}"))]).with_context(self.r));
            }
        };
        if only_alive {
            self.predicates.push(SelPred::Alive);
        }
        if self.r.can_read() && self.r.peek() == '[' {
            self.r.skip();
            self.parse_options()?;
        }
        Ok(())
    }

    fn parse_name_or_uuid(&mut self) -> CResult<()> {
        let start = self.r.cursor;
        let name = self.r.read_string()?;
        match java_uuid_from_string(&name) {
            Some(u) => {
                self.uuid = Some(u);
                self.includes_entities = true;
            }
            None => {
                if name.is_empty() || name.encode_utf16().count() > 16 {
                    self.r.cursor = start;
                    return Err(self.err("argument.entity.invalid"));
                }
                self.includes_entities = false;
                self.player_name = Some(name);
            }
        }
        self.max_results = 1;
        Ok(())
    }

    fn should_invert(&mut self) -> bool {
        self.r.skip_whitespace();
        if self.r.can_read() && self.r.peek() == '!' {
            self.r.skip();
            self.r.skip_whitespace();
            return true;
        }
        false
    }

    fn is_tag(&mut self) -> bool {
        self.r.skip_whitespace();
        if self.r.can_read() && self.r.peek() == '#' {
            self.r.skip();
            self.r.skip_whitespace();
            return true;
        }
        false
    }

    /// vanilla `EntitySelectorOptions.get(...).canUse`
    fn can_use(&self, key: &str) -> Option<bool> {
        Some(match key {
            "name" => self.name_opt.can_parse_any(),
            "distance" => self.distance.is_none(),
            "level" => self.level.is_none(),
            "x" => self.x.is_none(),
            "y" => self.y.is_none(),
            "z" => self.z.is_none(),
            "dx" => self.dx.is_none(),
            "dy" => self.dy.is_none(),
            "dz" => self.dz.is_none(),
            "x_rotation" => self.rot_x.is_none(),
            "y_rotation" => self.rot_y.is_none(),
            "limit" => !self.current_entity && !self.limited,
            "sort" => !self.current_entity && !self.sorted,
            "gamemode" => self.gamemode_opt.can_parse_any(),
            "team" => self.team_opt.can_parse_any(),
            "type" => self.type_opt.can_parse_any(),
            "tag" | "nbt" | "predicate" => true,
            "scores" => !self.scores,
            "advancements" => !self.advancements,
            _ => return None,
        })
    }

    fn parse_options(&mut self) -> CResult<()> {
        self.r.skip_whitespace();
        while self.r.can_read() && self.r.peek() != ']' {
            self.r.skip_whitespace();
            let start = self.r.cursor;
            let key = self.r.read_string()?;
            match self.can_use(&key) {
                Some(true) => {}
                Some(false) => return Err(self.rollback(start, "argument.entity.options.inapplicable", Some(&key))),
                None => return Err(self.rollback(start, "argument.entity.options.unknown", Some(&key))),
            }
            self.r.skip_whitespace();
            if !self.r.can_read() || self.r.peek() != '=' {
                return Err(self.rollback(start, "argument.entity.options.valueless", Some(&key)));
            }
            self.r.skip();
            self.r.skip_whitespace();
            self.option(&key)?;
            self.r.skip_whitespace();
            if self.r.can_read() {
                if self.r.peek() == ',' {
                    self.r.skip();
                } else if self.r.peek() == ']' {
                    break;
                } else {
                    return Err(self.err("argument.entity.options.unterminated"));
                }
            }
        }
        if self.r.can_read() {
            self.r.skip();
            return Ok(());
        }
        Err(self.err("argument.entity.options.unterminated"))
    }

    /// vanilla `EntitySelectorOptions` modifiers
    fn option(&mut self, key: &str) -> CResult<()> {
        match key {
            "name" => {
                let start = self.r.cursor;
                let inv = self.should_invert();
                let name = self.r.read_string()?;
                if !self.name_opt.can_parse_element(inv) {
                    return Err(self.rollback(start, "argument.entity.options.inapplicable", Some("name")));
                }
                self.name_opt.mark(inv);
                self.predicates.push(SelPred::Name(name, inv));
            }
            "distance" => {
                let start = self.r.cursor;
                let v = read_double_range(self.r)?;
                if v.min.is_some_and(|m| m < 0.0) || v.max.is_some_and(|m| m < 0.0) {
                    return Err(self.rollback(start, "argument.entity.options.distance.negative", None));
                }
                self.distance = Some(v);
                self.world_limited = true;
            }
            "level" => {
                let start = self.r.cursor;
                let v = read_int_range(self.r)?;
                if v.min.is_some_and(|m| m < 0) || v.max.is_some_and(|m| m < 0) {
                    return Err(self.rollback(start, "argument.entity.options.level.negative", None));
                }
                self.level = Some(v);
                self.includes_entities = false;
            }
            "x" | "y" | "z" | "dx" | "dy" | "dz" => {
                self.world_limited = true;
                let v = Some(self.r.read_double()?);
                match key {
                    "x" => self.x = v,
                    "y" => self.y = v,
                    "z" => self.z = v,
                    "dx" => self.dx = v,
                    "dy" => self.dy = v,
                    _ => self.dz = v,
                }
            }
            "x_rotation" => self.rot_x = Some(read_float_degrees(self.r)?),
            "y_rotation" => self.rot_y = Some(read_float_degrees(self.r)?),
            "limit" => {
                let start = self.r.cursor;
                let n = self.r.read_int()?;
                if n < 1 {
                    return Err(self.rollback(start, "argument.entity.options.limit.toosmall", None));
                }
                self.max_results = n;
                self.limited = true;
            }
            "sort" => {
                let start = self.r.cursor;
                let name = self.r.read_unquoted_string();
                self.order = match name.as_str() {
                    "nearest" => Order::Nearest,
                    "furthest" => Order::Furthest,
                    "random" => Order::Random,
                    "arbitrary" => Order::Arbitrary,
                    _ => return Err(self.rollback(start, "argument.entity.options.sort.irreversible", Some(&name))),
                };
                self.sorted = true;
            }
            "gamemode" => {
                let start = self.r.cursor;
                let inv = self.should_invert();
                if !self.gamemode_opt.can_parse_element(inv) {
                    return Err(self.rollback(start, "argument.entity.options.inapplicable", Some("gamemode")));
                }
                let name = self.r.read_unquoted_string();
                // vanilla GameType.byName (names only)
                let Some(gm) = GameMode::parse(&name).filter(|_| name.parse::<i32>().is_err()) else {
                    return Err(self.rollback(start, "argument.entity.options.mode.invalid", Some(&name)));
                };
                self.includes_entities = false;
                self.predicates.push(SelPred::GameMode(gm, inv));
                self.gamemode_opt.mark(inv);
            }
            "team" => {
                let start = self.r.cursor;
                let inv = self.should_invert();
                let name = self.r.read_unquoted_string();
                if !self.team_opt.can_parse_element(inv) {
                    return Err(self.rollback(start, "argument.entity.options.inapplicable", Some("team")));
                }
                self.predicates.push(SelPred::Team(name, inv));
                self.team_opt.mark(inv);
            }
            "type" => {
                let start = self.r.cursor;
                let inv = self.should_invert();
                if self.is_tag() {
                    if !self.type_opt.can_parse_any() {
                        return Err(self.rollback(start, "argument.entity.options.inapplicable", Some("type")));
                    }
                    let id = read_identifier(self.r)?;
                    if !self.type_opt.can_parse_tag(&id) {
                        return Err(self.rollback(start, "argument.entity.options.inapplicable", Some("type")));
                    }
                    self.predicates.push(SelPred::TypeTag(id.clone(), inv));
                    self.type_opt.mark_tag(&id);
                    return Ok(());
                }
                if !self.type_opt.can_parse_element(inv) {
                    return Err(self.rollback(start, "argument.entity.options.inapplicable", Some("type")));
                }
                let id = read_identifier(self.r)?;
                if mc_data::registries::ENTITY_TYPE.id_of(&id).is_none() {
                    return Err(self.rollback(start, "argument.entity.options.type.invalid", Some(&id)));
                }
                if id == "minecraft:player" && !inv {
                    self.includes_entities = false;
                }
                self.predicates.push(SelPred::Type(id.clone(), inv));
                if !inv {
                    self.type_limit = Some(id);
                }
                self.type_opt.mark(inv);
            }
            "tag" => {
                let inv = self.should_invert();
                let tag = self.r.read_unquoted_string();
                self.predicates.push(SelPred::Tag(tag, inv));
            }
            "nbt" => {
                let inv = self.should_invert();
                let c = super::args::read_compound_arg(self.r)?;
                self.predicates.push(SelPred::Nbt(c, inv));
            }
            "scores" => {
                let r = &mut *self.r;
                let mut expected: Vec<(String, Ints)> = Vec::new();
                r.expect('{')?;
                r.skip_whitespace();
                while r.can_read() && r.peek() != '}' {
                    r.skip_whitespace();
                    let name = r.read_unquoted_string();
                    r.skip_whitespace();
                    r.expect('=')?;
                    r.skip_whitespace();
                    let v = read_int_range(r)?;
                    // vanilla HashMap.put: a repeated objective replaces the earlier range
                    expected.retain(|(n, _)| *n != name);
                    expected.push((name, v));
                    r.skip_whitespace();
                    if r.can_read() && r.peek() == ',' {
                        r.skip();
                    }
                }
                r.expect('}')?;
                if !expected.is_empty() {
                    self.predicates.push(SelPred::Scores(expected));
                }
                self.scores = true;
            }
            "advancements" => {
                let r = &mut *self.r;
                let mut expected: Vec<(String, AdvancementTest)> = Vec::new();
                r.expect('{')?;
                r.skip_whitespace();
                while r.can_read() && r.peek() != '}' {
                    r.skip_whitespace();
                    let name = read_identifier(r)?;
                    r.skip_whitespace();
                    r.expect('=')?;
                    r.skip_whitespace();
                    if r.can_read() && r.peek() == '{' {
                        let mut progress: Vec<(String, bool)> = Vec::new();
                        r.skip_whitespace();
                        r.expect('{')?;
                        r.skip_whitespace();
                        while r.can_read() && r.peek() != '}' {
                            r.skip_whitespace();
                            let criterion = r.read_unquoted_string();
                            r.skip_whitespace();
                            r.expect('=')?;
                            r.skip_whitespace();
                            let v = r.read_boolean()?;
                            progress.retain(|(n, _)| *n != criterion);
                            progress.push((criterion, v));
                            r.skip_whitespace();
                            if r.can_read() && r.peek() == ',' {
                                r.skip();
                            }
                        }
                        r.skip_whitespace();
                        r.expect('}')?;
                        r.skip_whitespace();
                        expected.retain(|(n, _)| *n != name);
                        expected.push((name, Err(progress)));
                    } else {
                        let v = r.read_boolean()?;
                        expected.retain(|(n, _)| *n != name);
                        expected.push((name, Ok(v)));
                    }
                    r.skip_whitespace();
                    if r.can_read() && r.peek() == ',' {
                        r.skip();
                    }
                }
                r.expect('}')?;
                if !expected.is_empty() {
                    self.predicates.push(SelPred::Advancements(expected));
                    self.includes_entities = false;
                }
                self.advancements = true;
            }
            "predicate" => {
                let inv = self.should_invert();
                let id = read_identifier(self.r)?;
                self.predicates.push(SelPred::Predicate(id, inv));
            }
            _ => unreachable!("checked by can_use"),
        }
        Ok(())
    }

    fn finalize_predicates(&mut self) {
        let wrap = crate::physics::wrap_degrees;
        if let Some((min, max)) = self.rot_x {
            self.predicates.push(SelPred::RotX(wrap(min.unwrap_or(0.0)), wrap(max.unwrap_or(359.0))));
        }
        if let Some((min, max)) = self.rot_y {
            self.predicates.push(SelPred::RotY(wrap(min.unwrap_or(0.0)), wrap(max.unwrap_or(359.0))));
        }
        if let Some(l) = self.level {
            self.predicates.push(SelPred::Level(l));
        }
    }

    fn selector(self) -> Selector {
        let aabb = if self.dx.is_some() || self.dy.is_some() || self.dz.is_some() {
            Some(create_aabb(self.dx.unwrap_or(0.0), self.dy.unwrap_or(0.0), self.dz.unwrap_or(0.0)))
        } else {
            self.distance.and_then(|d| d.max).map(|max| [-max, -max, -max, max + 1.0, max + 1.0, max + 1.0])
        };
        Selector {
            max_results: self.max_results,
            includes_entities: self.includes_entities,
            world_limited: self.world_limited,
            predicates: self.predicates,
            range: self.distance,
            x: self.x,
            y: self.y,
            z: self.z,
            aabb,
            order: self.order,
            current_entity: self.current_entity,
            player_name: self.player_name,
            uuid: self.uuid,
            type_limit: self.type_limit,
            uses_selector: self.uses_selectors,
        }
    }
}

/// vanilla `EntitySelectorParser.createAabb`
fn create_aabb(x: f64, y: f64, z: f64) -> [f64; 6] {
    let (xn, yn, zn) = (x < 0.0, y < 0.0, z < 0.0);
    [
        if xn { x } else { 0.0 },
        if yn { y } else { 0.0 },
        if zn { z } else { 0.0 },
        (if xn { 0.0 } else { x }) + 1.0,
        (if yn { 0.0 } else { y }) + 1.0,
        (if zn { 0.0 } else { z }) + 1.0,
    ]
}

/// Java `UUID.fromString`: five hex groups separated by '-', each group at most its width in
/// value (lenient on leading zeros, like Java's parser).
pub fn java_uuid_from_string(s: &str) -> Option<uuid::Uuid> {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5 || s.len() > 36 {
        return None;
    }
    let mut vals = [0u64; 5];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        vals[i] = u64::from_str_radix(p, 16).ok()?;
    }
    let msb = (vals[0] << 32) | ((vals[1] & 0xffff) << 16) | (vals[2] & 0xffff);
    let lsb = ((vals[3] & 0xffff) << 48) | (vals[4] & 0xffff_ffff_ffff);
    Some(uuid::Uuid::from_u64_pair(msb, lsb))
}

// ---- argument entry points -------------------------------------------------------------------

/// vanilla `EntityArgument.parse`
pub fn parse_entity_argument(r: &mut StringReader, src: &CmdSource, single: bool, players_only: bool) -> CResult<Selector> {
    let sel = Parser::new(r, src.allow_selectors()).parse()?;
    if sel.max_results > 1 && single {
        r.cursor = 0;
        return Err(tr(if players_only { "argument.player.toomany" } else { "argument.entity.toomany" }, vec![]).with_context(r));
    }
    if sel.includes_entities && players_only && !sel.current_entity {
        r.cursor = 0;
        return Err(tr("argument.player.entities", vec![]).with_context(r));
    }
    Ok(sel)
}

/// vanilla `GameProfileArgument.parse`: a selector (players only) or a name (to the next space)
pub fn parse_game_profile(r: &mut StringReader, src: &CmdSource) -> CResult<Selector> {
    if r.can_read() && r.peek() == '@' {
        let sel = Parser::new(r, src.allow_selectors()).parse()?;
        if sel.includes_entities {
            return Err(tr("argument.player.entities", vec![]).with_context(r));
        }
        return Ok(sel);
    }
    let start = r.cursor;
    while r.can_read() && r.peek() != ' ' {
        r.skip();
    }
    let name = r.slice(start, r.cursor);
    Ok(Selector {
        max_results: 1,
        includes_entities: false,
        world_limited: false,
        predicates: Vec::new(),
        range: None,
        x: None,
        y: None,
        z: None,
        aabb: None,
        order: Order::Arbitrary,
        current_entity: false,
        player_name: Some(name),
        uuid: None,
        type_limit: None,
        uses_selector: false,
    })
}

/// vanilla `ScoreHolderArgument.parse`
pub fn read_score_holder(r: &mut StringReader, src: &CmdSource, multiple: bool) -> CResult<ScoreHolder> {
    if r.can_read() && r.peek() == '@' {
        let sel = Parser::new(r, src.allow_selectors()).parse()?;
        if !multiple && sel.max_results > 1 {
            return Err(tr("argument.entity.toomany", vec![]).with_context(r));
        }
        return Ok(ScoreHolder::Selector(Box::new(sel)));
    }
    let start = r.cursor;
    while r.can_read() && r.peek() != ' ' {
        r.skip();
    }
    let text = r.slice(start, r.cursor);
    if text == "*" {
        return Ok(ScoreHolder::All);
    }
    Ok(ScoreHolder::Name(text))
}

/// vanilla `MessageArgument.Message.parseText`
pub fn read_message(r: &mut StringReader, src: &CmdSource) -> CResult<Arg> {
    if r.remaining_len() > 256 {
        return Err(tr("argument.message.too_long", vec![t(r.remaining_len().to_string()), t("256")]));
    }
    let text = r.remaining();
    if !src.allow_selectors() {
        r.cursor = r.total_len();
        return Ok(Arg::Message(text, Vec::new()));
    }
    let offset = r.cursor;
    let mut parts = Vec::new();
    while r.can_read() {
        if r.peek() == '@' {
            let start = r.cursor;
            match Parser::new(r, true).parse() {
                Ok(sel) => parts.push((start - offset, r.cursor - offset, sel)),
                Err(e) if is_selector_type_error(&e) => r.cursor = start + 1,
                Err(e) => return Err(e),
            }
        } else {
            r.skip();
        }
    }
    Ok(Arg::Message(text, parts))
}

/// vanilla `DisplaySlot` names
pub fn is_display_slot(s: &str) -> bool {
    matches!(s, "list" | "sidebar" | "below_name") || s.strip_prefix("sidebar.team.").is_some_and(super::text::is_named_color)
}

/// vanilla `SlotRanges.nameToIds`
pub fn slot_index(name: &str) -> Option<Vec<i32>> {
    let range = |prefix: &str, offset: i32, size: i32| -> Option<Vec<i32>> {
        let rest = name.strip_prefix(prefix)?;
        if rest == "*" {
            return Some((offset..offset + size).collect());
        }
        // exact decimal index names only ("container.0", not "container.00")
        let i: i32 = rest.parse().ok()?;
        (i >= 0 && i < size && i.to_string() == rest).then(|| vec![offset + i])
    };
    let single = match name {
        "contents" => Some(vec![0]),
        "weapon" | "weapon.mainhand" => Some(vec![98]),
        "weapon.offhand" => Some(vec![99]),
        "weapon.*" => Some(vec![98, 99]),
        "armor.head" => Some(vec![103]),
        "armor.chest" => Some(vec![102]),
        "armor.legs" => Some(vec![101]),
        "armor.feet" => Some(vec![100]),
        "armor.body" => Some(vec![105]),
        "armor.*" => Some(vec![103, 102, 101, 100, 105]),
        "saddle" => Some(vec![106]),
        "horse.chest" | "player.cursor" => Some(vec![499]),
        _ => None,
    };
    single
        .or_else(|| range("container.", 0, 54))
        .or_else(|| range("hotbar.", 0, 9))
        .or_else(|| range("inventory.", 9, 27))
        .or_else(|| range("enderchest.", 200, 27))
        .or_else(|| range("mob.inventory.", 300, 8))
        .or_else(|| range("horse.", 500, 15))
        .or_else(|| range("player.crafting.", 500, 4))
}

// ---- evaluation (vanilla EntitySelector.findEntities / findPlayers) ---------------------------

/// Facts about a target needed by selector predicates.
struct Facts {
    type_name: String,
    name: String,
    pos: Vec3,
    bb: [f64; 6],
    x_rot: f32,
    y_rot: f32,
    alive: bool,
    tags: Vec<String>,
    game_mode: Option<GameMode>,
    xp_level: Option<i32>,
    score_name: String,
}

fn facts(g: &Game, t: Target) -> Option<Facts> {
    match t {
        Target::Player(i) => {
            let p = g.players.get(i)?;
            let bb = p.bounding_box();
            Some(Facts {
                type_name: "minecraft:player".into(),
                name: p.profile.name.clone(),
                pos: p.pos,
                bb: [bb.min[0], bb.min[1], bb.min[2], bb.max[0], bb.max[1], bb.max[2]],
                x_rot: p.x_rot,
                y_rot: p.y_rot,
                alive: true,
                tags: super::player_tags(&p.profile.id),
                game_mode: Some(p.game_mode),
                xp_level: Some(p.experience_level),
                score_name: p.profile.name.clone(),
            })
        }
        Target::Entity { level, id } => {
            let l = g.levels.get(level)?;
            let e = l.entities.get(l.entities.handle_of_id(id)?)?;
            let b = &e.base;
            let bb = b.bb();
            let type_name = mc_data::registries::ENTITY_TYPE.name_of(b.kind.0 as u32).unwrap_or("minecraft:pig").to_owned();
            let name = custom_name_plain(&b.raw).unwrap_or_else(|| default_entity_name(&type_name));
            Some(Facts {
                type_name,
                name,
                pos: b.pos,
                bb: [bb.min[0], bb.min[1], bb.min[2], bb.max[0], bb.max[1], bb.max[2]],
                x_rot: b.x_rot,
                y_rot: b.y_rot,
                alive: b.is_alive_living(),
                tags: b.tags.clone(),
                game_mode: None,
                xp_level: None,
                score_name: b.uuid.to_string(),
            })
        }
    }
}

fn custom_name_plain(raw: &Compound) -> Option<String> {
    raw.get("CustomName").map(super::text::tag_plain)
}

/// English entity type name (vanilla `EntityType.getDescription` in en_us), from the type id.
fn default_entity_name(type_name: &str) -> String {
    let path = type_name.strip_prefix("minecraft:").unwrap_or(type_name);
    let mut out = String::new();
    for (i, w) in path.split('_').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut c = w.chars();
        if let Some(f) = c.next() {
            out.extend(f.to_uppercase());
            out.push_str(c.as_str());
        }
    }
    out
}

fn bb_intersects(a: &[f64; 6], b: &[f64; 6]) -> bool {
    a[0] < b[3] && a[3] > b[0] && a[1] < b[4] && a[4] > b[1] && a[2] < b[5] && a[5] > b[2]
}

fn test_pred(p: &SelPred, f: &Facts, g: &mut Game, t: Target) -> bool {
    match p {
        SelPred::Alive => f.alive,
        SelPred::Name(n, inv) => (f.name == *n) != *inv,
        SelPred::GameMode(gm, inv) => f.game_mode.is_some_and(|m| (m == *gm) ^ inv),
        SelPred::Team(name, inv) => {
            let cur = super::scoreboard::with(|sb| sb.team_of(&f.score_name)).unwrap_or_default();
            (cur == *name) != *inv
        }
        SelPred::Type(ty, inv) => (f.type_name == *ty) != *inv,
        SelPred::TypeTag(tag, inv) => {
            let res = crate::item::resources::get();
            let id = mc_data::registries::ENTITY_TYPE.id_of(&f.type_name);
            let has = id.is_some_and(|id| res.tag_ids("minecraft:entity_type", tag).is_some_and(|v| v.contains(&id)));
            has != *inv
        }
        SelPred::Tag(tag, inv) => {
            if tag.is_empty() {
                f.tags.is_empty() != *inv
            } else {
                f.tags.iter().any(|x| x == tag) != *inv
            }
        }
        SelPred::Nbt(c, inv) => {
            let Some(nbt) = target_nbt(g, t) else {
                crate::predicate::warn_once("unimplemented: selector nbt= for this entity (no save available)");
                return *inv;
            };
            crate::predicate::compare_nbt(Some(&Tag::Compound(c.clone())), Some(&Tag::Compound(nbt)), true) != *inv
        }
        SelPred::Scores(list) => super::scoreboard::with(|sb| {
            list.iter().all(|(obj, range)| sb.has_objective(obj) && sb.get_score(&f.score_name, obj).is_some_and(|v| range.matches(v)))
        }),
        SelPred::Advancements(_) => {
            crate::predicate::warn_once("unimplemented: selector advancements= (advancement progress)");
            false
        }
        SelPred::Predicate(id, inv) => super::exec::test_predicate_on(g, t, id).map(|b| b != *inv).unwrap_or(false),
        SelPred::Level(r) => f.xp_level.is_some_and(|l| r.matches(l)),
        SelPred::RotX(min, max) => rot_in(f.x_rot, *min, *max),
        SelPred::RotY(min, max) => rot_in(f.y_rot, *min, *max),
    }
}

fn rot_in(v: f32, min: f32, max: f32) -> bool {
    let r = crate::physics::wrap_degrees(v);
    if min > max { r >= min || r <= max } else { r >= min && r <= max }
}

/// NBT of a target as vanilla `saveWithoutId` (+ `SelectedItem` for players).
pub fn target_nbt(g: &Game, t: Target) -> Option<Compound> {
    match t {
        Target::Player(i) => {
            let p = g.players.get(i)?;
            let dim = g.levels.get(p.level).map(|l| l.name.clone()).unwrap_or_default();
            let mut c = crate::game::inventory::player_nbt(p, &dim);
            if let Some(n) = p.held_item().to_nbt() {
                c.insert("SelectedItem".into(), Tag::Compound(n));
            }
            Some(c)
        }
        Target::Entity { level, id } => {
            let l = g.levels.get(level)?;
            let e = l.entities.get(l.entities.handle_of_id(id)?)?;
            let mut c = crate::entity::persist::save(e)?;
            c.shift_remove("id");
            Some(c)
        }
    }
}

impl Selector {
    fn check_permissions(&self, src: &CmdSource) -> CResult<()> {
        if self.uses_selector && !src.allow_selectors() {
            return Err(tr("argument.entity.selector.not_allowed", vec![]));
        }
        Ok(())
    }

    fn position(&self, src: &CmdSource) -> Vec3 {
        Vec3::new(self.x.unwrap_or(src.pos.x), self.y.unwrap_or(src.pos.y), self.z.unwrap_or(src.pos.z))
    }

    fn matches(&self, g: &mut Game, t: Target, pos: Vec3, abs: Option<&[f64; 6]>) -> bool {
        let Some(f) = facts(g, t) else { return false };
        for p in &self.predicates {
            if !test_pred(p, &f, g, t) {
                return false;
            }
        }
        if let Some(b) = abs
            && !bb_intersects(b, &f.bb)
        {
            return false;
        }
        if let Some(r) = &self.range {
            let (dx, dy, dz) = (f.pos.x - pos.x, f.pos.y - pos.y, f.pos.z - pos.z);
            if !r.matches_sqr(dx * dx + dy * dy + dz * dz) {
                return false;
            }
        }
        true
    }

    fn abs_aabb(&self, pos: Vec3) -> Option<[f64; 6]> {
        self.aabb.map(|a| [a[0] + pos.x, a[1] + pos.y, a[2] + pos.z, a[3] + pos.x, a[4] + pos.y, a[5] + pos.z])
    }

    fn result_limit(&self) -> usize {
        if self.order == Order::Arbitrary { self.max_results.max(0) as usize } else { usize::MAX }
    }

    fn sort_and_limit(&self, g: &Game, pos: Vec3, mut v: Vec<Target>) -> Vec<Target> {
        if v.len() > 1 {
            let dist = |t: &Target| {
                facts(g, *t).map(|f| (f.pos.x - pos.x).powi(2) + (f.pos.y - pos.y).powi(2) + (f.pos.z - pos.z).powi(2)).unwrap_or(f64::MAX)
            };
            match self.order {
                Order::Arbitrary => {}
                Order::Nearest => v.sort_by(|a, b| dist(a).total_cmp(&dist(b))),
                Order::Furthest => v.sort_by(|a, b| dist(b).total_cmp(&dist(a))),
                Order::Random => {
                    use rand::seq::SliceRandom;
                    v.shuffle(&mut rand::thread_rng());
                }
            }
        }
        v.truncate(self.max_results.max(0) as usize);
        v
    }

    /// vanilla `findPlayers`
    pub fn find_players(&self, g: &mut Game, src: &CmdSource) -> CResult<Vec<usize>> {
        self.check_permissions(src)?;
        if let Some(n) = &self.player_name {
            return Ok(g.players.iter().position(|p| p.profile.name.eq_ignore_ascii_case(n)).into_iter().collect());
        }
        if let Some(u) = &self.uuid {
            return Ok(g.players.iter().position(|p| p.profile.id == *u).into_iter().collect());
        }
        let pos = self.position(src);
        let abs = self.abs_aabb(pos);
        if self.current_entity {
            if let Some(Target::Player(i)) = src.entity
                && self.matches(g, Target::Player(i), pos, abs.as_ref())
            {
                return Ok(vec![i]);
            }
            return Ok(Vec::new());
        }
        let limit = self.result_limit();
        let mut out = Vec::new();
        for i in 0..g.players.len() {
            if self.world_limited && g.players[i].level != src.level {
                continue;
            }
            if self.matches(g, Target::Player(i), pos, abs.as_ref()) {
                out.push(Target::Player(i));
                if out.len() >= limit {
                    if !self.world_limited {
                        return Ok(out.into_iter().map(player_index).collect());
                    }
                    break;
                }
            }
        }
        Ok(self.sort_and_limit(g, pos, out).into_iter().map(player_index).collect())
    }

    /// vanilla `findEntities` (players are listed before the level's entities)
    pub fn find_entities(&self, g: &mut Game, src: &CmdSource) -> CResult<Vec<Target>> {
        self.check_permissions(src)?;
        if !self.includes_entities {
            return Ok(self.find_players(g, src)?.into_iter().map(Target::Player).collect());
        }
        if let Some(n) = &self.player_name {
            return Ok(g.players.iter().position(|p| p.profile.name.eq_ignore_ascii_case(n)).map(Target::Player).into_iter().collect());
        }
        if let Some(u) = &self.uuid {
            if let Some(i) = g.players.iter().position(|p| p.profile.id == *u) {
                return Ok(vec![Target::Player(i)]);
            }
            for (li, l) in g.levels.iter().enumerate() {
                if let Some(e) = l.entities.handle_of_uuid(u).and_then(|h| l.entities.get(h)) {
                    return Ok(vec![Target::Entity { level: li, id: e.base.id }]);
                }
            }
            return Ok(Vec::new());
        }
        let pos = self.position(src);
        let abs = self.abs_aabb(pos);
        if self.current_entity {
            if let Some(e) = src.entity
                && self.matches(g, e, pos, abs.as_ref())
            {
                return Ok(vec![e]);
            }
            return Ok(Vec::new());
        }
        let limit = self.result_limit();
        let levels: Vec<usize> = if self.world_limited { vec![src.level] } else { (0..g.levels.len()).collect() };
        let mut out: Vec<Target> = Vec::new();
        for li in levels {
            if out.len() >= limit {
                break;
            }
            let mut cands: Vec<Target> = Vec::new();
            if self.type_limit.as_deref().is_none_or(|t| t == "minecraft:player") {
                cands.extend((0..g.players.len()).filter(|i| g.players[*i].level == li).map(Target::Player));
            }
            if self.type_limit.as_deref() != Some("minecraft:player")
                && let Some(l) = g.levels.get(li)
            {
                for h in l.entities.tick_snapshot() {
                    if let Some(e) = l.entities.get(h) {
                        cands.push(Target::Entity { level: li, id: e.base.id });
                    }
                }
            }
            for c in cands {
                if self.matches(g, c, pos, abs.as_ref()) {
                    out.push(c);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(self.sort_and_limit(g, pos, out))
    }

    /// vanilla `findSingleEntity`
    pub fn find_single_entity(&self, g: &mut Game, src: &CmdSource) -> CResult<Target> {
        let v = self.find_entities(g, src)?;
        match v.len() {
            0 => Err(tr("argument.entity.notfound.entity", vec![])),
            1 => Ok(v[0]),
            _ => Err(tr("argument.entity.toomany", vec![])),
        }
    }

    /// vanilla `findSinglePlayer`
    pub fn find_single_player(&self, g: &mut Game, src: &CmdSource) -> CResult<usize> {
        let v = self.find_players(g, src)?;
        if v.len() != 1 {
            return Err(tr("argument.entity.notfound.player", vec![]));
        }
        Ok(v[0])
    }
}

fn player_index(t: Target) -> usize {
    match t {
        Target::Player(i) => i,
        Target::Entity { .. } => usize::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> CResult<Selector> {
        let src = CmdSource::console_for_tests();
        let mut r = StringReader::new(s);
        parse_entity_argument(&mut r, &src, false, false)
    }

    #[test]
    fn selector_parse_rules() {
        let s = p("@e[type=minecraft:pig,limit=3,sort=nearest]").unwrap();
        assert_eq!(s.max_results, 3);
        assert_eq!(s.type_limit.as_deref(), Some("minecraft:pig"));
        // only one positive type
        let e = p("@e[type=pig,type=cow]").unwrap_err();
        assert!(e.plain().contains("argument.entity.options.inapplicable"));
        assert_eq!(e.cursor, 12);
        // negatives can repeat
        assert!(p("@e[type=!pig,type=!cow]").is_ok());
        assert!(p("@s[limit=1]").unwrap_err().plain().contains("inapplicable"));
        assert!(p("@x").unwrap_err().plain().contains("argument.entity.selector.unknown"));
        assert!(p("@e[foo=1]").unwrap_err().plain().contains("argument.entity.options.unknown"));
        assert!(p("@e[distance=-1]").unwrap_err().plain().contains("distance.negative"));
        assert!(p("@e[limit=0]").unwrap_err().plain().contains("limit.toosmall"));
        assert!(p("@e[tag=a").unwrap_err().plain().contains("unterminated"));
        assert!(p("Notch").is_ok());
        assert!(p("abcdefghijklmnopq").unwrap_err().plain().contains("argument.entity.invalid"));
        let s = p("01234567-89ab-cdef-0123-456789abcdef").unwrap();
        assert!(s.uuid.is_some() && s.includes_entities);
        // single-entity argument: error at cursor 0
        let src = CmdSource::console_for_tests();
        let mut r = StringReader::new("@e");
        let e = parse_entity_argument(&mut r, &src, true, false).unwrap_err();
        assert_eq!(e.cursor, 0);
        let mut r = StringReader::new("@e[type=pig]");
        assert!(parse_entity_argument(&mut r, &src, false, true).unwrap_err().plain().contains("argument.player.entities"));
        assert!(
            slot_index("container.5") == Some(vec![5]) && slot_index("armor.*").unwrap().len() == 5 && slot_index("hotbar.9").is_none()
        );
    }
}
