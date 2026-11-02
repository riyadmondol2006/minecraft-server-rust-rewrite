//! Fixes 4420 - 5016 (1.21.6 - 26.3). Client-only fixes (options, debug profiles) are not ported.

use super::util::*;
use super::v1_20::{chunk_delete_light, component_remainder, feature_flag_remove};
use super::v1_21::attributes_rename;
use super::v1_21_5::advancements_rename;
use crate::engine::{Fix, decodes};
use crate::ident::ensure_namespaced;
use crate::map;
use crate::types::{T, TypeRef as R};
use crate::value::{Map, Value};

pub fn fixes(out: &mut Vec<Fix>) {
    out.push(fix_t(
        k(4420, 0),
        "AreaEffectCloudCustomParticleFix",
        vec![on_named(R::Entity, "minecraft:area_effect_cloud", |v, cx| {
            let pt = T::Ref(R::Particle);
            if v.get("Particle").is_some_and(|p| !decodes(p, &pt, cx.input)) {
                // an undecodable field is not typed, so nothing is re-keyed
                super::v1_21_5::aec_custom_particle_untyped(v);
                return Ok(());
            }
            super::v1_21_5::aec_custom_particle(v);
            Ok(())
        })],
    ));
    out.push(add_choices(k(4421, 0), "Added Happy Ghast", R::Entity));
    out.push(feature_flag_remove(k(4424, 0), "Remove Locator Bar experimental feature flag", &["minecraft:locator_bar"]));
    // AddFieldFix(path "locator_bar_icon"): vanilla returns the nested field as the new value
    for t in [R::Player, R::Entity] {
        out.push(fix(
            k(4424, 0),
            "Adding field `style`",
            vec![on(t, |v, _| {
                if let Some(mut icon) = v.get("locator_bar_icon").cloned() {
                    icon.set("style", Value::str("minecraft:default"));
                    *v = icon;
                }
                Ok(())
            })],
        ));
    }
    out.push(add_choices(k(4531, 0), "Added Copper Golem", R::Entity));
    out.push(add_choices(k(4532, 0), "Added Copper Golem Statue Block Entity", R::BlockEntity));
    out.push(add_choices(k(4533, 0), "Added Shelf", R::BlockEntity));
    out.push(fix(
        k(4535, 0),
        "CopperGolemWeatherStateFix",
        vec![on_named(R::Entity, "minecraft:copper_golem", |v, _| {
            v.update("weather_state", |w| {
                let s = match w.as_int().unwrap_or(0) {
                    1 => "exposed",
                    2 => "weathered",
                    3 => "oxidized",
                    _ => "unaffected",
                };
                *w = Value::str(s);
            });
            Ok(())
        })],
    ));
    out.push(chunk_delete_light(k(4537, 0)));
    let chain = renamer1("minecraft:chain", "minecraft:iron_chain");
    out.push(legacy_block_rename(k(4541, 0), "Rename chain to iron_chain", chain.clone()));
    out.push(rename_type(k(4541, 0), "Rename chain to iron_chain", R::ItemName, chain));
    out.push(add_choices(k(4543, 0), "Added Mannequin", R::Entity));
    out.push(fix(
        k(4544, 0),
        "LegacyWorldBorderFix",
        vec![on(R::Level, |v, _| {
            let d = |k: &str, def: f64| Value::Double(v.get(k).and_then(Value::as_double).unwrap_or(def));
            let border = map! {
                "center_x" => d("BorderCenterX", 0.0),
                "center_z" => d("BorderCenterZ", 0.0),
                "size" => d("BorderSize", 5.9999968E7),
                "lerp_time" => Value::Long(v.get("BorderSizeLerpTime").and_then(Value::as_long).unwrap_or(0)),
                "lerp_target" => d("BorderSizeLerpTarget", 0.0),
                "safe_zone" => d("BorderSafeZone", 5.0),
                "damage_per_block" => d("BorderDamagePerBlock", 0.2),
                "warning_blocks" => Value::Int(as_int_or(v.get("BorderWarningBlocks"), 5)),
                "warning_time" => Value::Int(as_int_or(v.get("BorderWarningTime"), 15)),
            };
            for f in [
                "BorderCenterX",
                "BorderCenterZ",
                "BorderSize",
                "BorderSizeLerpTime",
                "BorderSizeLerpTarget",
                "BorderSafeZone",
                "BorderDamagePerBlock",
                "BorderWarningBlocks",
                "BorderWarningTime",
            ] {
                v.remove(f);
            }
            v.set("world_border", border);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4548, 0),
        "WorldSpawnDataFix",
        vec![on(R::Level, |v, _| {
            let x = as_int_or(v.get("SpawnX"), 0);
            let y = as_int_or(v.get("SpawnY"), 0);
            let z = as_int_or(v.get("SpawnZ"), 0);
            let angle = v.get("SpawnAngle").and_then(Value::as_float).unwrap_or(0.0);
            for f in ["SpawnX", "SpawnY", "SpawnZ", "SpawnAngle"] {
                v.remove(f);
            }
            v.set(
                "spawn",
                map! {
                    "dimension" => "minecraft:overworld",
                    "pos" => Value::IntArray(vec![x, y, z]),
                    "yaw" => Value::Float(angle),
                    "pitch" => Value::Float(0.0),
                },
            );
            Ok(())
        })],
    ));
    out.push(fix(
        k(4548, 0),
        "PlayerRespawnDataFix",
        vec![on(R::Player, |v, _| {
            v.update("respawn", |r| {
                let dim = as_string_or(r.get("dimension"), "minecraft:overworld");
                let yaw = r.get("angle").and_then(Value::as_float).unwrap_or(0.0);
                r.set("dimension", Value::String(dim));
                r.set("yaw", Value::Float(yaw));
                r.set("pitch", Value::Float(0.0));
                r.remove("angle");
            });
            Ok(())
        })],
    ));
    out.push(add_choices(k(4648, 0), "Added Nautilus and Zombie Nautilus", R::Entity));
    out.push(component_remainder(k(4649, 0), "TridentAnimationFix", "minecraft:consumable", "minecraft:consumable", |mut c| {
        c.update("animation", |a| {
            if a.as_str() == Some("spear") {
                *a = Value::str("trident");
            }
        });
        Some(c)
    }));
    out.push(add_choices(k(4656, 0), "Added Parched and Camel Husk", R::Entity));
    out.push(fix(
        k(4657, 0),
        "WorldBorderWarningTimeFix",
        vec![on(R::SavedDataWorldBorder, |v, _| {
            v.update("data", |d| d.update("warning_time", |w| *w = Value::Int(w.as_int().unwrap_or(15).wrapping_mul(20))));
            Ok(())
        })],
    ));
    out.push(fix(
        k(4658, 0),
        "GameRuleRegistryFix",
        vec![on(R::Level, |v, _| {
            if let Some(rules) = v.remove("GameRules") {
                v.set("game_rules", super::gamerules::fix_game_rules(rules));
            }
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4763, 0),
        "Villager VillagerDataFinalized default value",
        vec![on_named(R::Entity, "minecraft:villager", |v, _| {
            v.set("VillagerDataFinalized", Value::bool(true));
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4763, 0),
        "Zombie Villager VillagerDataFinalized default value",
        vec![on_named(R::Entity, "minecraft:zombie_villager", |v, _| {
            v.set("VillagerDataFinalized", Value::bool(true));
            Ok(())
        })],
    ));
    out.push(fix(
        k(4766, 0),
        "DayTimeToClockFix",
        vec![on(R::Level, |v, _| {
            let game_time = v.get("Time").and_then(Value::as_long).unwrap_or(0);
            let day_time = v.get("DayTime").and_then(Value::as_long).unwrap_or(game_time);
            v.remove("DayTime");
            v.set(
                "world_clocks",
                map! { "minecraft:overworld" => map! { "total_ticks" => Value::Long(day_time), "paused" => Value::bool(false) } },
            );
            Ok(())
        })],
    ));
    out.push(rename_type(k(4769, 0), "Rename stonecutter recipes", R::Recipe, renamer(STONECUTTER_RECIPES)));
    out.push(advancements_rename(k(4769, 0), "Rename stonecutter recipe advancements", renamer(STONECUTTER_ADVANCEMENTS)));
    out.push(fix(
        k(4771, 0),
        "LevelDatDifficultyFix",
        vec![on(R::LightweightLevel, |v, _| {
            let d = match as_int_or(v.get("Difficulty"), 2) {
                0 => "peaceful",
                1 => "easy",
                3 => "hard",
                _ => "normal",
            };
            let settings = map! {
                "difficulty" => d,
                "hardcore" => Value::bool(as_bool_or(v.get("hardcore"), false)),
                "locked" => Value::bool(as_bool_or(v.get("DifficultyLocked"), false)),
            };
            v.set("difficulty_settings", settings);
            v.remove("Difficulty");
            v.remove("hardcore");
            v.remove("DifficultyLocked");
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4771, 0),
        "LevelSplitSavedDataPreparationFix",
        vec![on(R::Level, |v, cx| {
            super::level::saved_data_preparation(v);
            cx.reread(v, R::Level);
            Ok(())
        })],
    ));
    // 4772 / 4773 / 4899: FileFixerUpper world-layout fixes, not record data (see README)
    out.push(add_choices(k(4881, 0), "Added Sulfur Cube", R::Entity));
    out.push(add_choices(k(4881, 0), "Added Potent Sulfur", R::BlockEntity));
    out.push(super::level::remove_block_entity_tag(k(4885, 0), &["minecraft:bed"]));
    out.push(fix(
        k(4888, 0),
        "RenameNameplateToNameTag",
        attributes_rename(
            |n| {
                if n == "minecraft:nameplate_distance" { "minecraft:name_tag_distance".into() } else { n.to_owned() }
            },
            false,
        ),
    ));
    out.push(fix_t(
        k(4996, 0),
        "Pot decoration structure fix",
        vec![on(R::DataComponents, |v, cx| {
            v.update("minecraft:pot_decorations", unpack_pot_list);
            cx.reread(v, R::DataComponents);
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(4996, 1),
        "PotDecorationsBlockEntityUnflatteningFix",
        vec![on_named(R::BlockEntity, "minecraft:decorated_pot", |v, cx| {
            let mut sherds = v.get("sherds").cloned().unwrap_or(Value::List(vec![]));
            unpack_pot_list(&mut sherds);
            v.set("sherds", sherds);
            cx.reread(v, R::BlockEntity);
            Ok(())
        })],
    ));
    out.push(fix(
        k(4997, 0),
        "Blending Data Fix v49970",
        vec![on(R::Chunk, |v, _| {
            blending_data(v);
            Ok(())
        })],
    ));
    out.push(add_choices(k(4997, 0), "Added Poplar Boat and Poplar Chest Boat", R::Entity));
    out.push(add_choices(k(5000, 0), "Added Cushion", R::Entity));
    // vanilla: SignsOpFlagFix (one fix, a seq of two rules)
    let allow_op = |id| {
        on_named(R::BlockEntity, id, |v, _| {
            v.set("allow_op_features", Value::bool(true));
            Ok(())
        })
    };
    out.push(fix(k(5002, 0), "SignsOpFlagFix", vec![allow_op("minecraft:sign"), allow_op("minecraft:hanging_sign")]));
    out.push(fix(
        k(5006, 0),
        "BlockStateFieldNamesFix",
        vec![on(R::BlockState, |v, _| {
            v.rename_field("Name", "id");
            v.rename_field("Properties", "properties");
            Ok(())
        })],
    ));
    out.push(fix(
        k(5007, 0),
        "SwingAnimationComponentSplitFix",
        vec![on(R::DataComponents, |v, _| {
            if let Some(s) = v.remove("minecraft:swing_animation") {
                v.set("minecraft:attack_animation", s.clone());
                v.set("minecraft:interact_animation", s);
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(5008, 0),
        "ExplorerMapItemFix",
        vec![on(R::ItemStack, |v, cx| {
            explorer_map_item(v, cx);
            Ok(())
        })],
    ));
    out.push(component_remainder(k(5008, 0), "MapColorComponentRemovalFix", "minecraft:map_color", "minecraft:map_color", |_| None));
    out.push(fix(
        k(5009, 0),
        "BlendingDataNoValueHeightFix",
        vec![on(R::Chunk, |v, _| {
            v.update("blending_data", |b| {
                b.update("heights", |h| {
                    let l = h.stream().unwrap_or_default();
                    *h = Value::List(
                        l.iter()
                            .map(|x| {
                                let d = x.as_double().unwrap_or(f64::MAX);
                                Value::Float(if d == f64::MAX { f32::MAX } else { d as f32 })
                            })
                            .collect(),
                    );
                })
            });
            Ok(())
        })],
    ));
    out.push(rename_type(
        k(5012, 0),
        "Rename explorer map items",
        R::ItemName,
        renamer(&[
            ("minecraft:ocean_explorer_map", "minecraft:ocean_monument_map"),
            ("minecraft:swamp_explorer_map", "minecraft:swamp_hut_map"),
            ("minecraft:trial_explorer_map", "minecraft:buried_trial_chambers_map"),
            ("minecraft:woodland_explorer_map", "minecraft:woodland_mansion_map"),
            ("minecraft:jungle_explorer_map", "minecraft:jungle_pyramid_map"),
        ]),
    ));
    out.push(fix(
        k(5013, 0),
        "MergeTerrainChunkStatusFix",
        vec![on(R::Chunk, |v, cx| {
            merge_terrain_status(v, cx);
            Ok(())
        })],
    ));
    out.push(fix(
        k(5014, 0),
        "Remove inline block transformer component",
        vec![on(R::DataComponents, |v, _| {
            v.remove("minecraft:block_transformer");
            Ok(())
        })],
    ));
    out.push(fix(
        k(5016, 0),
        "UnfilledBuriedTreasureMapFix",
        vec![on(R::ItemStack, |v, _| {
            if v.get_str("id") != Some("minecraft:map") {
                return Ok(());
            }
            if let Some(c) = v.get_mut("components")
                && c.get("minecraft:item_name").and_then(plain_translation_key).as_deref() == Some("filled_map.buried_treasure")
            {
                c.update("minecraft:item_name", |n| n.set("translate", Value::str("item.minecraft.buried_treasure_map")));
            }
            Ok(())
        })],
    ));
}

const STONECUTTER_RECIPES: &[(&str, &str)] = &[
    ("minecraft:chiseled_stone_bricks_stone_from_stonecutting", "minecraft:chiseled_stone_bricks_from_stone_stonecutting"),
    (
        "minecraft:end_stone_brick_slab_from_end_stone_brick_stonecutting",
        "minecraft:end_stone_brick_slab_from_end_stone_bricks_stonecutting",
    ),
    (
        "minecraft:end_stone_brick_stairs_from_end_stone_brick_stonecutting",
        "minecraft:end_stone_brick_stairs_from_end_stone_bricks_stonecutting",
    ),
    (
        "minecraft:end_stone_brick_wall_from_end_stone_brick_stonecutting",
        "minecraft:end_stone_brick_wall_from_end_stone_bricks_stonecutting",
    ),
    (
        "minecraft:mossy_stone_brick_slab_from_mossy_stone_brick_stonecutting",
        "minecraft:mossy_stone_brick_slab_from_mossy_stone_bricks_stonecutting",
    ),
    (
        "minecraft:mossy_stone_brick_stairs_from_mossy_stone_brick_stonecutting",
        "minecraft:mossy_stone_brick_stairs_from_mossy_stone_bricks_stonecutting",
    ),
    (
        "minecraft:mossy_stone_brick_wall_from_mossy_stone_brick_stonecutting",
        "minecraft:mossy_stone_brick_wall_from_mossy_stone_bricks_stonecutting",
    ),
    ("minecraft:prismarine_brick_slab_from_prismarine_stonecutting", "minecraft:prismarine_brick_slab_from_prismarine_bricks_stonecutting"),
    (
        "minecraft:prismarine_brick_stairs_from_prismarine_stonecutting",
        "minecraft:prismarine_brick_stairs_from_prismarine_bricks_stonecutting",
    ),
    ("minecraft:quartz_slab_from_stonecutting", "minecraft:quartz_slab_from_quartz_block_stonecutting"),
    ("minecraft:stone_brick_walls_from_stone_stonecutting", "minecraft:stone_brick_wall_from_stone_stonecutting"),
];
const STONECUTTER_ADVANCEMENTS: &[(&str, &str)] = &[
    (
        "minecraft:recipes/building_blocks/chiseled_stone_bricks_stone_from_stonecutting",
        "minecraft:recipes/building_blocks/chiseled_stone_bricks_from_stone_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/end_stone_brick_slab_from_end_stone_brick_stonecutting",
        "minecraft:recipes/building_blocks/end_stone_brick_slab_from_end_stone_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/end_stone_brick_stairs_from_end_stone_brick_stonecutting",
        "minecraft:recipes/building_blocks/end_stone_brick_stairs_from_end_stone_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/decorations/end_stone_brick_wall_from_end_stone_brick_stonecutting",
        "minecraft:recipes/decorations/end_stone_brick_wall_from_end_stone_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/mossy_stone_brick_slab_from_mossy_stone_brick_stonecutting",
        "minecraft:recipes/building_blocks/mossy_stone_brick_slab_from_mossy_stone_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/mossy_stone_brick_stairs_from_mossy_stone_brick_stonecutting",
        "minecraft:recipes/building_blocks/mossy_stone_brick_stairs_from_mossy_stone_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/mossy_stone_brick_wall_from_mossy_stone_brick_stonecutting",
        "minecraft:recipes/decorations/mossy_stone_brick_wall_from_mossy_stone_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/prismarine_brick_slab_from_prismarine_stonecutting",
        "minecraft:recipes/building_blocks/prismarine_brick_slab_from_prismarine_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/prismarine_brick_stairs_from_prismarine_stonecutting",
        "minecraft:recipes/building_blocks/prismarine_brick_stairs_from_prismarine_bricks_stonecutting",
    ),
    (
        "minecraft:recipes/building_blocks/quartz_slab_from_stonecutting",
        "minecraft:recipes/building_blocks/quartz_slab_from_quartz_block_stonecutting",
    ),
    (
        "minecraft:recipes/decorations/stone_brick_walls_from_stone_stonecutting",
        "minecraft:recipes/decorations/stone_brick_wall_from_stone_stonecutting",
    ),
];

/// `ExtraDataFixUtils.getPlainTranslationKey`
fn plain_translation_key(v: &Value) -> Option<String> {
    match v {
        Value::Compound(m) if m.len() == 1 => m.get("translate")?.as_str().map(str::to_owned),
        _ => None,
    }
}

/// vanilla: PotDecorationsComponentUnflatteningFix.unpackList
pub fn unpack_pot_list(v: &mut Value) {
    let Some(list) = v.stream() else { return };
    let names: Vec<Option<String>> = list.iter().map(|s| s.as_str().map(str::to_owned)).collect();
    let mut out = Map::new();
    for (i, side) in ["back", "left", "right", "front"].iter().enumerate() {
        let s = names.get(i).cloned().flatten().unwrap_or_else(|| "minecraft:brick".to_owned());
        if s.is_empty() {
            return;
        }
        out.insert((*side).to_owned(), map! { "id" => s });
    }
    *v = Value::Compound(out);
}

/// vanilla: BlendingDataFix.updateChunkTag
fn blending_data(v: &mut Value) {
    const SKIP: [&str; 4] = ["minecraft:empty", "minecraft:structure_starts", "minecraft:structure_references", "minecraft:biomes"];
    v.remove("blending_data");
    let overworld = v.get("__context").and_then(|c| c.get_str("dimension")) == Some("minecraft:overworld");
    let Some(status) = v.get("Status").cloned() else { return };
    if !overworld {
        return;
    }
    let status = ensure_namespaced(status.as_str().unwrap_or("empty"));
    let blend =
        |min_y: i32, height: i32| map! { "min_section" => Value::Int(min_y >> 4), "max_section" => Value::Int((min_y + height) >> 4) };
    if !SKIP.contains(&status.as_str()) {
        v.set("blending_data", blend(-64, 384));
    } else if let Some(b) = v.get("below_zero_retrogen") {
        let target = ensure_namespaced(b.get_str("target_status").unwrap_or("empty"));
        if !SKIP.contains(&target.as_str()) {
            v.set("blending_data", blend(0, 256));
        }
    }
}

fn explorer_map_item(v: &mut Value, _cx: &mut crate::engine::Cx) {
    if v.get_str("id") != Some("minecraft:filled_map") {
        return;
    }
    let Some(c) = v.get("components") else { return };
    let Some(deco) = c.get("minecraft:map_decorations").and_then(|d| d.get("+")) else { return };
    let ty = ensure_namespaced(deco.get_str("type").unwrap_or(""));
    let (item, legacy) = match ty.as_str() {
        "minecraft:mansion" => ("minecraft:woodland_explorer_map", "filled_map.mansion"),
        "minecraft:monument" => ("minecraft:ocean_explorer_map", "filled_map.monument"),
        "minecraft:trial_chambers" => ("minecraft:trial_explorer_map", "filled_map.trial_chambers"),
        "minecraft:jungle_temple" => ("minecraft:jungle_explorer_map", "filled_map.explorer_jungle"),
        "minecraft:swamp_hut" => ("minecraft:swamp_explorer_map", "filled_map.explorer_swamp"),
        "minecraft:village_desert" => ("minecraft:desert_village_map", "filled_map.village_desert"),
        "minecraft:village_plains" => ("minecraft:plains_village_map", "filled_map.village_plains"),
        "minecraft:village_savanna" => ("minecraft:savanna_village_map", "filled_map.village_savanna"),
        "minecraft:village_snowy" => ("minecraft:snowy_village_map", "filled_map.village_snowy"),
        "minecraft:village_taiga" => ("minecraft:taiga_village_map", "filled_map.village_taiga"),
        "minecraft:red_x" => ("minecraft:buried_treasure_map", "filled_map.buried_treasure"),
        _ => return,
    };
    v.set("id", Value::str(item));
    v.update("components", |c| {
        if c.get("minecraft:item_name").and_then(plain_translation_key).as_deref() == Some(legacy) {
            c.remove("minecraft:item_name");
        }
    });
    _cx.reread_input(v, R::ItemStack);
}

/// vanilla: MergeTerrainChunkStatusFix
fn merge_terrain_status(v: &mut Value, cx: &crate::engine::Cx) {
    let unwrap = |x: Option<&Value>| ensure_namespaced(x.and_then(Value::as_str).unwrap_or("minecraft:empty"));
    let fix_status = |s: &str| -> String {
        match s {
            "minecraft:carvers" => "minecraft:terrain".into(),
            "minecraft:noise" | "minecraft:surface" => "minecraft:biomes".into(),
            _ => s.to_owned(),
        }
    };
    let old = unwrap(v.get("Status"));
    v.set("Status", Value::String(fix_status(&old)));
    let mut old_target = None;
    if let Some(b) = v.get_mut("below_zero_retrogen") {
        let t = unwrap(b.get("target_status"));
        b.set("target_status", Value::String(fix_status(&t)));
        old_target = Some(t);
    }
    let inter = |s: &str| s == "minecraft:noise" || s == "minecraft:surface";
    let status_inter = inter(&old);
    let target_inter = old_target.as_deref().is_some_and(inter);
    if !status_inter && !target_inter {
        return;
    }
    let only_below_zero = !(old_target.is_none() || target_inter);
    v.remove("Heightmaps");
    v.remove("blending_data");
    let sections_t = match cx.input.template(R::Chunk) {
        T::And(parts) => parts.iter().find_map(|p| match p {
            T::Opt("sections", t) => Some((**t).clone()),
            _ => None,
        }),
        _ => None,
    };
    if let (Some(t), Some(sections)) = (sections_t, v.get_mut("sections"))
        && decodes(sections, &t, cx.input)
        && let Value::List(l) = sections
    {
        for s in l {
            let y = s.get("Y").and_then(Value::as_number).map(|n| n.byte_value()).unwrap_or(0);
            if y >= 0 && only_below_zero {
                continue;
            }
            s.remove("block_states");
        }
    }
}
