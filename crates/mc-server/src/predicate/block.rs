//! Block, state-property, fluid, light and location predicates (vanilla `BlockPredicate`,
//! `StatePropertiesPredicate`, `FluidPredicate`, `LightPredicate`, `LocationPredicate`).
//!
//! OWNERSHIP: agent C.

use mc_data::BlockState;
use mc_protocol::types::BlockPos;
use serde_json::Value;

use super::{
    ComponentMatchers, Doubles, IdSet, Ints, NameSet, NbtPredicate, PResult, Tags, WorldView, obj, opt_bool, parse_id_set, parse_name_set,
    warn_once,
};

/// vanilla `StatePropertiesPredicate` (exact string or `{min, max}` per property)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateProperties(pub Vec<(String, ValueMatcher)>);

#[derive(Clone, Debug, PartialEq)]
pub enum ValueMatcher {
    Exact(String),
    Ranged(Option<String>, Option<String>),
}

/// vanilla `Property.getValue(String)` + `Comparable.compareTo` of the typed values: integers
/// numerically, booleans false < true, enums by ordinal (= value order in the state definition).
fn compare_property(values: &[&str], a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let ia = values.iter().position(|v| *v == a)?;
    let ib = values.iter().position(|v| *v == b)?;
    if let (Ok(x), Ok(y)) = (a.parse::<i32>(), b.parse::<i32>()) {
        return Some(x.cmp(&y));
    }
    if matches!(a, "true" | "false") && matches!(b, "true" | "false") {
        return Some((a == "true").cmp(&(b == "true")));
    }
    Some(ia.cmp(&ib))
}

fn property_values(state: BlockState, name: &str) -> Option<&'static [&'static str]> {
    state.block().properties().find(|p| p.name == name).map(|p| p.values)
}

impl StateProperties {
    pub fn parse(v: &Value) -> PResult<StateProperties> {
        let mut out = Vec::new();
        for (k, m) in obj(v)? {
            let vm = match m {
                Value::String(s) => ValueMatcher::Exact(s.clone()),
                // vanilla ExactMatcher uses Codec.STRING; numbers/booleans in JSON are strings to
                // JsonOps (`getAsString` of a primitive)
                Value::Number(n) => ValueMatcher::Exact(n.to_string()),
                Value::Bool(b) => ValueMatcher::Exact(b.to_string()),
                Value::Object(o) => {
                    ValueMatcher::Ranged(o.get("min").map(json_prim_string).transpose()?, o.get("max").map(json_prim_string).transpose()?)
                }
                _ => return Err(format!("invalid state matcher for {k}")),
            };
            out.push((k.clone(), vm));
        }
        Ok(StateProperties(out))
    }

    /// vanilla matches(BlockState): every listed property exists and matches
    pub fn matches(&self, state: BlockState) -> bool {
        self.0.iter().all(|(name, m)| {
            let Some(values) = property_values(state, name) else { return false };
            let Some(cur) = state.get(name) else { return false };
            match m {
                ValueMatcher::Exact(v) => compare_property(values, cur, v) == Some(std::cmp::Ordering::Equal),
                ValueMatcher::Ranged(min, max) => {
                    if let Some(mn) = min {
                        match compare_property(values, cur, mn) {
                            Some(std::cmp::Ordering::Less) | None => return false,
                            _ => {}
                        }
                    }
                    if let Some(mx) = max {
                        match compare_property(values, cur, mx) {
                            Some(std::cmp::Ordering::Greater) | None => return false,
                            _ => {}
                        }
                    }
                    true
                }
            }
        })
    }

    /// Match against a fluid state (`level` = amount for flowing fluids).
    pub fn matches_fluid(&self, f: mc_data::properties::FluidState) -> bool {
        self.0.iter().all(|(name, m)| {
            let cur = match name.as_str() {
                "level" if !f.source && !f.is_empty() => f.amount.to_string(),
                "falling" => {
                    warn_once("fluid state property `falling` in predicates");
                    return false;
                }
                _ => return false,
            };
            let values: Vec<String> = (1..=8).map(|i| i.to_string()).collect();
            let vals: Vec<&str> = values.iter().map(|s| s.as_str()).collect();
            match m {
                ValueMatcher::Exact(v) => compare_property(&vals, &cur, v) == Some(std::cmp::Ordering::Equal),
                ValueMatcher::Ranged(min, max) => {
                    min.as_ref().is_none_or(|mn| compare_property(&vals, &cur, mn).is_some_and(|o| o.is_ge()))
                        && max.as_ref().is_none_or(|mx| compare_property(&vals, &cur, mx).is_some_and(|o| o.is_le()))
                }
            }
        })
    }
}

fn json_prim_string(v: &Value) -> PResult<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err("expected a string".into()),
    }
}

/// vanilla `BlockPredicate`
#[derive(Clone, Debug, Default)]
pub struct BlockPredicate {
    pub blocks: Option<IdSet>,
    pub properties: Option<StateProperties>,
    pub nbt: Option<NbtPredicate>,
    pub components: ComponentMatchers,
}

impl BlockPredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<BlockPredicate> {
        let o = obj(v)?;
        Ok(BlockPredicate {
            blocks: o.get("blocks").map(|b| parse_id_set(b, "minecraft:block", tags)).transpose()?,
            properties: o.get("state").map(StateProperties::parse).transpose()?,
            nbt: o.get("nbt").map(NbtPredicate::parse).transpose()?,
            components: ComponentMatchers::parse(o, tags)?,
        })
    }
    pub fn will_match_block_entity(&self) -> bool {
        self.nbt.is_some() || !self.components.is_empty()
    }
    /// vanilla matchesState
    pub fn matches_state(&self, state: BlockState) -> bool {
        if let Some(b) = &self.blocks
            && !b.contains(state.block().0 as u32)
        {
            return false;
        }
        self.properties.as_ref().is_none_or(|p| p.matches(state))
    }
    /// vanilla matchesBlockEntity (`be` = type name + full-metadata NBT)
    pub fn matches_block_entity(&self, be: Option<&(String, mc_nbt::Compound)>) -> bool {
        if let Some(n) = &self.nbt {
            match be {
                Some((_, nbt)) if n.matches_compound(nbt) => {}
                _ => return false,
            }
        }
        if !self.components.is_empty() {
            let Some((ty, nbt)) = be else { return false };
            let comps = crate::loot::block_entity_components(ty, nbt);
            return self.components.test_getter(&|name| comps.get(name).map(std::borrow::Cow::Borrowed));
        }
        true
    }
    /// vanilla matches(ServerLevel, BlockPos)
    pub fn matches(&self, w: &dyn WorldView, pos: BlockPos) -> bool {
        if !w.is_loaded(pos) || !self.matches_state(w.block_state(pos)) {
            return false;
        }
        if self.will_match_block_entity() {
            return self.matches_block_entity(w.block_entity(pos).as_ref());
        }
        true
    }
}

/// vanilla `FluidPredicate`
#[derive(Clone, Debug, Default)]
pub struct FluidPredicate {
    pub fluids: Option<IdSet>,
    pub properties: Option<StateProperties>,
}

impl FluidPredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<FluidPredicate> {
        let o = obj(v)?;
        Ok(FluidPredicate {
            fluids: o.get("fluids").map(|b| parse_id_set(b, "minecraft:fluid", tags)).transpose()?,
            properties: o.get("state").map(StateProperties::parse).transpose()?,
        })
    }
    pub fn matches(&self, w: &dyn WorldView, pos: BlockPos) -> bool {
        if !w.is_loaded(pos) {
            return false;
        }
        let f = w.block_state(pos).fluid();
        if let Some(set) = &self.fluids {
            let id = mc_data::registries::FLUID.id_of(f.kind).unwrap_or(0);
            if !set.contains(id) {
                return false;
            }
        }
        self.properties.as_ref().is_none_or(|p| p.matches_fluid(f))
    }
}

/// vanilla `LocationPredicate`
#[derive(Clone, Debug, Default)]
pub struct LocationPredicate {
    pub position: Option<(Doubles, Doubles, Doubles)>,
    pub biomes: Option<NameSet>,
    pub structures: Option<NameSet>,
    pub dimension: Option<String>,
    pub smokey: Option<bool>,
    pub light: Option<Ints>,
    pub block: Option<BlockPredicate>,
    pub fluid: Option<FluidPredicate>,
    pub can_see_sky: Option<bool>,
}

/// vanilla `BlockPos.containing`
pub fn block_pos_containing(x: f64, y: f64, z: f64) -> BlockPos {
    BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32)
}

impl LocationPredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<LocationPredicate> {
        let o = obj(v)?;
        let position = match o.get("position") {
            Some(p) => {
                let p = obj(p)?;
                let (x, y, z) = (Doubles::parse_opt(p.get("x"))?, Doubles::parse_opt(p.get("y"))?, Doubles::parse_opt(p.get("z"))?);
                if x.is_any() && y.is_any() && z.is_any() { None } else { Some((x, y, z)) }
            }
            None => None,
        };
        Ok(LocationPredicate {
            position,
            biomes: o.get("biomes").map(|b| parse_name_set(b, "minecraft:worldgen/biome", tags)).transpose()?,
            structures: o.get("structures").map(|b| parse_name_set(b, "minecraft:worldgen/structure", tags)).transpose()?,
            dimension: o.get("dimension").and_then(|d| d.as_str()).map(mc_registry::qualified),
            smokey: opt_bool(o, "smokey")?,
            light: o.get("light").map(|l| obj(l).and_then(|l| Ints::parse_opt(l.get("light")))).transpose()?,
            block: o.get("block").map(|b| BlockPredicate::parse(b, tags)).transpose()?,
            fluid: o.get("fluid").map(|b| FluidPredicate::parse(b, tags)).transpose()?,
            can_see_sky: opt_bool(o, "can_see_sky")?,
        })
    }

    /// vanilla matches(level, x, y, z)
    pub fn matches(&self, w: &dyn WorldView, x: f64, y: f64, z: f64) -> bool {
        if let Some((px, py, pz)) = &self.position
            && !(px.matches(x) && py.matches(y) && pz.matches(z))
        {
            return false;
        }
        if let Some(d) = &self.dimension
            && d != w.dimension()
        {
            return false;
        }
        let pos = block_pos_containing(x, y, z);
        let loaded = w.is_loaded(pos);
        if let Some(b) = &self.biomes
            && (!loaded || !w.biome(pos).is_some_and(|n| b.contains(&n)))
        {
            return false;
        }
        if let Some(s) = &self.structures {
            if !loaded {
                return false;
            }
            match w.structure_with_piece_at(pos, s) {
                Some(true) => {}
                Some(false) => return false,
                None => {
                    warn_once("location predicate `structures` (structure piece lookup)");
                    return false;
                }
            }
        }
        if let Some(sm) = self.smokey
            && (!loaded || sm != is_smokey_pos(w, pos))
        {
            return false;
        }
        if let Some(l) = &self.light {
            if !loaded {
                return false;
            }
            match w.max_local_raw_brightness(pos) {
                Some(v) if l.matches(v) => {}
                Some(_) => return false,
                None => {
                    warn_once("location predicate `light` (no light value available)");
                    return false;
                }
            }
        }
        if let Some(b) = &self.block
            && !b.matches(w, pos)
        {
            return false;
        }
        if let Some(f) = &self.fluid
            && !f.matches(w, pos)
        {
            return false;
        }
        if let Some(sky) = self.can_see_sky
            && sky != w.can_see_sky(pos)
        {
            return false;
        }
        true
    }
}

/// vanilla `CampfireBlock.isLitCampfire`
pub fn is_lit_campfire(s: BlockState) -> bool {
    s.get("lit") == Some("true") && crate::block::tags::state_has(s, "minecraft:campfires")
}

/// vanilla `CampfireBlock.isSmokeyPos` (5 blocks down; a collision shape crossing the virtual
/// post (6..10 on x/z) blocks the smoke unless the block below it is a lit campfire).
/// vanilla quirk: the collision shape is queried with the original `pos` (only matters for
/// offset shapes; mcrs uses the unmoved shape).
pub fn is_smokey_pos(w: &dyn WorldView, pos: BlockPos) -> bool {
    for i in 1..=5 {
        let p = BlockPos::new(pos.x, pos.y - i, pos.z);
        let s = w.block_state(p);
        if is_lit_campfire(s) {
            return true;
        }
        let blocked = s.collision_shapes().iter().any(|b| {
            b.min[0] < 10.0 / 16.0
                && b.max[0] > 6.0 / 16.0
                && b.min[2] < 10.0 / 16.0
                && b.max[2] > 6.0 / 16.0
                && b.max[1] > 0.0
                && b.min[1] < 1.0
        });
        if blocked {
            return is_lit_campfire(w.block_state(BlockPos::new(p.x, p.y - 1, p.z)));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn state_properties() {
        let s = BlockState::parse("minecraft:wheat[age=5]").unwrap();
        let exact = StateProperties::parse(&json!({"age": "5"})).unwrap();
        assert!(exact.matches(s));
        let range = StateProperties::parse(&json!({"age": {"min": "3", "max": "7"}})).unwrap();
        assert!(range.matches(s));
        let range2 = StateProperties::parse(&json!({"age": {"min": "6"}})).unwrap();
        assert!(!range2.matches(s));
        // unknown property → false
        assert!(!StateProperties::parse(&json!({"facing": "north"})).unwrap().matches(s));
        let log = BlockState::parse("minecraft:oak_log[axis=y]").unwrap();
        assert!(StateProperties::parse(&json!({"axis": "y"})).unwrap().matches(log));
        // enum ranges compare by ordinal (x < y < z)
        assert!(StateProperties::parse(&json!({"axis": {"min": "x", "max": "y"}})).unwrap().matches(log));
        assert!(!StateProperties::parse(&json!({"axis": {"min": "z"}})).unwrap().matches(log));
    }
}
