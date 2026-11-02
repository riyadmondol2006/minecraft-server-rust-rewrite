//! Entity and damage-source predicates (vanilla `EntityPredicate` with its dispatched
//! `EntitySubPredicate` map, `DamageSourcePredicate`).
//!
//! Entities are evaluated through an [`EntitySnapshot`]: what the predicates read from vanilla's
//! `Entity` (type, position, flags, equipment, NBT, player state, vehicle/passengers, ...).
//! Snapshots are built by `loot::world` from mcrs players and entities; fields mcrs does not
//! model are `None`, and sub-predicates that need them evaluate to `false` with a one-time
//! `unimplemented:` warning.
//!
//! OWNERSHIP: agent C (entity state itself belongs to agent A).

use std::borrow::Cow;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use serde_json::Value;
use uuid::Uuid;

use super::block::LocationPredicate;
use super::{
    ComponentMatchers, ComponentPredicate, Doubles, IdSet, Ints, ItemPredicate, NameSet, NbtPredicate, PResult, Tags, WorldView, obj,
    opt_bool, parse_id_set, parse_name_set, warn_once,
};
use crate::item::ItemStack;

/// What predicates can read from an entity.
#[derive(Clone, Debug, Default)]
pub struct EntitySnapshot {
    /// `minecraft:entity_type` registry name
    pub type_name: String,
    pub uuid: Uuid,
    pub name: String,
    pub pos: Vec3,
    pub delta: Vec3,
    pub fall_distance: f64,
    pub on_ground: bool,
    pub on_fire: bool,
    pub crouching: bool,
    pub sprinting: bool,
    pub swimming: bool,
    pub in_water: Option<bool>,
    pub tick_count: i32,
    /// LivingEntity only
    pub living: Option<LivingSnapshot>,
    pub player: Option<PlayerSnapshot>,
    /// vanilla `saveWithoutId` output (+ `SelectedItem` for players)
    pub nbt: Option<Compound>,
    /// Entity data components (`minecraft:sheep/color`, `minecraft:cat/variant`, ...)
    pub components: Compound,
    pub vehicle: Option<Box<EntitySnapshot>>,
    pub passengers: Vec<EntitySnapshot>,
    pub team: Option<String>,
    /// Type-specific values (`sheared`, `size`, `is_captain`, ...)
    pub sheep_sheared: Option<bool>,
    pub cube_size: Option<i32>,
}

/// (effect id, amplifier, duration, ambient, visible)
pub type EffectSnapshot = (String, i32, i32, bool, bool);
/// (effect id, amplifier range, duration range, ambient, visible)
pub type EffectTest = (String, Ints, Ints, Option<bool>, Option<bool>);

#[derive(Clone, Debug, Default)]
pub struct LivingSnapshot {
    pub is_baby: bool,
    pub fall_flying: bool,
    /// mainhand, offhand, feet, legs, chest, head, body, saddle
    pub equipment: Vec<(&'static str, ItemStack)>,
    /// (effect id, amplifier, duration, ambient, visible)
    pub effects: Option<Vec<EffectSnapshot>>,
}

#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    pub game_mode: &'static str,
    pub experience_level: i32,
    pub food: i32,
    pub saturation: f32,
    pub flying: bool,
}

impl EntitySnapshot {
    pub fn item_by_slot(&self, slot: &str) -> ItemStack {
        self.living.as_ref().and_then(|l| l.equipment.iter().find(|(s, _)| *s == slot).map(|(_, i)| i.clone())).unwrap_or(ItemStack::EMPTY)
    }
}

/// One dispatched entity sub-predicate.
#[derive(Clone, Debug)]
pub enum SubPredicate {
    Type(IdSet),
    Location(LocationPredicate),
    SteppingOn(LocationPredicate),
    MovementAffectedBy(LocationPredicate),
    Distance(DistancePredicate),
    Movement { x: Doubles, y: Doubles, z: Doubles, speed: Doubles, horizontal: Doubles, vertical: Doubles, fall: Doubles },
    Effects(Vec<EffectTest>),
    Nbt(NbtPredicate),
    Flags(Vec<(&'static str, bool)>),
    PeriodicTick(i32),
    Vehicle(Box<EntityPredicate>),
    Passenger(Box<EntityPredicate>),
    Targeted(Box<EntityPredicate>),
    Team(String),
    Equipment(Vec<(&'static str, ItemPredicate)>),
    Components(ComponentMatchers),
    PartialComponents(Vec<ComponentPredicate>),
    EntityTags { any_of: Option<Vec<String>>, all_of: Option<Vec<String>>, none_of: Option<Vec<String>> },
    Player { level: Ints, food: Ints, saturation: Doubles, game_modes: Option<Vec<String>>, rest: bool },
    Sheep { sheared: Option<bool> },
    CubeMob(Ints),
    Raider { has_raid: bool, is_captain: bool },
    Unimplemented(String),
}

/// vanilla `DistancePredicate`
#[derive(Clone, Copy, Debug, Default)]
pub struct DistancePredicate {
    pub x: Doubles,
    pub y: Doubles,
    pub z: Doubles,
    pub horizontal: Doubles,
    pub absolute: Doubles,
}

impl DistancePredicate {
    pub fn parse(v: &Value) -> PResult<DistancePredicate> {
        let o = obj(v)?;
        Ok(DistancePredicate {
            x: Doubles::parse_opt(o.get("x"))?,
            y: Doubles::parse_opt(o.get("y"))?,
            z: Doubles::parse_opt(o.get("z"))?,
            horizontal: Doubles::parse_opt(o.get("horizontal"))?,
            absolute: Doubles::parse_opt(o.get("absolute"))?,
        })
    }
    /// vanilla matches(x0, y0, z0, x1, y1, z1) (`Mth.abs` on floats of the deltas)
    pub fn matches(&self, a: Vec3, b: Vec3) -> bool {
        let (xd, yd, zd) = ((a.x - b.x) as f32, (a.y - b.y) as f32, (a.z - b.z) as f32);
        self.x.matches(xd.abs() as f64)
            && self.y.matches(yd.abs() as f64)
            && self.z.matches(zd.abs() as f64)
            && self.horizontal.matches_sqr((xd * xd + zd * zd) as f64)
            && self.absolute.matches_sqr((xd * xd + yd * yd + zd * zd) as f64)
    }
}

/// vanilla `EntityPredicate` (map of sub-predicates; evaluation order: entity_type first,
/// vehicle/passenger/targeted/lightning/player last but one, nbt last)
#[derive(Clone, Debug, Default)]
pub struct EntityPredicate {
    pub parts: Vec<SubPredicate>,
}

fn order(p: &SubPredicate) -> i32 {
    match p {
        SubPredicate::Type(_) => -1,
        SubPredicate::Vehicle(_) | SubPredicate::Passenger(_) | SubPredicate::Targeted(_) | SubPredicate::Player { .. } => 1,
        SubPredicate::Unimplemented(n) if n == "minecraft:type_specific/lightning" => 1,
        SubPredicate::Nbt(_) => 2,
        _ => 0,
    }
}

const EQUIPMENT_SLOTS: [&str; 7] = ["head", "chest", "legs", "feet", "body", "mainhand", "offhand"];

impl EntityPredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<EntityPredicate> {
        let mut parts = Vec::new();
        for (k, v) in obj(v)? {
            let name = mc_registry::qualified(k);
            parts.push(parse_sub(&name, v, tags)?);
        }
        // vanilla sorts by PREDICATE_TYPE_ORDER (stable sort over the map's iteration order)
        parts.sort_by_key(order);
        Ok(EntityPredicate { parts })
    }

    /// vanilla matches(level, position, entity)
    pub fn matches(&self, w: &dyn WorldView, origin: Option<Vec3>, e: Option<&EntitySnapshot>) -> bool {
        let Some(e) = e else { return false };
        self.parts.iter().all(|p| sub_matches(p, w, origin, e))
    }
}

fn names(v: &Value) -> PResult<Vec<String>> {
    match v {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_owned).ok_or_else(|| "expected strings".to_owned())).collect(),
        _ => Err("expected a list of strings".into()),
    }
}

fn parse_sub(name: &str, v: &Value, tags: &Tags) -> PResult<SubPredicate> {
    Ok(match name {
        "minecraft:entity_type" => SubPredicate::Type(parse_id_set(v, "minecraft:entity_type", tags)?),
        "minecraft:location" => SubPredicate::Location(LocationPredicate::parse(v, tags)?),
        "minecraft:stepping_on" => SubPredicate::SteppingOn(LocationPredicate::parse(v, tags)?),
        "minecraft:movement_affected_by" => SubPredicate::MovementAffectedBy(LocationPredicate::parse(v, tags)?),
        "minecraft:distance" => SubPredicate::Distance(DistancePredicate::parse(v)?),
        "minecraft:movement" => {
            let o = obj(v)?;
            SubPredicate::Movement {
                x: Doubles::parse_opt(o.get("x"))?,
                y: Doubles::parse_opt(o.get("y"))?,
                z: Doubles::parse_opt(o.get("z"))?,
                speed: Doubles::parse_opt(o.get("speed"))?,
                horizontal: Doubles::parse_opt(o.get("horizontal_speed"))?,
                vertical: Doubles::parse_opt(o.get("vertical_speed"))?,
                fall: Doubles::parse_opt(o.get("fall_distance"))?,
            }
        }
        "minecraft:effects" => {
            let mut out = Vec::new();
            for (k, e) in obj(v)? {
                let o = obj(e)?;
                out.push((
                    mc_registry::qualified(k),
                    Ints::parse_opt(o.get("amplifier"))?,
                    Ints::parse_opt(o.get("duration"))?,
                    opt_bool(o, "ambient")?,
                    opt_bool(o, "visible")?,
                ));
            }
            SubPredicate::Effects(out)
        }
        "minecraft:nbt" => SubPredicate::Nbt(NbtPredicate::parse(v)?),
        "minecraft:flags" => {
            let o = obj(v)?;
            let mut f = Vec::new();
            for k in [
                "is_on_ground",
                "is_on_fire",
                "is_sneaking",
                "is_sprinting",
                "is_swimming",
                "is_flying",
                "is_baby",
                "is_in_water",
                "is_fall_flying",
            ] {
                if let Some(b) = opt_bool(o, k)? {
                    f.push((k, b));
                }
            }
            SubPredicate::Flags(f)
        }
        "minecraft:periodic_tick" => {
            let n = v.as_i64().filter(|n| *n > 0).ok_or("periodic_tick must be a positive int")?;
            SubPredicate::PeriodicTick(n as i32)
        }
        "minecraft:vehicle" => SubPredicate::Vehicle(Box::new(EntityPredicate::parse(v, tags)?)),
        "minecraft:passenger" => SubPredicate::Passenger(Box::new(EntityPredicate::parse(v, tags)?)),
        "minecraft:targeted_entity" => SubPredicate::Targeted(Box::new(EntityPredicate::parse(v, tags)?)),
        "minecraft:team" => SubPredicate::Team(v.as_str().ok_or("team must be a string")?.to_owned()),
        "minecraft:equipment" => {
            let o = obj(v)?;
            let mut out = Vec::new();
            for s in EQUIPMENT_SLOTS {
                if let Some(p) = o.get(s) {
                    out.push((s, ItemPredicate::parse(p, tags)?));
                }
            }
            SubPredicate::Equipment(out)
        }
        "minecraft:components" => {
            let mut m = serde_json::Map::new();
            m.insert("components".into(), v.clone());
            SubPredicate::Components(ComponentMatchers::parse(&m, tags)?)
        }
        "minecraft:predicates" => {
            let mut out = Vec::new();
            for (k, e) in obj(v)? {
                out.push(ComponentPredicate::parse(&mc_registry::qualified(k), e, tags)?);
            }
            SubPredicate::PartialComponents(out)
        }
        "minecraft:entity_tags" => {
            let o = obj(v)?;
            SubPredicate::EntityTags {
                any_of: o.get("any_of").map(names).transpose()?,
                all_of: o.get("all_of").map(names).transpose()?,
                none_of: o.get("none_of").map(names).transpose()?,
            }
        }
        "minecraft:type_specific/player" => {
            let o = obj(v)?;
            let food = o.get("food").map(obj).transpose()?;
            let rest = ["stats", "recipes", "advancements", "looking_at", "input"].iter().any(|k| o.contains_key(*k));
            SubPredicate::Player {
                level: Ints::parse_opt(o.get("level"))?,
                food: Ints::parse_opt(food.and_then(|f| f.get("level")))?,
                saturation: Doubles::parse_opt(food.and_then(|f| f.get("saturation")))?,
                game_modes: o.get("gamemode").map(names).transpose()?,
                rest,
            }
        }
        "minecraft:type_specific/sheep" => SubPredicate::Sheep { sheared: opt_bool(obj(v)?, "sheared")? },
        "minecraft:type_specific/cube_mob" => SubPredicate::CubeMob(Ints::parse_opt(obj(v)?.get("size"))?),
        "minecraft:type_specific/raider" => {
            let o = obj(v)?;
            SubPredicate::Raider {
                has_raid: opt_bool(o, "has_raid")?.unwrap_or(false),
                is_captain: opt_bool(o, "is_captain")?.unwrap_or(false),
            }
        }
        "minecraft:slots" | "minecraft:type_specific/lightning" | "minecraft:type_specific/fishing_hook" => {
            SubPredicate::Unimplemented(name.to_owned())
        }
        _ => return Err(format!("unknown entity sub-predicate {name}")),
    })
}

fn sub_matches(p: &SubPredicate, w: &dyn WorldView, origin: Option<Vec3>, e: &EntitySnapshot) -> bool {
    match p {
        SubPredicate::Type(set) => mc_data::registries::ENTITY_TYPE.id_of(&e.type_name).is_some_and(|id| set.contains(id)),
        SubPredicate::Location(l) => l.matches(w, e.pos.x, e.pos.y, e.pos.z),
        SubPredicate::SteppingOn(l) => {
            if !e.on_ground {
                return false;
            }
            // vanilla getOnPos(): block below the feet (0.2 offset rule); mcrs: floor(y - 0.2)
            let p = Vec3::new(e.pos.x.floor(), (e.pos.y - 0.2).floor(), e.pos.z.floor());
            l.matches(w, p.x, p.y, p.z)
        }
        SubPredicate::MovementAffectedBy(l) => {
            // vanilla getBlockPosBelowThatAffectsMyMovement (0.500001 below the feet)
            let p = Vec3::new(e.pos.x.floor(), (e.pos.y - 0.500001).floor(), e.pos.z.floor());
            l.matches(w, p.x, p.y, p.z)
        }
        SubPredicate::Distance(d) => origin.is_some_and(|o| d.matches(o, e.pos)),
        SubPredicate::Movement { x, y, z, speed, horizontal, vertical, fall } => {
            let v = e.delta;
            let h = v.x * v.x + v.z * v.z;
            x.matches(v.x)
                && y.matches(v.y)
                && z.matches(v.z)
                && speed.matches_sqr(h + v.y * v.y)
                && horizontal.matches_sqr(h)
                && vertical.matches(v.y.abs())
                && fall.matches(e.fall_distance)
        }
        SubPredicate::Effects(list) => {
            let Some(l) = &e.living else { return false };
            let Some(effects) = &l.effects else {
                warn_once("entity predicate `effects` (mob effects are not modelled)");
                return false;
            };
            list.iter().all(|(id, amp, dur, ambient, visible)| {
                effects.iter().find(|x| &x.0 == id).is_some_and(|x| {
                    amp.matches(x.1) && dur.matches(x.2) && ambient.is_none_or(|a| a == x.3) && visible.is_none_or(|v| v == x.4)
                })
            })
        }
        SubPredicate::Nbt(n) => match &e.nbt {
            Some(c) => n.matches_compound(c),
            None => {
                warn_once("entity predicate `nbt` without entity NBT");
                false
            }
        },
        SubPredicate::Flags(flags) => flags.iter().all(|(k, want)| {
            let have = match *k {
                "is_on_ground" => Some(e.on_ground),
                "is_on_fire" => Some(e.on_fire),
                "is_sneaking" => Some(e.crouching),
                "is_sprinting" => Some(e.sprinting),
                "is_swimming" => Some(e.swimming),
                "is_flying" => {
                    // vanilla: fall flying, or a player with abilities.flying (living only)
                    match &e.living {
                        Some(l) => Some(l.fall_flying || e.player.as_ref().is_some_and(|p| p.flying)),
                        None => Some(false),
                    }
                }
                "is_in_water" => match e.in_water {
                    Some(v) => Some(v),
                    None => {
                        warn_once("entity flag is_in_water (fluid state of entities)");
                        return false;
                    }
                },
                // vanilla: only checked for living entities (non-living pass)
                "is_fall_flying" => match &e.living {
                    Some(l) => Some(l.fall_flying),
                    None => return true,
                },
                "is_baby" => match &e.living {
                    Some(l) => Some(l.is_baby),
                    None => return true,
                },
                _ => None,
            };
            have == Some(*want)
        }),
        SubPredicate::PeriodicTick(n) => e.tick_count % n == 0,
        SubPredicate::Vehicle(p) => p.matches(w, origin, e.vehicle.as_deref()),
        SubPredicate::Passenger(p) => e.passengers.iter().any(|x| p.matches(w, origin, Some(x))),
        SubPredicate::Targeted(_) => {
            warn_once("entity predicate `targeted_entity` (mob targets)");
            false
        }
        SubPredicate::Team(t) => e.team.as_deref() == Some(t.as_str()),
        SubPredicate::Equipment(slots) => {
            if e.living.is_none() {
                return false;
            }
            slots.iter().all(|(s, p)| p.test(&e.item_by_slot(s)))
        }
        SubPredicate::Components(m) => m.test_getter(&|n| e.components.get(n).map(Cow::Borrowed)),
        SubPredicate::PartialComponents(list) => list.iter().all(|p| p.matches(&|n| e.components.get(n).map(Cow::Borrowed))),
        SubPredicate::EntityTags { any_of, all_of, none_of } => {
            let tags: Vec<String> = e
                .nbt
                .as_ref()
                .and_then(|n| n.get("Tags"))
                .and_then(|t| t.as_list())
                .map(|l| l.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            any_of.as_ref().is_none_or(|a| a.iter().any(|t| tags.contains(t)))
                && all_of.as_ref().is_none_or(|a| a.iter().all(|t| tags.contains(t)))
                && none_of.as_ref().is_none_or(|a| !a.iter().any(|t| tags.contains(t)))
        }
        SubPredicate::Player { level, food, saturation, game_modes, rest } => {
            let Some(p) = &e.player else { return false };
            if *rest {
                warn_once("player predicate stats/recipes/advancements/looking_at/input");
                return false;
            }
            level.matches(p.experience_level)
                && food.matches(p.food)
                && saturation.matches(p.saturation as f64)
                && game_modes.as_ref().is_none_or(|m| m.iter().any(|g| g == p.game_mode))
        }
        SubPredicate::Sheep { sheared } => {
            if e.type_name != "minecraft:sheep" {
                return false;
            }
            match (sheared, e.sheep_sheared) {
                (None, _) => true,
                (Some(want), Some(have)) => *want == have,
                (Some(_), None) => {
                    warn_once("sheep sheared state");
                    false
                }
            }
        }
        SubPredicate::CubeMob(size) => match e.cube_size {
            Some(s) => size.matches(s),
            None => false,
        },
        SubPredicate::Raider { .. } => {
            warn_once("raider predicate (raids)");
            false
        }
        SubPredicate::Unimplemented(n) => {
            warn_once(&format!("entity sub-predicate {n}"));
            false
        }
    }
}

/// A damage source (vanilla `DamageSource`) as predicates see it.
#[derive(Clone, Debug, Default)]
pub struct DamageSourceSnapshot {
    /// `minecraft:damage_type` entry
    pub damage_type: String,
    pub direct: Option<Box<EntitySnapshot>>,
    pub causing: Option<Box<EntitySnapshot>>,
}

impl DamageSourceSnapshot {
    /// vanilla isDirect: causing entity == direct entity
    pub fn is_direct(&self) -> bool {
        match (&self.causing, &self.direct) {
            (Some(a), Some(b)) => a.uuid == b.uuid,
            (None, None) => true,
            _ => false,
        }
    }
}

/// vanilla `DamageSourcePredicate`
#[derive(Clone, Debug, Default)]
pub struct DamageSourcePredicate {
    /// (damage_type set, expected)
    pub tags: Vec<(NameSet, bool)>,
    pub direct_entity: Option<EntityPredicate>,
    pub source_entity: Option<EntityPredicate>,
    pub is_direct: Option<bool>,
}

impl DamageSourcePredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<DamageSourcePredicate> {
        let o = obj(v)?;
        let mut t = Vec::new();
        if let Some(list) = o.get("tags") {
            for e in list.as_array().ok_or("tags must be a list")? {
                let e = obj(e)?;
                let id = e.get("id").ok_or("tag predicate needs id")?;
                t.push((
                    parse_name_set(id, "minecraft:damage_type", tags)?,
                    e.get("expected").and_then(|b| b.as_bool()).ok_or("tag predicate needs expected")?,
                ));
            }
        }
        Ok(DamageSourcePredicate {
            tags: t,
            direct_entity: o.get("direct_entity").map(|p| EntityPredicate::parse(p, tags)).transpose()?,
            source_entity: o.get("source_entity").map(|p| EntityPredicate::parse(p, tags)).transpose()?,
            is_direct: opt_bool(o, "is_direct")?,
        })
    }
    pub fn matches(&self, w: &dyn WorldView, pos: Vec3, s: &DamageSourceSnapshot) -> bool {
        self.tags.iter().all(|(set, exp)| set.contains(&s.damage_type) == *exp)
            && self.direct_entity.as_ref().is_none_or(|p| p.matches(w, Some(pos), s.direct.as_deref()))
            && self.source_entity.as_ref().is_none_or(|p| p.matches(w, Some(pos), s.causing.as_deref()))
            && self.is_direct.is_none_or(|d| d == s.is_direct())
    }
}

/// Entity data components derivable from saved entity NBT (variants and colours that vanilla
/// exposes through `Entity.get(DataComponentType)`).
pub fn components_from_nbt(type_name: &str, nbt: &Compound) -> Compound {
    let mut c = Compound::new();
    let t = type_name.strip_prefix("minecraft:").unwrap_or(type_name);
    let s = |k: &str| nbt.get(k).and_then(|v| v.as_str()).map(|v| Tag::String(v.to_owned()));
    let dye = |k: &str| {
        nbt.get(k)
            .and_then(|v| v.as_i32())
            .and_then(|i| crate::item::components::DYE_COLORS.get(i as usize))
            .map(|n| Tag::String((*n).to_owned()))
    };
    match t {
        "wolf" | "cat" | "frog" | "pig" | "cow" | "chicken" | "painting" | "zombie_nautilus" => {
            if let Some(v) = s("variant") {
                c.insert(format!("minecraft:{t}/variant"), v);
            }
            if t == "wolf"
                && let Some(v) = s("sound_variant")
            {
                c.insert("minecraft:wolf/sound_variant".into(), v);
            }
            if matches!(t, "wolf" | "cat")
                && let Some(v) = dye("CollarColor")
            {
                c.insert(format!("minecraft:{t}/collar"), v);
            }
        }
        "sheep" => {
            if let Some(v) = dye("Color") {
                c.insert("minecraft:sheep/color".into(), v);
            }
        }
        "mooshroom" => {
            if let Some(v) = s("Type") {
                c.insert("minecraft:mooshroom/variant".into(), v);
            }
        }
        "shulker" => {
            if let Some(v) = dye("Color") {
                c.insert("minecraft:shulker/color".into(), v);
            }
        }
        _ => {}
    }
    if let Some(Tag::Compound(cn)) = nbt.get("CustomName").map(|v| {
        Tag::Compound(match v {
            Tag::Compound(x) => x.clone(),
            _ => Compound::new(),
        })
    }) && !cn.is_empty()
    {
        c.insert("minecraft:custom_name".into(), Tag::Compound(cn));
    } else if let Some(Tag::String(n)) = nbt.get("CustomName") {
        c.insert("minecraft:custom_name".into(), Tag::String(n.clone()));
    }
    c
}
