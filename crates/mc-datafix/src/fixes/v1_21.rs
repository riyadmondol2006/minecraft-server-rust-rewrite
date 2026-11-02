//! Fixes 3938 - 4187 (1.21 - 1.21.4).

use super::util::*;
use super::v1_20::{component_remainder, feature_flag_remove};
use crate::engine::{Fix, Rule};
use crate::ident::ensure_namespaced;
use crate::map;
use crate::text::{extract_translation_string, translatable_component_json};
use crate::types::TypeRef as R;
use crate::value::Value;
use std::sync::OnceLock;

pub fn fixes(out: &mut Vec<Fix>) {
    out.push(fix_t(
        k(3938, 0),
        "Fix Arrow stored weapon",
        vec![
            on_named(R::Entity, "minecraft:arrow", |v, cx| {
                cx.reread(v, R::Entity);
                Ok(())
            }),
            on_named(R::Entity, "minecraft:spectral_arrow", |v, cx| {
                cx.reread(v, R::Entity);
                Ok(())
            }),
        ],
    ));
    out.push(feature_flag_remove(k(3939, 0), "Remove 1.21 feature toggle", &["minecraft:update_1_21"]));
    out.push(super::attributes::attribute_modifier_id_fix(k(3945, 0)));
    out.push(fix(
        k(3945, 0),
        "JukeboxTicksSinceSongStartedFix",
        vec![on_named(R::BlockEntity, "minecraft:jukebox", |v, _| {
            let since = v
                .get("TickCount")
                .and_then(Value::as_long)
                .unwrap_or(0)
                .wrapping_sub(v.get("RecordStartTick").and_then(Value::as_long).unwrap_or(0));
            v.remove("IsPlaying");
            v.remove("TickCount");
            v.remove("RecordStartTick");
            if since > 0 {
                v.set("ticks_since_song_started", Value::Long(since));
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(4054, 0),
        "OminousBannerRarityFix",
        vec![
            on_named(R::BlockEntity, "minecraft:banner", |v, cx| {
                ominous_rarity(v, cx);
                Ok(())
            }),
            on(R::ItemStack, |v, cx| {
                if v.get_str("id") == Some("minecraft:white_banner") {
                    ominous_rarity(v, cx);
                }
                Ok(())
            }),
        ],
    ));
    out.push(fix(
        k(4055, 0),
        "AttributeIdPrefixFix",
        attributes_rename(
            |id| {
                let ns = ensure_namespaced(id);
                for p in ["generic.", "horse.", "player.", "zombie."] {
                    let np = ensure_namespaced(p);
                    if let Some(rest) = ns.strip_prefix(np.as_str()) {
                        return format!("minecraft:{rest}");
                    }
                }
                id.to_owned()
            },
            true,
        ),
    ));
    out.push(fix_t(
        k(4059, 0),
        "Food to consumable fix",
        vec![on(R::DataComponents, |v, cx| {
            if let Some(food) = v.get("minecraft:food").cloned() {
                let eat = food.get("eat_seconds").and_then(Value::as_float).unwrap_or(1.6);
                let effects: Vec<Value> = food
                    .get("effects")
                    .and_then(Value::stream)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|e| {
                        map! {
                            "type" => "minecraft:apply_effects",
                            "effects" => Value::List(e.get("effect").cloned().into_iter().collect()),
                            "probability" => Value::Float(e.get("probability").and_then(Value::as_float).unwrap_or(1.0)),
                        }
                    })
                    .collect();
                if let Some(r) = food.get("using_converts_to") {
                    v.set("minecraft:use_remainder", r.clone());
                }
                let mut f = food.clone();
                f.remove("eat_seconds");
                f.remove("effects");
                f.remove("using_converts_to");
                v.set("minecraft:food", f);
                v.set(
                    "minecraft:consumable",
                    map! { "consume_seconds" => Value::Float(eat), "on_consume_effects" => Value::List(effects) },
                );
            }
            cx.reread(v, R::DataComponents);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4061, 0),
        "TrialSpawnerConfigInRegistryFix",
        vec![on_named(R::BlockEntity, "minecraft:trial_spawner", |v, _| {
            let (Some(n), Some(o)) = (v.get("normal_config"), v.get("ominous_config")) else { return Ok(()) };
            if let Some(loc) = trial_configs().iter().find(|(a, b, _)| a.same(n) && b.same(o)).map(|(_, _, l)| *l) {
                v.set("normal_config", Value::String(format!("minecraft:{loc}/normal")));
                v.set("ominous_config", Value::String(format!("minecraft:{loc}/ominous")));
            }
            Ok(())
        })],
    ));
    out.push(component_remainder(
        k(4064, 0),
        "FireResistantToDamageResistantComponentFix",
        "minecraft:fire_resistant",
        "minecraft:damage_resistant",
        |_| Some(map! { "types" => "#minecraft:is_fire" }),
    ));
    out.push(fix_t(
        k(4067, 0),
        "BoatSplitFix",
        vec![on(R::Entity, |v, _| {
            // vanilla quirk: the remainder update after the type cast misses, so "Type" stays
            let Some(id) = crate::engine::choice_key(v) else { return Ok(()) };
            let chest = id == "minecraft:chest_boat";
            if id != "minecraft:boat" && !chest {
                return Ok(());
            }
            let variant = v.get_str("Type").map(str::to_owned);
            let new_id = boat_id(variant.as_deref(), chest);
            v.set("id", Value::str(new_id));
            Ok(())
        })],
    ));
    out.push(feature_flag_remove(k(4067, 0), "Remove Bundle experimental feature flag", &["minecraft:bundle"]));
    out.push(component_remainder(k(4068, 0), "LockComponentPredicateFix", "minecraft:lock", "minecraft:lock", fix_lock));
    out.push(fix(
        k(4068, 0),
        "ContainerBlockEntityLockPredicateFix",
        vec![on(R::BlockEntity, |v, cx| {
            // target: the block entity choice; block entities of unknown ids are not typed
            if crate::engine::choice_key(v).is_some_and(|k| cx.input.block_entities.contains_key(&k))
                && let Some(l) = v.remove("Lock")
                && let Some(n) = fix_lock(l)
            {
                v.set("lock", n);
            }
            Ok(())
        })],
    ));
    out.push(add_choices(k(4070, 0), "Added Pale Oak Boat and Pale Oak Chest Boat", R::Entity));
    out.push(add_choices(k(4071, 0), "Added Creaking", R::Entity));
    out.push(add_choices(k(4071, 0), "Added Creaking Heart", R::BlockEntity));
    out.push(fix(
        k(4081, 0),
        "EntitySalmonSizeFix",
        vec![on_named(R::Entity, "minecraft:salmon", |v, _| {
            if as_string_or(v.get("type"), "medium") != "large" {
                v.set("type", Value::str("medium"));
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(4173, 0),
        "Rename TNT Minecart fuse",
        vec![on_named(R::Entity, "minecraft:tnt_minecart", |v, _| {
            v.rename_field("TNTFuse", "fuse");
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4175, 0),
        "equippable asset rename fix",
        vec![on(R::DataComponents, |v, cx| {
            let t = crate::types::ofields(vec![(
                "allowed_entities",
                crate::types::or(crate::types::r(R::EntityName), crate::types::list(crate::types::r(R::EntityName))),
            )]);
            if let Some(e) = v.get_mut("minecraft:equippable")
                && crate::engine::decodes(e, &t, cx.input)
            {
                e.rename_field("model", "asset_id");
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(4175, 0),
        "Custom Model Data expansion",
        vec![on(R::DataComponents, |v, _| {
            v.update("minecraft:custom_model_data", |c| {
                let f = c.as_float().unwrap_or(0.0);
                *c = map! { "floats" => Value::List(vec![Value::Float(f)]) };
            });
            Ok(())
        })],
    ));
    out.push(fix(
        k(4176, 0),
        "BlockEntityLockToComponentFix",
        vec![on(R::BlockEntity, |v, _| {
            if let Some(l) = v.get("lock").cloned() {
                match invalid_lock(l) {
                    Some(n) => v.set("lock", n),
                    None => {
                        v.remove("lock");
                    }
                }
            }
            Ok(())
        })],
    ));
    out.push(component_remainder(k(4176, 0), "InvalidLockComponentPredicateFix", "minecraft:lock", "minecraft:lock", invalid_lock));
    out.push(feature_flag_remove(k(4180, 0), "Remove Winter Drop toggle", &["minecraft:winter_drop"]));
    for id in ["minecraft:furnace", "minecraft:smoker", "minecraft:blast_furnace"] {
        out.push(fix(
            k(4181, 0),
            "BlockEntityFurnaceBurnTimeFix",
            vec![on_named(R::BlockEntity, id, |v, _| {
                v.rename_field("CookTime", "cooking_time_spent");
                v.rename_field("CookTimeTotal", "cooking_total_time");
                v.rename_field("BurnTime", "lit_time_remaining");
                if let Some(l) = v.get("lit_time_remaining").cloned() {
                    v.set("lit_total_time", l);
                }
                Ok(())
            })],
        ));
    }
    for (name, id, from, to) in [
        ("Villager follow range fix undo", "minecraft:villager", 48.0, 16.0),
        ("Bee follow range fix", "minecraft:bee", 48.0, 16.0),
        ("Allay follow range fix", "minecraft:allay", 48.0, 16.0),
        ("Llama follow range fix", "minecraft:llama", 40.0, 16.0),
        ("Piglin Brute follow range fix", "minecraft:piglin_brute", 16.0, 12.0),
        ("Warden follow range fix", "minecraft:warden", 16.0, 24.0),
    ] {
        out.push(fix(
            k(4187, 0),
            name,
            vec![on_named(R::Entity, id, move |v, _| {
                v.update("attributes", |a| {
                    let mut l = a.stream().unwrap_or_default();
                    for at in &mut l {
                        if ensure_namespaced(at.get_str("id").unwrap_or("")) == "minecraft:follow_range" {
                            let base = at.get("base").and_then(Value::as_double).unwrap_or(0.0);
                            at.set("base", Value::Double(if base == from { to } else { base }));
                        }
                    }
                    *a = Value::List(l);
                });
                Ok(())
            })],
        ));
    }
}

fn boat_id(variant: Option<&str>, chest: bool) -> &'static str {
    let v = variant.unwrap_or("");
    match (chest, v) {
        (false, "spruce") => "minecraft:spruce_boat",
        (false, "birch") => "minecraft:birch_boat",
        (false, "jungle") => "minecraft:jungle_boat",
        (false, "acacia") => "minecraft:acacia_boat",
        (false, "cherry") => "minecraft:cherry_boat",
        (false, "dark_oak") => "minecraft:dark_oak_boat",
        (false, "mangrove") => "minecraft:mangrove_boat",
        (false, "bamboo") => "minecraft:bamboo_raft",
        (false, _) => "minecraft:oak_boat",
        (true, "spruce") => "minecraft:spruce_chest_boat",
        (true, "birch") => "minecraft:birch_chest_boat",
        (true, "jungle") => "minecraft:jungle_chest_boat",
        (true, "acacia") => "minecraft:acacia_chest_boat",
        (true, "cherry") => "minecraft:cherry_chest_boat",
        (true, "dark_oak") => "minecraft:dark_oak_chest_boat",
        (true, "mangrove") => "minecraft:mangrove_chest_boat",
        (true, "bamboo") => "minecraft:bamboo_chest_raft",
        (true, _) => "minecraft:oak_chest_boat",
    }
}

/// vanilla: OminousBannerRarityFix.fix on the `components` field (typed DATA_COMPONENTS)
fn ominous_rarity(v: &mut Value, _cx: &mut crate::engine::Cx) {
    let Some(c) = v.get_mut("components") else { return };
    let ominous = c.get("minecraft:item_name").and_then(Value::as_str).and_then(extract_translation_string).as_deref()
        == Some("block.minecraft.ominous_banner");
    if ominous {
        c.set("minecraft:item_name", Value::String(translatable_component_json("block.minecraft.ominous_banner")));
        c.set("minecraft:rarity", Value::str("uncommon"));
    }
}

/// vanilla: AttributesRenameFix
pub fn attributes_rename(f: fn(&str) -> String, old_component_format: bool) -> Vec<Rule> {
    let fix_field = move |e: &mut Value, field: &str| {
        e.update(field, |x| {
            if let Some(s) = x.as_str() {
                *x = Value::String(f(s));
            }
        });
    };
    let list_update = move |l: &mut Value, field: &'static str| {
        if let Some(mut els) = l.stream() {
            for e in &mut els {
                fix_field(e, field);
            }
            *l = Value::List(els);
        }
    };
    vec![
        on(R::DataComponents, move |v, _| {
            v.update("minecraft:attribute_modifiers", |am| {
                if old_component_format {
                    am.update("modifiers", |m| list_update(m, "type"));
                } else {
                    list_update(am, "type");
                }
            });
            Ok(())
        }),
        on(R::Entity, move |v, _| {
            v.update("attributes", |a| list_update(a, "id"));
            Ok(())
        }),
        on(R::Player, move |v, _| {
            v.update("attributes", |a| list_update(a, "id"));
            Ok(())
        }),
    ]
}

/// vanilla: LockComponentPredicateFix.fixLock
fn fix_lock(v: Value) -> Option<Value> {
    let name = v.as_str()?;
    if name.is_empty() {
        return None;
    }
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    Some(map! { "components" => map! { "minecraft:custom_name" => format!("\"{escaped}\"") } })
}

/// vanilla: InvalidLockComponentFix.fixLock
fn invalid_lock(v: Value) -> Option<Value> {
    let one = |v: &Value, f: &str| -> Option<Value> {
        match v {
            Value::Compound(m) if m.len() == 1 => m.get(f).cloned(),
            _ => None,
        }
    };
    let broken = one(&v, "components").and_then(|c| one(&c, "minecraft:custom_name")).is_some_and(|n| n.as_str() == Some("\"\""));
    if broken { None } else { Some(v) }
}

/// vanilla: TrialSpawnerConfigInRegistryFix.VanillaTrialChambers
fn trial_configs() -> &'static Vec<(Value, Value, &'static str)> {
    static T: OnceLock<Vec<(Value, Value, &'static str)>> = OnceLock::new();
    T.get_or_init(|| {
        const KEY: &str = r#"loot_tables_to_eject: [{data: "minecraft:spawners/ominous/trial_chamber/key", weight: 3}, {data: "minecraft:spawners/ominous/trial_chamber/consumables", weight: 7}]"#;
        let melee = |e: &str| format!(r#"{{{KEY}, spawn_potentials: [{{data: {{entity: {e}, equipment: {{loot_table: "minecraft:equipment/trial_chamber_melee", slot_drop_chances: 0.0f}}}}, weight: 1}}]}}"#);
        let ranged = |e: &str| format!(r#"{{{KEY}, spawn_potentials: [{{data: {{entity: {e}, equipment: {{loot_table: "minecraft:equipment/trial_chamber_ranged", slot_drop_chances: 0.0f}}}}, weight: 1}}]}}"#);
        let small = format!("{{{KEY}, simultaneous_mobs: 4.0f, total_mobs: 12.0f}}");
        let normal = |sim: &str, per: &str, e: &str, ticks: i32| {
            format!(r#"{{simultaneous_mobs: {sim}, simultaneous_mobs_added_per_player: {per}, spawn_potentials: [{{data: {{entity: {e}}}, weight: 1}}], ticks_between_spawn: {ticks}}}"#)
        };
        let defs: Vec<(&'static str, String, String)> = vec![
            ("trial_chamber/breeze",
             r#"{simultaneous_mobs: 1.0f, simultaneous_mobs_added_per_player: 0.5f, spawn_potentials: [{data: {entity: {id: "minecraft:breeze"}}, weight: 1}], ticks_between_spawn: 20, total_mobs: 2.0f, total_mobs_added_per_player: 1.0f}"#.into(),
             format!("{{{KEY}, simultaneous_mobs: 2.0f, total_mobs: 4.0f}}")),
            ("trial_chamber/melee/husk", normal("3.0f", "0.5f", r#"{id: "minecraft:husk"}"#, 20), melee(r#"{id: "minecraft:husk"}"#)),
            ("trial_chamber/melee/spider", normal("3.0f", "0.5f", r#"{id: "minecraft:spider"}"#, 20), small.clone()),
            ("trial_chamber/melee/zombie", normal("3.0f", "0.5f", r#"{id: "minecraft:zombie"}"#, 20), melee(r#"{id: "minecraft:zombie"}"#)),
            ("trial_chamber/ranged/poison_skeleton", normal("3.0f", "0.5f", r#"{id: "minecraft:bogged"}"#, 20), ranged(r#"{id: "minecraft:bogged"}"#)),
            ("trial_chamber/ranged/skeleton", normal("3.0f", "0.5f", r#"{id: "minecraft:skeleton"}"#, 20), ranged(r#"{id: "minecraft:skeleton"}"#)),
            ("trial_chamber/ranged/stray", normal("3.0f", "0.5f", r#"{id: "minecraft:stray"}"#, 20), ranged(r#"{id: "minecraft:stray"}"#)),
            ("trial_chamber/slow_ranged/poison_skeleton", normal("4.0f", "2.0f", r#"{id: "minecraft:bogged"}"#, 160), ranged(r#"{id: "minecraft:bogged"}"#)),
            ("trial_chamber/slow_ranged/skeleton", normal("4.0f", "2.0f", r#"{id: "minecraft:skeleton"}"#, 160), ranged(r#"{id: "minecraft:skeleton"}"#)),
            ("trial_chamber/slow_ranged/stray", normal("4.0f", "2.0f", r#"{id: "minecraft:stray"}"#, 160), ranged(r#"{id: "minecraft:stray"}"#)),
            ("trial_chamber/small_melee/baby_zombie", normal("2.0f", "0.5f", r#"{IsBaby: 1b, id: "minecraft:zombie"}"#, 20), melee(r#"{IsBaby: 1b, id: "minecraft:zombie"}"#)),
            ("trial_chamber/small_melee/cave_spider", normal("3.0f", "0.5f", r#"{id: "minecraft:cave_spider"}"#, 20), small.clone()),
            ("trial_chamber/small_melee/silverfish", normal("3.0f", "0.5f", r#"{id: "minecraft:silverfish"}"#, 20), small.clone()),
            ("trial_chamber/small_melee/slime",
             r#"{simultaneous_mobs: 3.0f, simultaneous_mobs_added_per_player: 0.5f, spawn_potentials: [{data: {entity: {Size: 1, id: "minecraft:slime"}}, weight: 3}, {data: {entity: {Size: 2, id: "minecraft:slime"}}, weight: 1}], ticks_between_spawn: 20}"#.into(),
             small.clone()),
        ];
        let parse = |s: &str| Value::from_tag(mc_nbt::parse_snbt(s).expect("vanilla trial spawner config"));
        let mut out = Vec::new();
        for (loc, n, o) in defs {
            let normal = parse(&n);
            let ominous = parse(&o);
            let mut merged = normal.clone();
            merge(&mut merged, &ominous);
            let mut no_defaults = merged.clone();
            remove_defaults(&mut no_defaults);
            out.push((normal.clone(), ominous, loc));
            out.push((normal.clone(), merged, loc));
            out.push((normal, no_defaults, loc));
        }
        out
    })
}

/// `CompoundTag.merge`
fn merge(a: &mut Value, b: &Value) {
    let (Value::Compound(am), Value::Compound(bm)) = (a, b) else { return };
    for (k, bv) in bm {
        match (am.get_mut(k), bv) {
            (Some(av @ Value::Compound(_)), Value::Compound(_)) => merge(av, bv),
            _ => {
                am.insert(k.clone(), bv.clone());
            }
        }
    }
}

fn remove_defaults(t: &mut Value) {
    let int_is = |t: &Value, k: &str, x: i32| t.get(k).and_then(Value::as_int).unwrap_or(0) == x;
    let float_is = |t: &Value, k: &str, x: f32| t.get(k).and_then(Value::as_float).unwrap_or(0.0) == x;
    if int_is(t, "spawn_range", 4) {
        t.remove("spawn_range");
    }
    if float_is(t, "total_mobs", 6.0) {
        t.remove("total_mobs");
    }
    if float_is(t, "simultaneous_mobs", 2.0) {
        t.remove("simultaneous_mobs");
    }
    if float_is(t, "total_mobs_added_per_player", 2.0) {
        t.remove("total_mobs_added_per_player");
    }
    if float_is(t, "simultaneous_mobs_added_per_player", 1.0) {
        t.remove("simultaneous_mobs_added_per_player");
    }
    if int_is(t, "ticks_between_spawn", 40) {
        t.remove("ticks_between_spawn");
    }
}
