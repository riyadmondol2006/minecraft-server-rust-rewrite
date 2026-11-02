//! vanilla: GameRuleRegistryFix (4658)

use crate::value::Value;

#[derive(Clone, Copy)]
enum Conv {
    Bool,
    BoolInverted,
    /// `Integer.parseInt` clamped to [min, max]; unparsable values are kept
    Int(i32, i32),
}

const RULES: &[(&str, &str, Conv)] = &[
    ("allowEnteringNetherUsingPortals", "minecraft:allow_entering_nether_using_portals", Conv::Bool),
    ("announceAdvancements", "minecraft:show_advancement_messages", Conv::Bool),
    ("blockExplosionDropDecay", "minecraft:block_explosion_drop_decay", Conv::Bool),
    ("commandBlockOutput", "minecraft:command_block_output", Conv::Bool),
    ("enableCommandBlocks", "minecraft:command_blocks_work", Conv::Bool),
    ("commandBlocksEnabled", "minecraft:command_blocks_work", Conv::Bool),
    ("commandModificationBlockLimit", "minecraft:max_block_modifications", Conv::Int(1, i32::MAX)),
    ("disableElytraMovementCheck", "minecraft:elytra_movement_check", Conv::BoolInverted),
    ("disablePlayerMovementCheck", "minecraft:player_movement_check", Conv::BoolInverted),
    ("disableRaids", "minecraft:raids", Conv::BoolInverted),
    ("doDaylightCycle", "minecraft:advance_time", Conv::Bool),
    ("doEntityDrops", "minecraft:entity_drops", Conv::Bool),
    ("doImmediateRespawn", "minecraft:immediate_respawn", Conv::Bool),
    ("doInsomnia", "minecraft:spawn_phantoms", Conv::Bool),
    ("doLimitedCrafting", "minecraft:limited_crafting", Conv::Bool),
    ("doMobLoot", "minecraft:mob_drops", Conv::Bool),
    ("doMobSpawning", "minecraft:spawn_mobs", Conv::Bool),
    ("doPatrolSpawning", "minecraft:spawn_patrols", Conv::Bool),
    ("doTileDrops", "minecraft:block_drops", Conv::Bool),
    ("doTraderSpawning", "minecraft:spawn_wandering_traders", Conv::Bool),
    ("doVinesSpread", "minecraft:spread_vines", Conv::Bool),
    ("doWardenSpawning", "minecraft:spawn_wardens", Conv::Bool),
    ("doWeatherCycle", "minecraft:advance_weather", Conv::Bool),
    ("drowningDamage", "minecraft:drowning_damage", Conv::Bool),
    ("enderPearlsVanishOnDeath", "minecraft:ender_pearls_vanish_on_death", Conv::Bool),
    ("fallDamage", "minecraft:fall_damage", Conv::Bool),
    ("fireDamage", "minecraft:fire_damage", Conv::Bool),
    ("forgiveDeadPlayers", "minecraft:forgive_dead_players", Conv::Bool),
    ("freezeDamage", "minecraft:freeze_damage", Conv::Bool),
    ("globalSoundEvents", "minecraft:global_sound_events", Conv::Bool),
    ("keepInventory", "minecraft:keep_inventory", Conv::Bool),
    ("lavaSourceConversion", "minecraft:lava_source_conversion", Conv::Bool),
    ("locatorBar", "minecraft:locator_bar", Conv::Bool),
    ("logAdminCommands", "minecraft:log_admin_commands", Conv::Bool),
    ("maxCommandChainLength", "minecraft:max_command_sequence_length", Conv::Int(0, i32::MAX)),
    ("maxCommandForkCount", "minecraft:max_command_forks", Conv::Int(0, i32::MAX)),
    ("maxEntityCramming", "minecraft:max_entity_cramming", Conv::Int(0, i32::MAX)),
    ("minecartMaxSpeed", "minecraft:max_minecart_speed", Conv::Int(i32::MIN, i32::MAX)),
    ("mobExplosionDropDecay", "minecraft:mob_explosion_drop_decay", Conv::Bool),
    ("mobGriefing", "minecraft:mob_griefing", Conv::Bool),
    ("naturalRegeneration", "minecraft:natural_health_regeneration", Conv::Bool),
    ("playersNetherPortalCreativeDelay", "minecraft:players_nether_portal_creative_delay", Conv::Int(0, i32::MAX)),
    ("playersNetherPortalDefaultDelay", "minecraft:players_nether_portal_default_delay", Conv::Int(0, i32::MAX)),
    ("playersSleepingPercentage", "minecraft:players_sleeping_percentage", Conv::Int(0, i32::MAX)),
    ("projectilesCanBreakBlocks", "minecraft:projectiles_can_break_blocks", Conv::Bool),
    ("pvp", "minecraft:pvp", Conv::Bool),
    ("randomTickSpeed", "minecraft:random_tick_speed", Conv::Int(0, i32::MAX)),
    ("reducedDebugInfo", "minecraft:reduced_debug_info", Conv::Bool),
    ("sendCommandFeedback", "minecraft:send_command_feedback", Conv::Bool),
    ("showDeathMessages", "minecraft:show_death_messages", Conv::Bool),
    ("snowAccumulationHeight", "minecraft:max_snow_accumulation_height", Conv::Int(0, 8)),
    ("spawnMonsters", "minecraft:spawn_monsters", Conv::Bool),
    ("spawnRadius", "minecraft:respawn_radius", Conv::Int(i32::MIN, i32::MAX)),
    ("spawnerBlocksEnabled", "minecraft:spawner_blocks_work", Conv::Bool),
    ("spectatorsGenerateChunks", "minecraft:spectators_generate_chunks", Conv::Bool),
    ("tntExplodes", "minecraft:tnt_explodes", Conv::Bool),
    ("tntExplosionDropDecay", "minecraft:tnt_explosion_drop_decay", Conv::Bool),
    ("universalAnger", "minecraft:universal_anger", Conv::Bool),
    ("waterSourceConversion", "minecraft:water_source_conversion", Conv::Bool),
];

fn parse_bool(v: Option<&Value>, default: &str) -> bool {
    v.and_then(Value::as_str).unwrap_or(default).eq_ignore_ascii_case("true")
}

pub fn fix_game_rules(mut r: Value) -> Value {
    let fire = parse_bool(r.get("doFireTick"), "true");
    let away = parse_bool(r.get("allowFireTicksAwayFromPlayer"), "false");
    let radius = if !fire {
        0
    } else if !away {
        128
    } else {
        -1
    };
    if radius != 128 {
        r.set("minecraft:fire_spread_radius_around_player", Value::Int(radius));
    }
    for k in ["spawnChunkRadius", "entitiesWithPassengersCanUsePortals", "gameLoopFunction", "doFireTick", "allowFireTicksAwayFromPlayer"] {
        r.remove(k);
    }
    for (old, new, conv) in RULES {
        let Some(val) = r.remove(old) else { continue };
        let s = val.as_str().unwrap_or("").to_owned();
        let nv = match conv {
            Conv::Bool => Value::bool(s.eq_ignore_ascii_case("true")),
            Conv::BoolInverted => Value::bool(!s.eq_ignore_ascii_case("true")),
            Conv::Int(min, max) => match s.parse::<i32>() {
                Ok(i) => Value::Int(i.clamp(*min, *max)),
                Err(_) => val,
            },
        };
        r.set(new, nv);
    }
    r
}
