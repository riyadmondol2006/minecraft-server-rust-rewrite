//! Fixes 2967 - 3108 (1.18.2 - 1.19.x).

use super::util::*;
use crate::Error;
use crate::engine::Fix;
use crate::types::TypeRef as R;
use crate::value::{Map, Value};

pub fn fixes(out: &mut Vec<Fix>) {
    out.push(fix(
        k(2967, 0),
        "StructureSettingsFlatten",
        vec![on(R::WorldGenSettings, |v, _| {
            // vanilla: StructureSettingsFlattenFix
            if let Some(Value::Compound(dims)) = v.get_mut("dimensions") {
                for dim in dims.values_mut() {
                    dim.update("generator", |g| {
                        g.update("settings", |s| {
                            s.update("structures", fix_structure_settings);
                        })
                    });
                }
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(2970, 0),
        "StucturesToConfiguredStructures",
        vec![on(R::Chunk, |v, _| {
            structures_become_configured(v);
            Ok(())
        })],
    ));
    out.push(add_choices(k(3076, 0), "Added Sculk Catalyst", R::BlockEntity));
    out.push(fix_t(
        k(3077, 0),
        "ChunkDeleteIgnoredLightDataFix",
        vec![on(R::Chunk, |v, _| {
            let light_on = as_bool_or(v.get("isLightOn"), false);
            if !light_on && let Some(Value::List(sections)) = v.get_mut("sections") {
                for s in sections {
                    s.remove("BlockLight");
                    s.remove("SkyLight");
                }
            }
            Ok(())
        })],
    ));
    out.push(add_choices(k(3078, 0), "Added Frog", R::Entity));
    out.push(add_choices(k(3078, 0), "Added Tadpole", R::Entity));
    out.push(add_choices(k(3078, 0), "Added Sculk Shrieker", R::BlockEntity));
    out.push(add_choices(k(3081, 0), "Added Warden", R::Entity));
    out.push(add_choices(k(3082, 0), "Added Chest Boat", R::Entity));
    out.push(add_choices(k(3083, 0), "Added Allay", R::Entity));
    out.push(rename_type(
        k(3084, 0),
        "game_event_renames_3084",
        R::GameEventName,
        renamer(&[
            ("minecraft:block_press", "minecraft:block_activate"),
            ("minecraft:block_switch", "minecraft:block_activate"),
            ("minecraft:block_unpress", "minecraft:block_deactivate"),
            ("minecraft:block_unswitch", "minecraft:block_deactivate"),
            ("minecraft:drinking_finish", "minecraft:drink"),
            ("minecraft:elytra_free_fall", "minecraft:elytra_glide"),
            ("minecraft:entity_damaged", "minecraft:entity_damage"),
            ("minecraft:entity_dying", "minecraft:entity_die"),
            ("minecraft:entity_killed", "minecraft:entity_die"),
            ("minecraft:mob_interact", "minecraft:entity_interact"),
            ("minecraft:ravager_roar", "minecraft:entity_roar"),
            ("minecraft:ring_bell", "minecraft:block_change"),
            ("minecraft:shulker_close", "minecraft:container_close"),
            ("minecraft:shulker_open", "minecraft:container_open"),
            ("minecraft:wolf_shaking", "minecraft:entity_shake"),
        ]),
    ));
    out.push(entity_variant(k(3086, 0), "Change cat variant type", "minecraft:cat", "CatType", |i| {
        Some(CAT_VARIANTS.get(i as usize).copied().unwrap_or("minecraft:tabby"))
    }));
    out.push(criteria_rename(
        k(3086, 0),
        "Migrate cat variant advancement",
        "minecraft:husbandry/complete_catalogue",
        raw_renamer(&[
            ("textures/entity/cat/tabby.png", "minecraft:tabby"),
            ("textures/entity/cat/black.png", "minecraft:black"),
            ("textures/entity/cat/red.png", "minecraft:red"),
            ("textures/entity/cat/siamese.png", "minecraft:siamese"),
            ("textures/entity/cat/british_shorthair.png", "minecraft:british"),
            ("textures/entity/cat/calico.png", "minecraft:calico"),
            ("textures/entity/cat/persian.png", "minecraft:persian"),
            ("textures/entity/cat/ragdoll.png", "minecraft:ragdoll"),
            ("textures/entity/cat/white.png", "minecraft:white"),
            ("textures/entity/cat/jellie.png", "minecraft:jellie"),
            ("textures/entity/cat/all_black.png", "minecraft:all_black"),
        ]),
    ));
    out.push(entity_variant(k(3087, 0), "Change frog variant type", "minecraft:frog", "Variant", |i| match i {
        0 => Some("minecraft:temperate"),
        1 => Some("minecraft:warm"),
        2 => Some("minecraft:cold"),
        _ => None,
    }));
    out.push(fix(
        k(3090, 0),
        "EntityPaintingFieldsRenameFix",
        vec![on_named(R::Entity, "minecraft:painting", |v, _| {
            v.rename_field("Motive", "variant");
            v.rename_field("Facing", "facing");
            Ok(())
        })],
    ));
    out.push(fix(
        k(3093, 0),
        "EntityGoatMissingStateFix",
        vec![on_named(R::Entity, "minecraft:goat", |v, _| {
            v.set("HasLeftHorn", Value::bool(true));
            v.set("HasRightHorn", Value::bool(true));
            Ok(())
        })],
    ));
    out.push(item_tag_fix(
        k(3094, 0),
        "GoatHornIdFix",
        |id| id == "minecraft:goat_horn",
        |tag, _| {
            const INSTRUMENTS: [&str; 8] = [
                "minecraft:ponder_goat_horn",
                "minecraft:sing_goat_horn",
                "minecraft:seek_goat_horn",
                "minecraft:feel_goat_horn",
                "minecraft:admire_goat_horn",
                "minecraft:call_goat_horn",
                "minecraft:yearn_goat_horn",
                "minecraft:dream_goat_horn",
            ];
            let i = as_int_or(tag.get("SoundVariant"), 0);
            let id = INSTRUMENTS[if (0..8).contains(&i) { i as usize } else { 0 }];
            tag.remove("SoundVariant");
            tag.set("instrument", Value::str(id));
            Ok(())
        },
    ));
    out.push(item_tag_fix(
        k(3097, 0),
        "Remove filtered text from books",
        |id| id == "minecraft:writable_book" || id == "minecraft:written_book",
        |tag, cx| {
            tag.remove("filtered_title");
            tag.remove("filtered_pages");
            cx.read_input_as(tag, &crate::schema::item_stack_tag());
            Ok(())
        },
    ));
    out.push(fix(
        k(3097, 0),
        "Remove filtered text from signs",
        vec![on_named(R::BlockEntity, "minecraft:sign", |v, cx| {
            for f in ["FilteredText1", "FilteredText2", "FilteredText3", "FilteredText4"] {
                v.remove(f);
            }
            cx.reread(v, R::BlockEntity);
            Ok(())
        })],
    ));
    out.push(fix(
        k(3097, 0),
        "Rename british shorthair",
        vec![on_named(R::Entity, "minecraft:cat", |v, _| {
            if let Some(Value::String(s)) = v.get_mut("variant")
                && s == "minecraft:british"
            {
                *s = "minecraft:british_shorthair".into();
            }
            Ok(())
        })],
    ));
    out.push(criteria_rename(
        k(3097, 0),
        "Migrate cat variant advancement for british shorthair",
        "minecraft:husbandry/complete_catalogue",
        raw_renamer(&[("minecraft:british", "minecraft:british_shorthair")]),
    ));
    out.push(poi_records(k(3097, 0), "Remove unpopulated villager PoI types", |records| {
        records.retain(|r| r.get_str("type").is_some_and(|t| t != "minecraft:unemployed" && t != "minecraft:nitwit"));
    }));
    out.push(fix(
        k(3108, 0),
        "BlendingDataRemoveFromNetherEndFix",
        vec![on(R::Chunk, |v, _| {
            let overworld = v.get("__context").and_then(|c| c.get_str("dimension")) == Some("minecraft:overworld");
            if !overworld {
                v.remove("blending_data");
            }
            Ok(())
        })],
    ));
}

const CAT_VARIANTS: [&str; 11] = [
    "minecraft:tabby",
    "minecraft:black",
    "minecraft:red",
    "minecraft:siamese",
    "minecraft:british",
    "minecraft:calico",
    "minecraft:persian",
    "minecraft:ragdoll",
    "minecraft:white",
    "minecraft:jellie",
    "minecraft:all_black",
];

/// vanilla: EntityVariantFix (sets `variant` from the numeric field; the old field stays)
fn entity_variant(key: u32, name: &'static str, entity: &'static str, field: &'static str, conv: fn(i32) -> Option<&'static str>) -> Fix {
    fix(
        key,
        name,
        vec![on_named(R::Entity, entity, move |v, _| {
            if let Some(old) = v.get(field).cloned() {
                let new = match old.as_number() {
                    Some(n) => match conv(n.int_value()) {
                        Some(s) => Value::str(s),
                        None => return Err(Error::msg(format!("{entity}: no variant for {field}={}", n.int_value()))),
                    },
                    None => old,
                };
                v.set("variant", new);
            }
            Ok(())
        })],
    )
}

/// vanilla: CriteriaRenameFix
pub fn criteria_rename(key: u32, name: &'static str, advancement: &'static str, conv: Renamer) -> Fix {
    fix(
        key,
        name,
        vec![on(R::Advancements, move |v, _| {
            v.update(advancement, |a| a.update("criteria", |c| rename_keys(c, |key| conv(key))));
            Ok(())
        })],
    )
}

/// vanilla: AbstractPoiSectionFix
pub fn poi_records(key: u32, name: &'static str, f: fn(&mut Vec<Value>)) -> Fix {
    fix(
        key,
        name,
        vec![on(R::PoiChunk, move |v, _| {
            if let Some(Value::Compound(sections)) = v.get_mut("Sections") {
                for s in sections.values_mut() {
                    s.update("Records", |r| {
                        if let Some(mut l) = r.stream() {
                            f(&mut l);
                            *r = Value::List(l);
                        }
                    });
                }
            }
            Ok(())
        })],
    )
}

/// vanilla: StructureSettingsFlattenFix.fixStructures (`input` is settings.structures)
fn fix_structure_settings(input: &mut Value) {
    let mut structures = match input.get("structures") {
        Some(Value::Compound(m)) => m.clone(),
        Some(_) => return, // orElseEmptyMap on a non-map value: updateMapValues fails -> unchanged
        None => Map::new(),
    };
    for s in structures.values_mut() {
        s.set("type", Value::str("minecraft:random_spread"));
    }
    if let Some(mut stronghold) = input.get("stronghold").cloned() {
        stronghold.set("type", Value::str("minecraft:concentric_rings"));
        structures.insert("minecraft:stronghold".into(), stronghold);
    }
    *input = Value::Compound(structures);
}

struct Conversion {
    mapping: &'static [(&'static [&'static str], &'static str)],
    fallback: &'static str,
}

const fn conv(fallback: &'static str) -> Conversion {
    Conversion { mapping: &[], fallback }
}

fn conversion(key: &str) -> Option<Conversion> {
    Some(match key {
        "mineshaft" => Conversion {
            mapping: &[(&["minecraft:badlands", "minecraft:eroded_badlands", "minecraft:wooded_badlands"], "minecraft:mineshaft_mesa")],
            fallback: "minecraft:mineshaft",
        },
        "shipwreck" => Conversion {
            mapping: &[(&["minecraft:beach", "minecraft:snowy_beach"], "minecraft:shipwreck_beached")],
            fallback: "minecraft:shipwreck",
        },
        "ocean_ruin" => Conversion {
            mapping: &[(
                &["minecraft:warm_ocean", "minecraft:lukewarm_ocean", "minecraft:deep_lukewarm_ocean"],
                "minecraft:ocean_ruin_warm",
            )],
            fallback: "minecraft:ocean_ruin_cold",
        },
        "village" => Conversion {
            mapping: &[
                (&["minecraft:desert"], "minecraft:village_desert"),
                (&["minecraft:savanna"], "minecraft:village_savanna"),
                (&["minecraft:snowy_plains"], "minecraft:village_snowy"),
                (&["minecraft:taiga"], "minecraft:village_taiga"),
            ],
            fallback: "minecraft:village_plains",
        },
        "ruined_portal" => Conversion {
            mapping: &[
                (&["minecraft:desert"], "minecraft:ruined_portal_desert"),
                (
                    &[
                        "minecraft:badlands",
                        "minecraft:eroded_badlands",
                        "minecraft:wooded_badlands",
                        "minecraft:windswept_hills",
                        "minecraft:windswept_forest",
                        "minecraft:windswept_gravelly_hills",
                        "minecraft:savanna_plateau",
                        "minecraft:windswept_savanna",
                        "minecraft:stony_shore",
                        "minecraft:meadow",
                        "minecraft:frozen_peaks",
                        "minecraft:jagged_peaks",
                        "minecraft:stony_peaks",
                        "minecraft:snowy_slopes",
                    ],
                    "minecraft:ruined_portal_mountain",
                ),
                (&["minecraft:bamboo_jungle", "minecraft:jungle", "minecraft:sparse_jungle"], "minecraft:ruined_portal_jungle"),
                (
                    &[
                        "minecraft:deep_frozen_ocean",
                        "minecraft:deep_cold_ocean",
                        "minecraft:deep_ocean",
                        "minecraft:deep_lukewarm_ocean",
                        "minecraft:frozen_ocean",
                        "minecraft:ocean",
                        "minecraft:cold_ocean",
                        "minecraft:lukewarm_ocean",
                        "minecraft:warm_ocean",
                    ],
                    "minecraft:ruined_portal_ocean",
                ),
            ],
            fallback: "minecraft:ruined_portal",
        },
        "pillager_outpost" => conv("minecraft:pillager_outpost"),
        "mansion" => conv("minecraft:mansion"),
        "jungle_pyramid" => conv("minecraft:jungle_pyramid"),
        "desert_pyramid" => conv("minecraft:desert_pyramid"),
        "igloo" => conv("minecraft:igloo"),
        "swamp_hut" => conv("minecraft:swamp_hut"),
        "stronghold" => conv("minecraft:stronghold"),
        "monument" => conv("minecraft:monument"),
        "fortress" => conv("minecraft:fortress"),
        "endcity" => conv("minecraft:end_city"),
        "buried_treasure" => conv("minecraft:buried_treasure"),
        "nether_fossil" => conv("minecraft:nether_fossil"),
        "bastion_remnant" => conv("minecraft:bastion_remnant"),
        _ => return None,
    })
}

/// vanilla: StructuresBecomeConfiguredFix.findUpdatedStructureType
fn updated_structure_type(key: &str, chunk: &Value) -> Option<String> {
    let c = conversion(&key.to_lowercase())?;
    let mut result = c.fallback.to_owned();
    if !c.mapping.is_empty() {
        // guessConfiguration: most frequent mapped biome entry in the section palettes
        let mut counts: Vec<(&'static str, i32)> = Vec::new();
        if let Some(sections) = chunk.get("sections").and_then(Value::as_list) {
            for s in sections {
                let Some(pal) = s.get("biomes").and_then(|b| b.get("palette")).and_then(Value::as_list) else { continue };
                for b in pal {
                    let name = b.as_str().unwrap_or("");
                    if let Some((_, m)) = c.mapping.iter().find(|(l, _)| l.contains(&name)) {
                        match counts.iter_mut().find(|(n, _)| n == m) {
                            Some(e) => e.1 += 1,
                            None => counts.push((m, 1)),
                        }
                    }
                }
            }
        }
        let mut best: Option<(&str, i32)> = None;
        for (n, c) in counts {
            if best.is_none_or(|(_, bc)| c > bc) {
                best = Some((n, c));
            }
        }
        if let Some((n, _)) = best {
            result = n.to_owned();
        }
    }
    Some(result)
}

fn structures_become_configured(chunk: &mut Value) {
    let snapshot = chunk.clone();
    let Some(structures) = chunk.get_mut("structures") else { return };
    structures.update("starts", |starts| {
        let mut out = Map::new();
        if let Some(m) = starts.as_map() {
            for (key, start) in java_hash_order(m) {
                if as_string_or(start.get("id"), "INVALID") == "INVALID" {
                    continue;
                }
                if let Some(new_key) = updated_structure_type(key, &snapshot) {
                    out.entry(new_key.clone()).or_insert_with(|| {
                        let mut s = start.clone();
                        s.set("id", Value::str(new_key));
                        s
                    });
                }
            }
        }
        *starts = Value::Compound(out);
    });
    structures.update("References", |refs| {
        let mut out = Map::new();
        if let Some(m) = refs.as_map() {
            for (key, list) in java_hash_order(m) {
                let longs: Vec<i64> = list.stream().unwrap_or_default().iter().filter_map(Value::as_long).collect();
                if longs.is_empty() {
                    continue;
                }
                if let Some(new_key) = updated_structure_type(key, &snapshot) {
                    match out.get_mut(&new_key) {
                        None => {
                            out.insert(new_key, list.clone());
                        }
                        Some(old) => {
                            let mut all: Vec<i64> = old.stream().unwrap_or_default().iter().filter_map(Value::as_long).collect();
                            all.extend(longs);
                            *old = Value::LongArray(all);
                        }
                    }
                }
            }
        }
        *refs = Value::Compound(out);
    });
}

/// Entries of a compound in Java `HashMap<String, _>` iteration order (`CompoundTag` is backed by
/// a HashMap; order only matters where vanilla keeps "the first" of colliding keys).
pub fn java_hash_order(m: &Map) -> Vec<(&String, &Value)> {
    let n = m.len();
    let mut cap = 16usize;
    while (n as f64) > cap as f64 * 0.75 {
        cap *= 2;
    }
    let mut e: Vec<(usize, usize, &String, &Value)> = m
        .iter()
        .enumerate()
        .map(|(i, (k, v))| {
            let h = java_string_hash(k);
            let h = h ^ (h >> 16);
            ((h as usize) & (cap - 1), i, k, v)
        })
        .collect();
    e.sort_by_key(|(b, i, _, _)| (*b, *i));
    e.into_iter().map(|(_, _, k, v)| (k, v)).collect()
}

pub fn java_string_hash(s: &str) -> u32 {
    let mut h: u32 = 0;
    for u in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as u32);
    }
    h
}
