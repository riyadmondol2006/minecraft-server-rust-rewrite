//! Fixes 3202 - 3833 (1.19.3 - 1.20.6).

use super::util::*;
use crate::engine::Fix;
use crate::ident::ensure_namespaced;
use crate::map;
use crate::text::empty_component;
use crate::types::TypeRef as R;
use crate::value::{Map, Value};

const POTION_ITEMS: [&str; 4] = ["minecraft:potion", "minecraft:splash_potion", "minecraft:lingering_potion", "minecraft:tipped_arrow"];

pub fn fixes(out: &mut Vec<Fix>) {
    out.push(add_choices(k(3202, 0), "Added Hanging Sign", R::BlockEntity));
    out.push(add_choices(k(3203, 0), "Added Camel", R::Entity));
    out.push(add_choices(k(3204, 0), "Added Chiseled Bookshelf", R::BlockEntity));
    out.push(fix(
        k(3209, 0),
        "ItemInstanceSpawnEggFix",
        vec![on(R::ItemStack, |v, cx| {
            // vanilla: ItemStackSpawnEggFix (pig_spawn_egg only)
            if v.get_str("id") != Some("minecraft:pig_spawn_egg") {
                return Ok(());
            }
            let entity = v.get("tag").and_then(|t| t.get("EntityTag"));
            let typed_entity = entity.filter(|e| crate::engine::decodes(e, &crate::types::T::Ref(R::EntityTree), cx.input));
            if let Some(eid) = typed_entity.and_then(crate::engine::choice_key) {
                let egg = SPAWN_EGGS.iter().find(|(e, _)| *e == eid).map(|(_, i)| *i).unwrap_or("minecraft:pig_spawn_egg");
                v.set("id", Value::str(egg));
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(3322, 0),
        "EffectDurationFix",
        vec![
            on(R::Entity, |v, _| {
                effect_duration_entity(v);
                Ok(())
            }),
            on(R::Player, |v, _| {
                effect_duration_entity(v);
                Ok(())
            }),
            on(R::ItemStack, |v, _| {
                if v.get_str("id").is_some_and(|id| POTION_ITEMS.contains(&id))
                    && let Some(tag) = v.get_mut("tag")
                {
                    tag.update("CustomPotionEffects", fix_effect_list);
                }
                Ok(())
            }),
        ],
    ));
    out.push(add_choices(k(3325, 0), "Added displays", R::Entity));
    out.push(add_choices(k(3326, 0), "Added Sniffer", R::Entity));
    out.push(add_choices(k(3327, 0), "Archaeology", R::BlockEntity));
    out.push(add_choices(k(3328, 0), "Added interaction", R::Entity));
    let mut f = rename_choice(
        k(3438, 0),
        "Rename Suspicious Sand to Brushable Block",
        R::BlockEntity,
        renamer1("minecraft:suspicious_sand", "minecraft:brushable_block"),
    );
    f.changes_type = true;
    out.push(f);
    out.push(fix(
        k(3438, 0),
        "EntityBrushableBlockFieldsRenameFix",
        vec![on_named(R::BlockEntity, "minecraft:brushable_block", |v, _| {
            v.rename_field("loot_table", "LootTable");
            v.rename_field("loot_table_seed", "LootTableSeed");
            Ok(())
        })],
    ));
    out.push(rename_type(
        k(3438, 0),
        "Pottery shard renaming",
        R::ItemName,
        renamer(&[
            ("minecraft:pottery_shard_archer", "minecraft:archer_pottery_shard"),
            ("minecraft:pottery_shard_prize", "minecraft:prize_pottery_shard"),
            ("minecraft:pottery_shard_arms_up", "minecraft:arms_up_pottery_shard"),
            ("minecraft:pottery_shard_skull", "minecraft:skull_pottery_shard"),
        ]),
    ));
    out.push(add_choices(k(3438, 0), "Added calibrated sculk sensor", R::BlockEntity));
    out.push(sign_double_sided(k(3439, 0), "Updated sign text format for Signs", "minecraft:sign"));
    out.push(sign_double_sided(k(3439, 1), "Updated sign text format for Hanging Signs", "minecraft:hanging_sign"));
    out.push(rename_type(
        k(3440, 0),
        "Replace experimental 1.20 overworld",
        R::MultiNoiseBiomeSourceParameterList,
        renamer1("minecraft:overworld_update_1_20", "minecraft:overworld"),
    ));
    out.push(feature_flag_remove(k(3440, 0), "Remove 1.20 feature toggle", &["minecraft:update_1_20"]));
    out.push(rename_type(
        k(3447, 0),
        "Pottery shard item renaming to Pottery sherd",
        R::ItemName,
        std::sync::Arc::new(|id: &str| {
            const SHARDS: [&str; 20] = [
                "minecraft:angler_pottery_shard",
                "minecraft:archer_pottery_shard",
                "minecraft:arms_up_pottery_shard",
                "minecraft:blade_pottery_shard",
                "minecraft:brewer_pottery_shard",
                "minecraft:burn_pottery_shard",
                "minecraft:danger_pottery_shard",
                "minecraft:explorer_pottery_shard",
                "minecraft:friend_pottery_shard",
                "minecraft:heart_pottery_shard",
                "minecraft:heartbreak_pottery_shard",
                "minecraft:howl_pottery_shard",
                "minecraft:miner_pottery_shard",
                "minecraft:mourner_pottery_shard",
                "minecraft:plenty_pottery_shard",
                "minecraft:prize_pottery_shard",
                "minecraft:sheaf_pottery_shard",
                "minecraft:shelter_pottery_shard",
                "minecraft:skull_pottery_shard",
                "minecraft:snort_pottery_shard",
            ];
            let ns = ensure_namespaced(id);
            if SHARDS.contains(&ns.as_str()) { ns.replace("_pottery_shard", "_pottery_sherd") } else { id.to_owned() }
        }),
    ));
    out.push(fix_t(k(3448, 0), "DecoratedPotFieldRenameFix", vec![type_change(R::BlockEntity)]));
    out.push(fix(
        k(3450, 0),
        "Remove liquid_carvers and heightmap chunk statuses",
        vec![on(R::Chunk, |v, _| {
            let remap = |s: &mut Value| {
                if let Some(st) = s.as_str() {
                    let ns = ensure_namespaced(st);
                    let n = match ns.as_str() {
                        "minecraft:liquid_carvers" => "minecraft:carvers".to_owned(),
                        "minecraft:heightmaps" => "minecraft:spawn".to_owned(),
                        _ => ns,
                    };
                    *s = Value::String(n);
                }
            };
            v.update("Status", remap);
            v.update("below_zero_retrogen", |b| b.update("target_status", remap));
            Ok(())
        })],
    ));
    out.push(chunk_delete_light(k(3451, 0)));
    out.push(fix(
        k(3459, 0),
        "LegacyDragonFightFix",
        vec![on(R::Level, |v, _| {
            if v.get("DragonFight").is_some() {
                return Ok(());
            }
            let mut legacy = v
                .get("DimensionData")
                .and_then(|d| d.get("1"))
                .and_then(|d| d.get("DragonFight"))
                .cloned()
                .unwrap_or_else(Value::empty_map);
            legacy.update("ExitPortalLocation", fix_block_pos);
            v.set("DragonFight", legacy);
            Ok(())
        })],
    ));
    out.push(drop_invalid_sign_data(k(3564, 0), "minecraft:sign"));
    out.push(drop_invalid_sign_data(k(3564, 1), "minecraft:hanging_sign"));
    out.push(fix(
        k(3565, 0),
        "RandomSequenceSettingsFix",
        vec![on(R::SavedDataRandomSequences, |v, _| {
            v.update("data", |d| {
                let old = d.clone();
                *d = map! { "sequences" => old };
            });
            Ok(())
        })],
    ));
    out.push(fix(
        k(3566, 0),
        "Scoreboard DisplaySlot rename",
        vec![on(R::SavedDataScoreboard, |v, _| {
            v.update("data", |d| {
                d.update("DisplaySlots", |slots| rename_keys(slots, |k| display_slot(k).map(str::to_owned).unwrap_or_else(|| k.to_owned())))
            });
            Ok(())
        })],
    ));
    out.push(super::effects::mob_effect_id_fix(k(3568, 0)));
    out.push(add_choices(k(3682, 0), "Added Crafter", R::BlockEntity));
    out.push(fix_t(
        k(3683, 0),
        "PrimedTnt BlockState fixer",
        vec![on_named(R::Entity, "minecraft:tnt", |v, cx| {
            v.set("block_state", map! { "Name" => "minecraft:tnt" });
            if let Some(f) = v.get("Fuse").cloned() {
                v.set("fuse", f);
            }
            cx.reread(v, R::Entity);
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(3685, 0),
        "Fix AbstractArrow item type",
        vec![
            on_named(R::Entity, "minecraft:arrow", |v, cx| {
                let ty = if as_string_or(v.get("Potion"), "minecraft:empty") == "minecraft:empty" {
                    "minecraft:arrow"
                } else {
                    "minecraft:tipped_arrow"
                };
                v.set("item", map! { "id" => ty, "Count" => Value::Int(1) });
                cx.reread(v, R::Entity);
                Ok(())
            }),
            on_named(R::Entity, "minecraft:spectral_arrow", |v, cx| {
                v.set("item", map! { "id" => "minecraft:spectral_arrow", "Count" => Value::Int(1) });
                cx.reread(v, R::Entity);
                Ok(())
            }),
        ],
    ));
    out.push(add_choices(k(3689, 0), "Added Breeze", R::Entity));
    out.push(add_choices(k(3689, 0), "Added Trial Spawner", R::BlockEntity));
    let grass = renamer1("minecraft:grass", "minecraft:short_grass");
    out.push(legacy_block_rename(k(3692, 0), "Rename grass block to short_grass", grass.clone()));
    out.push(rename_type(k(3692, 0), "Rename grass item to short_grass", R::ItemName, grass));
    out.push(add_choices(k(3799, 0), "Added Armadillo", R::Entity));
    out.push(rename_type(
        k(3800, 0),
        "Rename scute item to turtle_scute",
        R::ItemName,
        renamer1("minecraft:scute", "minecraft:turtle_scute"),
    ));
    out.push(fix(
        k(3803, 0),
        "Rename sweeping enchant to sweeping_edge",
        vec![on(R::ItemStack, |v, _| {
            // vanilla: RenameEnchantmentsFix
            if let Some(tag) = v.get_mut("tag") {
                for field in ["Enchantments", "StoredEnchantments"] {
                    tag.update(field, |l| {
                        if let Some(mut els) = l.stream() {
                            for e in &mut els {
                                e.update("id", |id| {
                                    if let Some(s) = id.as_str()
                                        && ensure_namespaced(s) == "minecraft:sweeping"
                                    {
                                        *id = Value::str("minecraft:sweeping_edge");
                                    }
                                });
                            }
                            *l = Value::List(els);
                        }
                    });
                }
            }
            Ok(())
        })],
    ));
    out.push(add_choices(k(3807, 0), "Added Vault", R::BlockEntity));
    out.push(fix(
        k(3807, 1),
        "MapBannerBlockPosFormatFix",
        vec![on(R::SavedDataMapData, |v, _| {
            if let Some(data) = v.get_mut("data")
                && let Some(Value::List(banners)) = data.get_mut("banners")
            {
                for b in banners {
                    b.update("Pos", fix_block_pos);
                }
            }
            Ok(())
        })],
    ));
    out.push(horse_body_armor(k(3808, 0), "minecraft:horse", "ArmorItem", true));
    out.push(horse_body_armor(k(3808, 1), "minecraft:llama", "DecorItem", false));
    out.push(horse_body_armor(k(3808, 2), "minecraft:trader_llama", "DecorItem", false));
    out.push(fix(
        k(3809, 0),
        "Fix non-zero indexing in chest horse types",
        ["minecraft:llama", "minecraft:trader_llama", "minecraft:mule", "minecraft:donkey"]
            .into_iter()
            .map(|id| {
                on_named(R::Entity, id, |v, cx| {
                    let items_t = crate::types::list(crate::types::r(R::ItemStack));
                    if let Some(items) = v.get_mut("Items")
                        && crate::engine::decodes(items, &items_t, cx.input)
                        && let Value::List(l) = items
                    {
                        for it in l {
                            it.update("Slot", |s| *s = Value::Byte((as_int_or(Some(s), 2) - 2) as i8));
                        }
                    }
                    Ok(())
                })
            })
            .collect(),
    ));
    out.push(fix(
        k(3812, 0),
        "FixWolfHealth",
        vec![on_named(R::Entity, "minecraft:wolf", |v, _| {
            let mut adjusted = false;
            v.update("Attributes", |attrs| {
                let mut l = attrs.stream().unwrap_or_default();
                for a in &mut l {
                    if ensure_namespaced(a.get_str("Name").unwrap_or("")) == "minecraft:generic.max_health" {
                        a.update("Base", |b| {
                            if b.as_double().unwrap_or(0.0) == 20.0 {
                                adjusted = true;
                                *b = Value::Double(40.0);
                            }
                        });
                    }
                }
                *attrs = Value::List(l);
            });
            if adjusted {
                v.update("Health", |h| *h = Value::Float(h.as_float().unwrap_or(0.0) * 2.0));
            }
            Ok(())
        })],
    ));
    out.push(super::blockpos::block_pos_format_and_renames(k(3813, 0)));
    out.push(fix(
        k(3814, 0),
        "Rename jump strength attribute",
        attributes_rename_legacy(renamer1("minecraft:horse.jump_strength", "minecraft:generic.jump_strength")),
    ));
    out.push(add_choices(k(3816, 0), "Added Bogged", R::Entity));
    out.push(fix_t(
        k(3818, 0),
        "BeehiveFieldRenameFix",
        vec![on_named(R::BlockEntity, "minecraft:beehive", |v, cx| {
            // the typed Bees list is re-keyed by a type cast; an undecodable list is dropped
            let bee_t = crate::types::ofields(vec![("EntityData", crate::types::r(R::EntityTree))]);
            let bees_t = crate::types::list(bee_t);
            let bees = v.remove("Bees");
            if let Some(mut bees) = bees
                && crate::engine::decodes(&bees, &bees_t, cx.input)
            {
                if let Value::List(l) = &mut bees {
                    for b in l {
                        let ed = b.remove("EntityData");
                        if let Some(ed) = ed
                            && crate::engine::decodes(&ed, &crate::types::T::Ref(R::EntityTree), cx.input)
                        {
                            b.set("entity_data", ed);
                        }
                        b.rename_field("TicksInHive", "ticks_in_hive");
                        b.rename_field("MinOccupationTicks", "min_ticks_in_hive");
                    }
                }
                v.set("bees", bees);
            }
            Ok(())
        })],
    ));
    // 3818 EmptyItemInHotbarFix: client-only HOTBAR data, not upgraded by this crate
    out.push(fix(
        k(3818, 1),
        "BannerPatternFormatFix",
        vec![on_named(R::BlockEntity, "minecraft:banner", |v, _| {
            if let Some(p) = v.remove("Patterns") {
                let layers: Vec<Value> = p.stream().unwrap_or_default().into_iter().map(banner_layer).collect();
                v.set("patterns", Value::List(layers));
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(3818, 2),
        "TippedArrowPotionToItemFix",
        vec![on_named(R::Entity, "minecraft:arrow", |v, cx| {
            let potion = v.get("Potion").cloned();
            let effects = v.get("custom_potion_effects").cloned();
            let color = v.get("Color").cloned();
            if potion.is_none() && effects.is_none() && color.is_none() {
                return Ok(());
            }
            v.remove("Potion");
            v.remove("custom_potion_effects");
            v.remove("Color");
            v.update("item", |item| {
                let mut tag = item.get("tag").cloned().unwrap_or_else(Value::empty_map);
                if let Some(p) = potion {
                    tag.set("Potion", p);
                }
                if let Some(e) = effects {
                    tag.set("custom_potion_effects", e);
                }
                if let Some(c) = color {
                    tag.set("CustomPotionColor", c);
                }
                item.set("tag", tag);
            });
            cx.reread_input(v, R::Entity);
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(3818, 3),
        "Inject data component types",
        vec![on(R::DataComponents, |v, cx| {
            cx.reread(v, R::DataComponents);
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(3818, 4),
        "ParticleUnflatteningFix",
        vec![on(R::Particle, |v, cx| {
            super::particles::unflatten(v);
            cx.reread(v, R::Particle);
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(3818, 5),
        "ItemStack componentization",
        vec![on(R::ItemStack, |v, cx| {
            super::components::componentize(v)?;
            cx.reread(v, R::ItemStack);
            Ok(())
        })],
    ));
    out.push(fix(
        k(3818, 6),
        "AreaEffectCloudPotionFix",
        vec![on_named(R::Entity, "minecraft:area_effect_cloud", |v, _| {
            let color = v.remove("Color");
            let effects = v.remove("effects");
            let potion = v.remove("Potion");
            if color.is_none() && effects.is_none() && potion.is_none() {
                return Ok(());
            }
            let mut pc = Map::new();
            if let Some(c) = color {
                pc.insert("custom_color".into(), c);
            }
            if let Some(e) = effects {
                pc.insert("custom_effects".into(), e);
            }
            if let Some(p) = potion {
                pc.insert("potion".into(), p);
            }
            v.set("potion_contents", Value::Compound(pc));
            Ok(())
        })],
    ));
    out.push(fix(
        k(3820, 0),
        "PlayerHeadBlockProfileFix",
        vec![on_named(R::BlockEntity, "minecraft:skull", |v, _| {
            let owner = v.get("SkullOwner").cloned().or_else(|| v.get("ExtraType").cloned());
            if let Some(o) = owner {
                v.remove("SkullOwner");
                v.remove("ExtraType");
                v.set("profile", super::components::fix_profile(&o));
            }
            Ok(())
        })],
    ));
    out.push(component_remainder(
        k(3820, 0),
        "LodestoneCompassComponentFix",
        "minecraft:lodestone_target",
        "minecraft:lodestone_tracker",
        |mut c| {
            let pos = c.remove("pos");
            let dim = c.remove("dimension");
            if let (Some(p), Some(d)) = (pos, dim) {
                c.set("target", map! { "pos" => p, "dimension" => d });
            }
            Some(c)
        },
    ));
    out.push(fix(
        k(3825, 0),
        "ItemStack custom_name to item_name component fix",
        vec![on(R::ItemStack, |v, _| {
            let id = v.get_str("id").map(str::to_owned);
            let pred: fn(&str) -> bool = match id.as_deref() {
                Some("minecraft:white_banner") => |k| k == "block.minecraft.ominous_banner",
                Some("minecraft:filled_map") => |k| MAP_NAMES.contains(&k),
                _ => return Ok(()),
            };
            if let Some(c) = v.get_mut("components") {
                let key = c.get_str("minecraft:custom_name").and_then(crate::text::extract_translation_string);
                if key.is_some_and(|k| pred(&k)) {
                    c.rename_field("minecraft:custom_name", "minecraft:item_name");
                }
            }
            Ok(())
        })],
    ));
    out.push(fix(
        k(3825, 0),
        "Banner entity custom_name to item_name component fix",
        vec![on_named(R::BlockEntity, "minecraft:banner", |v, _| {
            let name = v.get_str("CustomName").map(str::to_owned);
            if let Some(n) = name
                && crate::text::extract_translation_string(&n).as_deref() == Some("block.minecraft.ominous_banner")
            {
                v.set("components", map! { "minecraft:item_name" => n, "minecraft:hide_additional_tooltip" => Value::empty_map() });
                v.remove("CustomName");
            }
            Ok(())
        })],
    ));
    out.push(fix_t(
        k(3825, 0),
        "Trial Spawner config tag fixer",
        vec![on_named(R::BlockEntity, "minecraft:trial_spawner", |v, cx| {
            const KEYS: [&str; 9] = [
                "spawn_range",
                "total_mobs",
                "simultaneous_mobs",
                "total_mobs_added_per_player",
                "simultaneous_mobs_added_per_player",
                "ticks_between_spawn",
                "spawn_potentials",
                "loot_tables_to_eject",
                "items_to_drop_when_ominous",
            ];
            let mut cfg = Map::new();
            for key in KEYS {
                if let Some(x) = v.remove(key) {
                    cfg.insert(key.into(), x);
                }
            }
            if !cfg.is_empty() {
                v.set("normal_config", Value::Compound(cfg));
            }
            cx.reread(v, R::BlockEntity);
            Ok(())
        })],
    ));
    out.push(add_choices(k(3825, 0), "Added Ominous Item Spawner", R::Entity));
    out.push(fix(
        k(3828, 0),
        "EmptyItemInVillagerTradeFix",
        vec![on(R::VillagerTrade, |v, cx| {
            let buy_b = v.get("buyB").cloned().unwrap_or_else(Value::empty_map);
            let id = ensure_namespaced(buy_b.get_str("id").unwrap_or("minecraft:air"));
            let count = as_int_or(buy_b.get("count"), 0);
            if id == "minecraft:air" || count == 0 {
                v.remove("buyB");
            }
            cx.reread_input(v, R::VillagerTrade);
            Ok(())
        })],
    ));
    out.push(fix(
        k(3833, 0),
        "RemoveEmptyItemInSuspiciousBlockFix",
        vec![on_named(R::BlockEntity, "minecraft:brushable_block", |v, cx| {
            if let Some(item) = v.get("item") {
                let id = ensure_namespaced(item.get_str("id").unwrap_or("minecraft:air"));
                let count = as_int_or(item.get("count"), 0);
                if id == "minecraft:air" || count == 0 {
                    v.remove("item");
                }
            }
            cx.reread(v, R::BlockEntity);
            Ok(())
        })],
    ));
}

const MAP_NAMES: [&str; 11] = [
    "filled_map.buried_treasure",
    "filled_map.explorer_jungle",
    "filled_map.explorer_swamp",
    "filled_map.mansion",
    "filled_map.monument",
    "filled_map.trial_chambers",
    "filled_map.village_desert",
    "filled_map.village_plains",
    "filled_map.village_savanna",
    "filled_map.village_snowy",
    "filled_map.village_taiga",
];

const SPAWN_EGGS: &[(&str, &str)] = &[
    ("minecraft:bat", "minecraft:bat_spawn_egg"),
    ("minecraft:blaze", "minecraft:blaze_spawn_egg"),
    ("minecraft:cave_spider", "minecraft:cave_spider_spawn_egg"),
    ("minecraft:chicken", "minecraft:chicken_spawn_egg"),
    ("minecraft:cow", "minecraft:cow_spawn_egg"),
    ("minecraft:creeper", "minecraft:creeper_spawn_egg"),
    ("minecraft:donkey", "minecraft:donkey_spawn_egg"),
    ("minecraft:elder_guardian", "minecraft:elder_guardian_spawn_egg"),
    ("minecraft:ender_dragon", "minecraft:ender_dragon_spawn_egg"),
    ("minecraft:enderman", "minecraft:enderman_spawn_egg"),
    ("minecraft:endermite", "minecraft:endermite_spawn_egg"),
    ("minecraft:evocation_illager", "minecraft:evocation_illager_spawn_egg"),
    ("minecraft:ghast", "minecraft:ghast_spawn_egg"),
    ("minecraft:guardian", "minecraft:guardian_spawn_egg"),
    ("minecraft:horse", "minecraft:horse_spawn_egg"),
    ("minecraft:husk", "minecraft:husk_spawn_egg"),
    ("minecraft:iron_golem", "minecraft:iron_golem_spawn_egg"),
    ("minecraft:llama", "minecraft:llama_spawn_egg"),
    ("minecraft:magma_cube", "minecraft:magma_cube_spawn_egg"),
    ("minecraft:mooshroom", "minecraft:mooshroom_spawn_egg"),
    ("minecraft:mule", "minecraft:mule_spawn_egg"),
    ("minecraft:ocelot", "minecraft:ocelot_spawn_egg"),
    ("minecraft:pufferfish", "minecraft:pufferfish_spawn_egg"),
    ("minecraft:parrot", "minecraft:parrot_spawn_egg"),
    ("minecraft:pig", "minecraft:pig_spawn_egg"),
    ("minecraft:polar_bear", "minecraft:polar_bear_spawn_egg"),
    ("minecraft:rabbit", "minecraft:rabbit_spawn_egg"),
    ("minecraft:sheep", "minecraft:sheep_spawn_egg"),
    ("minecraft:shulker", "minecraft:shulker_spawn_egg"),
    ("minecraft:silverfish", "minecraft:silverfish_spawn_egg"),
    ("minecraft:skeleton", "minecraft:skeleton_spawn_egg"),
    ("minecraft:skeleton_horse", "minecraft:skeleton_horse_spawn_egg"),
    ("minecraft:slime", "minecraft:slime_spawn_egg"),
    ("minecraft:snow_golem", "minecraft:snow_golem_spawn_egg"),
    ("minecraft:spider", "minecraft:spider_spawn_egg"),
    ("minecraft:squid", "minecraft:squid_spawn_egg"),
    ("minecraft:stray", "minecraft:stray_spawn_egg"),
    ("minecraft:turtle", "minecraft:turtle_spawn_egg"),
    ("minecraft:vex", "minecraft:vex_spawn_egg"),
    ("minecraft:villager", "minecraft:villager_spawn_egg"),
    ("minecraft:vindication_illager", "minecraft:vindication_illager_spawn_egg"),
    ("minecraft:witch", "minecraft:witch_spawn_egg"),
    ("minecraft:wither", "minecraft:wither_spawn_egg"),
    ("minecraft:wither_skeleton", "minecraft:wither_skeleton_spawn_egg"),
    ("minecraft:wolf", "minecraft:wolf_spawn_egg"),
    ("minecraft:zombie", "minecraft:zombie_spawn_egg"),
    ("minecraft:zombie_horse", "minecraft:zombie_horse_spawn_egg"),
    ("minecraft:zombie_pigman", "minecraft:zombie_pigman_spawn_egg"),
    ("minecraft:zombie_villager", "minecraft:zombie_villager_spawn_egg"),
];

fn display_slot(k: &str) -> Option<&'static str> {
    Some(match k {
        "slot_0" => "list",
        "slot_1" => "sidebar",
        "slot_2" => "below_name",
        "slot_3" => "sidebar.team.black",
        "slot_4" => "sidebar.team.dark_blue",
        "slot_5" => "sidebar.team.dark_green",
        "slot_6" => "sidebar.team.dark_aqua",
        "slot_7" => "sidebar.team.dark_red",
        "slot_8" => "sidebar.team.dark_purple",
        "slot_9" => "sidebar.team.gold",
        "slot_10" => "sidebar.team.gray",
        "slot_11" => "sidebar.team.dark_gray",
        "slot_12" => "sidebar.team.blue",
        "slot_13" => "sidebar.team.green",
        "slot_14" => "sidebar.team.aqua",
        "slot_15" => "sidebar.team.red",
        "slot_16" => "sidebar.team.light_purple",
        "slot_17" => "sidebar.team.yellow",
        "slot_18" => "sidebar.team.white",
        _ => return None,
    })
}

/// vanilla: EffectDurationFix.fixEffect over a list (`createList(asStream())`)
fn fix_effect_list(l: &mut Value) {
    let mut els = l.stream().unwrap_or_default();
    for e in &mut els {
        let duration = as_int_or(e.get("Duration"), -1);
        e.update("FactorCalculationData", |fd| {
            let ts = as_int_or(fd.get("effect_changed_timestamp"), -1);
            fd.remove("effect_changed_timestamp");
            fd.set("ticks_active", Value::Int(ts.wrapping_sub(duration)));
        });
    }
    *l = Value::List(els);
}

fn effect_duration_entity(v: &mut Value) {
    v.update("Effects", fix_effect_list);
    v.update("ActiveEffects", fix_effect_list);
    v.update("CustomPotionEffects", fix_effect_list);
}

/// vanilla: BlockEntitySignDoubleSidedEditableTextFix
fn sign_double_sided(key: u32, name: &'static str, id: &'static str) -> Fix {
    fix_t(
        key,
        name,
        vec![on_named(R::BlockEntity, id, |v, cx| {
            let lines =
                |prefix: &str, v: &Value| -> Vec<Option<Value>> { (1..=4).map(|i| v.get(&format!("{prefix}{i}")).cloned()).collect() };
            let text = lines("Text", v);
            let filtered = lines("FilteredText", v);
            let messages: Vec<Value> = text.iter().map(|l| l.clone().unwrap_or_else(empty_component)).collect();
            let mut front = map! {
                "messages" => Value::List(messages.clone()),
                "color" => v.get("Color").cloned().unwrap_or_else(|| Value::str("black")),
                "has_glowing_text" => v.get("GlowingText").cloned().unwrap_or(Value::bool(false)),
            };
            if filtered.iter().any(Option::is_some) {
                let fm: Vec<Value> = filtered.iter().enumerate().map(|(i, l)| l.clone().unwrap_or_else(|| messages[i].clone())).collect();
                front.set("filtered_messages", Value::List(fm));
            }
            let empty = empty_component();
            let back = map! {
                "messages" => Value::List(vec![empty.clone(), empty.clone(), empty.clone(), empty]),
                "color" => "black",
                "has_glowing_text" => Value::bool(false),
            };
            v.set("front_text", front);
            v.set("back_text", back);
            v.set("is_waxed", Value::bool(false));
            v.set("_filtered_correct", Value::bool(true));
            for f in SIGN_FIELDS_TO_DROP {
                v.remove(f);
            }
            cx.reread(v, R::BlockEntity);
            Ok(())
        })],
    )
}

const SIGN_FIELDS_TO_DROP: [&str; 10] =
    ["Text1", "Text2", "Text3", "Text4", "FilteredText1", "FilteredText2", "FilteredText3", "FilteredText4", "Color", "GlowingText"];

/// vanilla: DropInvalidSignDataFix
fn drop_invalid_sign_data(key: u32, id: &'static str) -> Fix {
    fix(
        key,
        "DropInvalidSignDataFix",
        vec![on_named(R::BlockEntity, id, |v, cx| {
            if as_bool_or(v.get("_filtered_correct"), false) {
                v.remove("_filtered_correct");
                return Ok(());
            }
            let fix_text = |t: &mut Value| {
                let Some(filtered) = t.get("filtered_messages").and_then(Value::stream) else { return };
                let empty = empty_component();
                let msgs = t.get("messages").and_then(Value::stream).unwrap_or_default();
                let new: Vec<Value> = filtered
                    .iter()
                    .enumerate()
                    .map(|(i, l)| if l.same(&empty) { msgs.get(i).cloned().unwrap_or_else(|| empty.clone()) } else { l.clone() })
                    .collect();
                let equal = new.len() == msgs.len() && new.iter().zip(&msgs).all(|(a, b)| a.same(b));
                if equal {
                    t.remove("filtered_messages");
                } else {
                    t.set("filtered_messages", Value::List(new));
                }
            };
            v.update("front_text", fix_text);
            v.update("back_text", fix_text);
            for f in SIGN_FIELDS_TO_DROP {
                v.remove(f);
            }
            cx.reread_input(v, R::BlockEntity);
            Ok(())
        })],
    )
}

/// vanilla: FeatureFlagRemoveFix (on LIGHTWEIGHT_LEVEL)
pub fn feature_flag_remove(key: u32, name: &'static str, flags: &'static [&'static str]) -> Fix {
    fix(
        key,
        name,
        vec![on(R::LightweightLevel, move |v, _| {
            let mut inactive = v.get("removed_features").and_then(Value::stream).unwrap_or_default();
            let mut changed = false;
            v.update("enabled_features", |f| {
                if let Some(l) = f.stream() {
                    let mut keep = Vec::new();
                    for feat in l {
                        match feat.as_str() {
                            Some(s) if flags.contains(&s) => {
                                inactive.push(Value::str(s));
                                changed = true;
                            }
                            _ => keep.push(feat),
                        }
                    }
                    *f = Value::List(keep);
                }
            });
            let _ = changed;
            if !inactive.is_empty() {
                v.set("removed_features", Value::List(inactive));
            }
            Ok(())
        })],
    )
}

/// vanilla: ChunkDeleteLightFix
pub fn chunk_delete_light(key: u32) -> Fix {
    fix(
        key,
        "ChunkDeleteLightFix",
        vec![on(R::Chunk, |v, _| {
            v.remove("isLightOn");
            if let Some(Value::List(sections)) = v.get_mut("sections") {
                for s in sections {
                    s.remove("BlockLight");
                    s.remove("SkyLight");
                }
            }
            Ok(())
        })],
    )
}

/// vanilla: HorseBodyArmorItemFix
fn horse_body_armor(key: u32, entity: &'static str, prev: &'static str, clear_armor_items: bool) -> Fix {
    fix_t(
        key,
        "Horse armor fix",
        vec![on_named(R::Entity, entity, move |v, cx| {
            if let Some(armor) = v.remove(prev) {
                if clear_armor_items {
                    v.update("ArmorItems", |a| {
                        let mut l = a.stream().unwrap_or_default();
                        if let Some(e) = l.get_mut(2) {
                            *e = Value::empty_map();
                        }
                        *a = Value::List(l);
                    });
                    v.update("ArmorDropChances", |a| {
                        let mut l = a.stream().unwrap_or_default();
                        if let Some(e) = l.get_mut(2) {
                            *e = Value::Float(0.085);
                        }
                        *a = Value::List(l);
                    });
                }
                v.set("body_armor_item", armor);
                v.set("body_armor_drop_chance", Value::Float(2.0));
            }
            cx.reread(v, R::Entity);
            Ok(())
        })],
    )
}

/// vanilla: AttributesRenameLegacy
fn attributes_rename_legacy(r: Renamer) -> Vec<crate::engine::Rule> {
    let fix_name = |n: &mut Value, r: &Renamer| {
        if let Some(s) = n.as_str() {
            *n = Value::String(r(s));
        }
    };
    let r1 = r.clone();
    let r2 = r.clone();
    let r3 = r;
    vec![
        on(R::ItemStack, move |v, _| {
            if let Some(tag) = v.get_mut("tag") {
                tag.update("AttributeModifiers", |m| {
                    if let Some(mut l) = m.stream() {
                        for e in &mut l {
                            e.update("AttributeName", |n| fix_name(n, &r1));
                        }
                        *m = Value::List(l);
                    }
                });
            }
            Ok(())
        }),
        on(R::Entity, move |v, _| {
            legacy_entity_attrs(v, &r2, fix_name);
            Ok(())
        }),
        on(R::Player, move |v, _| {
            legacy_entity_attrs(v, &r3, fix_name);
            Ok(())
        }),
    ]
}

fn legacy_entity_attrs(v: &mut Value, r: &Renamer, f: impl Fn(&mut Value, &Renamer)) {
    v.update("Attributes", |a| {
        if let Some(mut l) = a.stream() {
            for e in &mut l {
                e.update("Name", |n| f(n, r));
            }
            *a = Value::List(l);
        }
    });
}

fn banner_layer(mut d: Value) -> Value {
    if let Some(p) = d.remove("Pattern") {
        let np = match p.as_str() {
            Some(s) => Value::str(banner_pattern(s).unwrap_or(s)),
            None => p,
        };
        d.set("pattern", np);
    }
    let color = dye_color_name(as_int_or(d.get("Color"), 0));
    d.set("color", Value::str(color));
    d.remove("Color");
    d
}

pub fn banner_pattern(s: &str) -> Option<&'static str> {
    Some(match s {
        "b" => "minecraft:base",
        "bl" => "minecraft:square_bottom_left",
        "br" => "minecraft:square_bottom_right",
        "tl" => "minecraft:square_top_left",
        "tr" => "minecraft:square_top_right",
        "bs" => "minecraft:stripe_bottom",
        "ts" => "minecraft:stripe_top",
        "ls" => "minecraft:stripe_left",
        "rs" => "minecraft:stripe_right",
        "cs" => "minecraft:stripe_center",
        "ms" => "minecraft:stripe_middle",
        "drs" => "minecraft:stripe_downright",
        "dls" => "minecraft:stripe_downleft",
        "ss" => "minecraft:small_stripes",
        "cr" => "minecraft:cross",
        "sc" => "minecraft:straight_cross",
        "bt" => "minecraft:triangle_bottom",
        "tt" => "minecraft:triangle_top",
        "bts" => "minecraft:triangles_bottom",
        "tts" => "minecraft:triangles_top",
        "ld" => "minecraft:diagonal_left",
        "rd" => "minecraft:diagonal_up_right",
        "lud" => "minecraft:diagonal_up_left",
        "rud" => "minecraft:diagonal_right",
        "mc" => "minecraft:circle",
        "mr" => "minecraft:rhombus",
        "vh" => "minecraft:half_vertical",
        "hh" => "minecraft:half_horizontal",
        "vhr" => "minecraft:half_vertical_right",
        "hhb" => "minecraft:half_horizontal_bottom",
        "bo" => "minecraft:border",
        "cbo" => "minecraft:curly_border",
        "gra" => "minecraft:gradient",
        "gru" => "minecraft:gradient_up",
        "bri" => "minecraft:bricks",
        "glb" => "minecraft:globe",
        "cre" => "minecraft:creeper",
        "sku" => "minecraft:skull",
        "flo" => "minecraft:flower",
        "moj" => "minecraft:mojang",
        "pig" => "minecraft:piglin",
        _ => return None,
    })
}

/// vanilla: DataComponentRemainderFix
pub fn component_remainder(key: u32, name: &'static str, id: &'static str, new_id: &'static str, f: fn(Value) -> Option<Value>) -> Fix {
    fix(
        key,
        name,
        vec![on(R::DataComponents, move |v, _| {
            if let Some(c) = v.remove(id)
                && let Some(n) = f(c)
            {
                v.set(new_id, n);
            }
            Ok(())
        })],
    )
}
