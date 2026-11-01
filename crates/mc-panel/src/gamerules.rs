//! The 59 game rules of 26.3. vanilla: world/level/gamerules/GameRules.<clinit>
//! (id, category, type, default, integer range, required feature flags).

use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleKind {
    Bool { default: bool },
    Int { default: i32, min: i32, max: i32 },
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct GameRuleDef {
    pub key: &'static str,
    pub category: &'static str,
    #[serde(flatten)]
    pub kind: RuleKind,
    /// Requires an experimental feature flag (only present in worlds with it enabled).
    pub experimental: bool,
}

#[allow(non_snake_case)]
const fn Bool(default: bool) -> RuleKind {
    RuleKind::Bool { default }
}
#[allow(non_snake_case)]
const fn Int(default: i32, min: i32, max: i32) -> RuleKind {
    RuleKind::Int { default, min, max }
}

macro_rules! r {
    ($k:literal, $c:literal, $kind:expr) => {
        GameRuleDef { key: $k, category: $c, kind: $kind, experimental: false }
    };
    ($k:literal, $c:literal, $kind:expr, $exp:expr) => {
        GameRuleDef { key: $k, category: $c, kind: $kind, experimental: $exp }
    };
}

pub static GAME_RULES: &[GameRuleDef] = &[
    r!("advance_time", "updates", Bool(true)),
    r!("advance_weather", "updates", Bool(true)),
    r!("allow_entering_nether_using_portals", "misc", Bool(true)),
    r!("block_drops", "drops", Bool(true)),
    r!("block_explosion_drop_decay", "drops", Bool(true)),
    r!("command_blocks_work", "misc", Bool(true)),
    r!("command_block_output", "chat", Bool(true)),
    r!("drowning_damage", "player", Bool(true)),
    r!("elytra_movement_check", "player", Bool(true)),
    r!("ender_pearls_vanish_on_death", "player", Bool(true)),
    r!("entity_drops", "drops", Bool(true)),
    r!("fall_damage", "player", Bool(true)),
    r!("fire_damage", "player", Bool(true)),
    r!("fire_spread_radius_around_player", "updates", Int(128, -1, i32::MAX), false),
    r!("forgive_dead_players", "mobs", Bool(true)),
    r!("freeze_damage", "player", Bool(true)),
    r!("global_sound_events", "misc", Bool(true)),
    r!("immediate_respawn", "player", Bool(false)),
    r!("keep_inventory", "player", Bool(false)),
    r!("lava_source_conversion", "updates", Bool(false)),
    r!("limited_crafting", "player", Bool(false)),
    r!("locator_bar", "player", Bool(true)),
    r!("log_admin_commands", "chat", Bool(true)),
    r!("max_block_modifications", "misc", Int(32768, 1, i32::MAX), false),
    r!("max_command_forks", "misc", Int(65536, 0, i32::MAX), false),
    r!("max_command_sequence_length", "misc", Int(65536, 0, i32::MAX), false),
    r!("max_entity_cramming", "mobs", Int(24, 0, i32::MAX), false),
    r!("max_minecart_speed", "misc", Int(8, 1, 1000), true),
    r!("max_snow_accumulation_height", "updates", Int(1, 0, 8), false),
    r!("mob_drops", "drops", Bool(true)),
    r!("mob_explosion_drop_decay", "drops", Bool(true)),
    r!("mob_griefing", "mobs", Bool(true)),
    r!("natural_health_regeneration", "player", Bool(true)),
    r!("player_movement_check", "player", Bool(true)),
    r!("players_nether_portal_creative_delay", "player", Int(0, 0, i32::MAX), false),
    r!("players_nether_portal_default_delay", "player", Int(80, 0, i32::MAX), false),
    r!("players_sleeping_percentage", "player", Int(100, 0, i32::MAX), false),
    r!("projectiles_can_break_blocks", "drops", Bool(true)),
    r!("pvp", "player", Bool(true)),
    r!("raids", "mobs", Bool(true)),
    r!("random_tick_speed", "updates", Int(3, 0, i32::MAX), false),
    r!("reduced_debug_info", "misc", Bool(false)),
    r!("respawn_radius", "player", Int(10, 0, i32::MAX), false),
    r!("send_command_feedback", "chat", Bool(true)),
    r!("show_advancement_messages", "chat", Bool(true)),
    r!("show_death_messages", "chat", Bool(true)),
    r!("spawner_blocks_work", "misc", Bool(true)),
    r!("spawn_mobs", "spawning", Bool(true)),
    r!("spawn_monsters", "spawning", Bool(true)),
    r!("spawn_patrols", "spawning", Bool(true)),
    r!("spawn_phantoms", "spawning", Bool(true)),
    r!("spawn_wandering_traders", "spawning", Bool(true)),
    r!("spawn_wardens", "spawning", Bool(true)),
    r!("spectators_generate_chunks", "player", Bool(true)),
    r!("spread_vines", "updates", Bool(true)),
    r!("tnt_explodes", "misc", Bool(true)),
    r!("tnt_explosion_drop_decay", "drops", Bool(false)),
    r!("universal_anger", "mobs", Bool(false)),
    r!("water_source_conversion", "updates", Bool(true)),
];

pub fn find(key: &str) -> Option<&'static GameRuleDef> {
    let key = key.strip_prefix("minecraft:").unwrap_or(key);
    GAME_RULES.iter().find(|r| r.key == key)
}

/// Validate a JSON value for a rule (vanilla `Codec.BOOL` / `Codec.intRange`).
pub fn validate(key: &str, value: &serde_json::Value) -> Result<(), String> {
    let def = find(key).ok_or_else(|| format!("unknown game rule {key}"))?;
    match def.kind {
        RuleKind::Bool { .. } => value.as_bool().map(|_| ()).ok_or_else(|| "must be a boolean".to_string()),
        RuleKind::Int { min, max, .. } => {
            let n = value.as_i64().ok_or("must be an integer")?;
            if n < min as i64 || n > max as i64 {
                return Err(format!("must be between {min} and {max}"));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table() {
        assert_eq!(GAME_RULES.len(), 59);
        assert!(matches!(find("minecraft:random_tick_speed").unwrap().kind, RuleKind::Int { default: 3, min: 0, .. }));
        assert!(find("max_minecart_speed").unwrap().experimental);
        assert!(validate("keep_inventory", &serde_json::json!(true)).is_ok());
        assert!(validate("max_snow_accumulation_height", &serde_json::json!(9)).is_err());
        assert!(validate("nope", &serde_json::json!(1)).is_err());
    }
}
