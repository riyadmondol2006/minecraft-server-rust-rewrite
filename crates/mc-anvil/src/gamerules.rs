//! 26.3 game rules (`world/data/minecraft/game_rules.dat`).
//!
//! vanilla: `GameRules` (rule table), `GameRuleMap` (codec: dispatched map id -> value),
//! `GameRules(FeatureFlagSet, GameRuleMap)` (add missing defaults / drop feature-disabled rules).
use crate::{Result, invalid};
use mc_nbt::{Compound, Tag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Bool { default: bool },
    Int { default: i32, min: i32, max: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleDef {
    /// Path of the `minecraft:` id.
    pub name: &'static str,
    pub kind: RuleKind,
    /// Feature flag path required for the rule to exist (`GameRule.requiredFeatures`).
    pub feature: Option<&'static str>,
}

const fn b(name: &'static str, default: bool) -> RuleDef {
    RuleDef { name, kind: RuleKind::Bool { default }, feature: None }
}
const fn i(name: &'static str, default: i32, min: i32) -> RuleDef {
    RuleDef { name, kind: RuleKind::Int { default, min, max: i32::MAX }, feature: None }
}
const fn ir(name: &'static str, default: i32, min: i32, max: i32) -> RuleDef {
    RuleDef { name, kind: RuleKind::Int { default, min, max }, feature: None }
}
/// `ByteBufCodecs.MAX_INITIAL_COLLECTION_SIZE`.
const COLLECTION: i32 = 65536;

/// All rules in registration (= protocol id) order.
pub const GAME_RULES: &[RuleDef] = &[
    b("advance_time", true),
    b("advance_weather", true),
    b("allow_entering_nether_using_portals", true),
    b("block_drops", true),
    b("block_explosion_drop_decay", true),
    b("command_blocks_work", true),
    b("command_block_output", true),
    b("drowning_damage", true),
    b("elytra_movement_check", true),
    b("ender_pearls_vanish_on_death", true),
    b("entity_drops", true),
    b("fall_damage", true),
    b("fire_damage", true),
    i("fire_spread_radius_around_player", 128, -1),
    b("forgive_dead_players", true),
    b("freeze_damage", true),
    b("global_sound_events", true),
    b("immediate_respawn", false),
    b("keep_inventory", false),
    b("lava_source_conversion", false),
    b("limited_crafting", false),
    b("locator_bar", true),
    b("log_admin_commands", true),
    i("max_block_modifications", 32768, 1),
    i("max_command_forks", COLLECTION, 0),
    i("max_command_sequence_length", COLLECTION, 0),
    i("max_entity_cramming", 24, 0),
    RuleDef {
        name: "max_minecart_speed",
        kind: RuleKind::Int { default: 8, min: 1, max: 1000 },
        feature: Some("minecart_improvements"),
    },
    ir("max_snow_accumulation_height", 1, 0, 8),
    b("mob_drops", true),
    b("mob_explosion_drop_decay", true),
    b("mob_griefing", true),
    b("natural_health_regeneration", true),
    b("player_movement_check", true),
    i("players_nether_portal_creative_delay", 0, 0),
    i("players_nether_portal_default_delay", 80, 0),
    i("players_sleeping_percentage", 100, 0),
    b("projectiles_can_break_blocks", true),
    b("pvp", true),
    b("raids", true),
    i("random_tick_speed", 3, 0),
    b("reduced_debug_info", false),
    i("respawn_radius", 10, 0),
    b("send_command_feedback", true),
    b("show_advancement_messages", true),
    b("show_death_messages", true),
    b("spawner_blocks_work", true),
    b("spawn_mobs", true),
    b("spawn_monsters", true),
    b("spawn_patrols", true),
    b("spawn_phantoms", true),
    b("spawn_wandering_traders", true),
    b("spawn_wardens", true),
    b("spectators_generate_chunks", true),
    b("spread_vines", true),
    b("tnt_explodes", true),
    b("tnt_explosion_drop_decay", false),
    b("universal_anger", false),
    b("water_source_conversion", true),
];

pub fn rule_def(name: &str) -> Option<&'static RuleDef> {
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    GAME_RULES.iter().find(|r| r.name == path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleValue {
    Bool(bool),
    Int(i32),
}
impl RuleDef {
    pub fn default_value(&self) -> RuleValue {
        match self.kind {
            RuleKind::Bool { default } => RuleValue::Bool(default),
            RuleKind::Int { default, .. } => RuleValue::Int(default),
        }
    }
    pub fn id(&self) -> String {
        format!("minecraft:{}", self.name)
    }
    pub fn check(&self, v: RuleValue) -> Result<()> {
        match (self.kind, v) {
            (RuleKind::Bool { .. }, RuleValue::Bool(_)) => Ok(()),
            (RuleKind::Int { min, max, .. }, RuleValue::Int(n)) if (min..=max).contains(&n) => Ok(()),
            (RuleKind::Int { min, max, .. }, RuleValue::Int(n)) => Err(invalid(format!(
                "game rule {} value {n} outside {min}..={max}",
                self.name
            ))),
            _ => Err(invalid(format!("game rule {} has the wrong type", self.name))),
        }
    }
    /// Parse a `/gamerule` style textual value.
    pub fn parse(&self, text: &str) -> Result<RuleValue> {
        let v = match self.kind {
            RuleKind::Bool { .. } => match text {
                "true" => RuleValue::Bool(true),
                "false" => RuleValue::Bool(false),
                _ => return Err(invalid(format!("game rule {}: expected true/false", self.name))),
            },
            RuleKind::Int { .. } => RuleValue::Int(
                text.parse::<i32>().map_err(|_| invalid(format!("game rule {}: expected integer", self.name)))?,
            ),
        };
        self.check(v)?;
        Ok(v)
    }
}

/// Feature flags whose rules exist (`vanilla` is always enabled).
fn enabled(def: &RuleDef, features: &[String]) -> bool {
    match def.feature {
        None => true,
        Some(f) => features.iter().any(|e| e == f || e.strip_prefix("minecraft:") == Some(f)),
    }
}

/// A rule set. Iteration follows registry order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRules {
    values: Vec<(&'static RuleDef, RuleValue)>,
}

impl GameRules {
    /// Defaults for every rule enabled by `features` (`GameRules(FeatureFlagSet)`).
    pub fn new(features: &[String]) -> Self {
        Self {
            values: GAME_RULES
                .iter()
                .filter(|d| enabled(d, features))
                .map(|d| (d, d.default_value()))
                .collect(),
        }
    }
    pub fn get(&self, name: &str) -> Option<RuleValue> {
        let def = rule_def(name)?;
        self.values.iter().find(|(d, _)| std::ptr::eq(*d, def)).map(|(_, v)| *v)
    }
    pub fn get_bool(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            RuleValue::Bool(b) => Some(b),
            RuleValue::Int(_) => None,
        }
    }
    pub fn get_int(&self, name: &str) -> Option<i32> {
        match self.get(name)? {
            RuleValue::Int(n) => Some(n),
            RuleValue::Bool(_) => None,
        }
    }
    /// Set a rule; unknown or feature-disabled rules and out-of-range values are errors.
    pub fn set(&mut self, name: &str, v: RuleValue) -> Result<()> {
        let def = rule_def(name).ok_or_else(|| invalid(format!("unknown game rule {name}")))?;
        def.check(v)?;
        match self.values.iter_mut().find(|(d, _)| std::ptr::eq(*d, def)) {
            Some(slot) => {
                slot.1 = v;
                Ok(())
            }
            None => Err(invalid(format!("game rule {} is disabled by feature flags", def.name))),
        }
    }
    pub fn set_bool(&mut self, name: &str, v: bool) -> Result<()> {
        self.set(name, RuleValue::Bool(v))
    }
    pub fn set_int(&mut self, name: &str, v: i32) -> Result<()> {
        self.set(name, RuleValue::Int(v))
    }
    pub fn iter(&self) -> impl Iterator<Item = (&'static RuleDef, RuleValue)> + '_ {
        self.values.iter().map(|(d, v)| (*d, *v))
    }
    pub fn len(&self) -> usize {
        self.values.len()
    }
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Encode the `data` compound (`GameRuleMap.CODEC`): ids -> byte (boolean) or int.
    pub fn to_nbt(&self) -> Compound {
        self.values
            .iter()
            .map(|(d, v)| {
                (
                    d.id(),
                    match v {
                        RuleValue::Bool(b) => Tag::Byte(*b as i8),
                        RuleValue::Int(n) => Tag::Int(*n),
                    },
                )
            })
            .collect()
    }

    /// Decode a `data` compound and normalize like `GameRules(features, map)`: rules missing from
    /// the file get defaults, rules disabled by `features` are dropped. Unknown rule ids and
    /// badly typed / out-of-range values are errors (the registry-dispatched codec rejects them).
    pub fn from_nbt(data: &Compound, features: &[String]) -> Result<Self> {
        let mut out = Self::new(features);
        for (key, tag) in data {
            let def = rule_def(key)
                .filter(|_| key.starts_with("minecraft:"))
                .ok_or_else(|| invalid(format!("unknown game rule {key}")))?;
            let v = match (def.kind, tag) {
                (RuleKind::Bool { .. }, Tag::Byte(n)) => RuleValue::Bool(*n != 0),
                (RuleKind::Int { .. }, Tag::Int(n)) => RuleValue::Int(*n),
                // vanilla NbtOps reads any numeric tag for numeric codecs
                (RuleKind::Int { .. }, Tag::Byte(n)) => RuleValue::Int(i32::from(*n)),
                (RuleKind::Int { .. }, Tag::Short(n)) => RuleValue::Int(i32::from(*n)),
                (RuleKind::Bool { .. }, Tag::Int(n)) => RuleValue::Bool(*n != 0),
                _ => return Err(invalid(format!("game rule {key} has an unsupported tag type"))),
            };
            def.check(v)?;
            if enabled(def, features) {
                out.set(key, v)?;
            }
        }
        Ok(out)
    }
}

impl From<GameRules> for Compound {
    fn from(g: GameRules) -> Compound {
        g.to_nbt()
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_matches_registry() {
        let names: Vec<_> = GAME_RULES.iter().map(|r| format!("minecraft:{}", r.name)).collect();
        let reg: Vec<_> = mc_data::registries::GAME_RULE.entries.iter().map(|s| s.to_string()).collect();
        assert_eq!(names, reg);
        assert_eq!(GAME_RULES.len(), 59);
    }
    #[test]
    fn defaults_and_features() {
        let vanilla = vec!["vanilla".to_string()];
        let g = GameRules::new(&vanilla);
        assert_eq!(g.len(), 58);
        assert_eq!(g.get_int("minecraft:random_tick_speed"), Some(3));
        assert_eq!(g.get_bool("advance_time"), Some(true));
        assert_eq!(g.get("max_minecart_speed"), None);
        let g2 = GameRules::new(&["vanilla".into(), "minecraft:minecart_improvements".into()]);
        assert_eq!(g2.get_int("max_minecart_speed"), Some(8));
    }
    #[test]
    fn set_validates() {
        let mut g = GameRules::new(&["vanilla".into()]);
        g.set_int("random_tick_speed", 100).unwrap();
        assert!(g.set_int("random_tick_speed", -1).is_err());
        assert!(g.set_bool("random_tick_speed", true).is_err());
        assert!(g.set_int("max_snow_accumulation_height", 9).is_err());
        assert!(g.set_bool("nope", true).is_err());
        assert!(g.set_int("max_minecart_speed", 5).is_err()); // feature disabled
        assert_eq!(rule_def("fire_spread_radius_around_player").unwrap().parse("-1").unwrap(), RuleValue::Int(-1));
    }
    #[test]
    fn nbt_roundtrip_and_normalization() {
        let f = vec!["vanilla".to_string()];
        let mut g = GameRules::new(&f);
        g.set_bool("pvp", false).unwrap();
        g.set_int("respawn_radius", 0).unwrap();
        let nbt = g.to_nbt();
        assert_eq!(nbt.get("minecraft:pvp"), Some(&Tag::Byte(0)));
        assert_eq!(nbt.get("minecraft:respawn_radius"), Some(&Tag::Int(0)));
        assert_eq!(GameRules::from_nbt(&nbt, &f).unwrap(), g);
        // missing rules default, disabled rules dropped
        let mut partial = Compound::new();
        partial.insert("minecraft:keep_inventory".into(), Tag::Byte(1));
        partial.insert("minecraft:max_minecart_speed".into(), Tag::Int(20));
        let r = GameRules::from_nbt(&partial, &f).unwrap();
        assert_eq!(r.get_bool("keep_inventory"), Some(true));
        assert_eq!(r.len(), 58);
        assert_eq!(r.get("max_minecart_speed"), None);
        let mut bad = Compound::new();
        bad.insert("minecraft:bogus".into(), Tag::Byte(1));
        assert!(GameRules::from_nbt(&bad, &f).is_err());
        let mut range = Compound::new();
        range.insert("minecraft:random_tick_speed".into(), Tag::Int(-5));
        assert!(GameRules::from_nbt(&range, &f).is_err());
    }
}
