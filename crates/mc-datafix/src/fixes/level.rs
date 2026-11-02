//! LevelDatToSavedDataPreparationFix (4771) and RemoveBlockEntityTagFix (4885).

use super::util::*;
use crate::engine::{Fix, choice_key, decodes};
use crate::map;
use crate::types::{T, TypeRef as R};
use crate::value::Value;

/// vanilla: LevelDatToSavedDataPreparationFix
pub fn saved_data_preparation(v: &mut Value) {
    // fixDragonFight
    if let Some(mut fight) = v.remove("DragonFight") {
        let respawning = as_bool_or(fight.get("IsRespawning"), false);
        for (a, b) in [
            ("NeedsStateScanning", "needs_state_scanning"),
            ("DragonKilled", "dragon_killed"),
            ("PreviouslyKilled", "previously_killed"),
            ("Dragon", "dragon_uuid"),
            ("ExitPortalLocation", "exit_portal_location"),
            ("Gateways", "gateways"),
        ] {
            fight.rename_field(a, b);
        }
        if respawning {
            fight.set("respawn_stage", Value::str("start"));
            fight.set("respawn_time", Value::Int(0));
        }
        fight.remove("IsRespawning");
        v.set("dragon_fight", fight);
    }
    // fixWanderingTrader
    let trader = map! {
        "spawn_delay" => Value::Int(as_int_or(v.get("WanderingTraderSpawnDelay"), 24000)),
        "spawn_chance" => Value::Int(as_int_or(v.get("WanderingTraderSpawnChance"), 25)),
    };
    v.set("wandering_trader_migration_data", trader);
    for k in ["WanderingTraderSpawnDelay", "WanderingTraderSpawnChance", "WanderingTraderId"] {
        v.remove(k);
    }
    // fixWeatherData
    let weather = map! {
        "clear_weather_time" => Value::Int(as_int_or(v.get("clearWeatherTime"), 0)),
        "rain_time" => Value::Int(as_int_or(v.get("rainTime"), 0)),
        "thunder_time" => Value::Int(as_int_or(v.get("thunderTime"), 0)),
        "raining" => Value::bool(as_bool_or(v.get("raining"), false)),
        "thundering" => Value::bool(as_bool_or(v.get("thundering"), false)),
    };
    for k in ["clearWeatherTime", "rainTime", "thunderTime", "raining", "thundering"] {
        v.remove(k);
    }
    v.set("weather_data", weather);
    // fixScheduledEvents
    let events: Vec<Value> = v
        .get("ScheduledEvents")
        .and_then(Value::stream)
        .unwrap_or_default()
        .into_iter()
        .map(|mut e| {
            e.rename_field("Name", "id");
            e.rename_field("TriggerTime", "trigger_time");
            if let Some(mut cb) = e.remove("Callback") {
                cb.rename_field("Type", "type");
                cb.rename_field("Name", "id");
                e.set("callback", cb);
            }
            e
        })
        .collect();
    v.remove("ScheduledEvents");
    v.set("scheduled_events", map! { "events" => Value::List(events) });
    // fixWorldGenSettings
    if let Some(mut w) = v.remove("WorldGenSettings") {
        w.rename_field("generate_features", "generate_structures");
        v.set("world_gen_settings", w);
    }
}

fn be_id_of(v: &Value, cx: &crate::engine::Cx) -> Option<String> {
    if decodes(v, &T::Ref(R::BlockEntity), cx.input) { choice_key(v) } else { None }
}

/// vanilla: RemoveBlockEntityTagFix (component data structure)
pub fn remove_block_entity_tag(key: u32, ids: &'static [&'static str]) -> Fix {
    let drop = move |id: Option<String>| id.is_some_and(|i| ids.contains(&i.as_str()));
    fix_t(
        key,
        "RemoveBlockEntityTagFix",
        vec![
            on(R::ItemStack, move |v, cx| {
                if let Some(c) = v.get_mut("components")
                    && drop(c.get("minecraft:block_entity_data").and_then(|b| be_id_of(b, cx)))
                {
                    c.remove("minecraft:block_entity_data");
                    cx.reread_input(c, R::DataComponents);
                }
                Ok(())
            }),
            on_named(R::Entity, "minecraft:falling_block", move |v, cx| {
                if drop(v.get("TileEntityData").and_then(|b| be_id_of(b, cx))) {
                    v.remove("TileEntityData");
                    cx.reread_input(v, R::Entity);
                }
                Ok(())
            }),
            on(R::Structure, move |v, cx| {
                if let Some(Value::List(blocks)) = v.get_mut("blocks") {
                    for b in blocks {
                        if drop(b.get("nbt").and_then(|n| be_id_of(n, cx))) {
                            b.remove("nbt");
                        }
                    }
                }
                Ok(())
            }),
            on(R::Chunk, move |v, cx| {
                if let Some(Value::List(bes)) = v.get_mut("block_entities") {
                    bes.retain(|b| !drop(be_id_of(b, cx)));
                }
                Ok(())
            }),
        ],
    )
}
