//! Vanilla DFU schemas as data: which typed references live where, per schema version.
//!
//! The base is vanilla `V1460` (the full post-flattening registration) with every later delta
//! up to `V2842` applied; [`DELTAS`] holds the schemas after that (`V3076` ... `V5000`).
//! `SAME_NAMESPACED` schemas add no delta.

use crate::types::{
    ALL_TYPES, ChoiceMap, HookKind, T, TypeRef, and, compound_list, field, fields, hook, list, ofields, ofields_rest, opt, or, r,
};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use TypeRef as R;

pub struct Schema {
    /// DFU version key (version * 10 + subversion) of the schema.
    pub key: u32,
    types: Vec<Option<T>>,
    recursive: [bool; ALL_TYPES],
    pub entities: HashMap<String, T>,
    pub block_entities: HashMap<String, T>,
    reach: Vec<u64>,
}

impl Schema {
    pub fn template(&self, t: TypeRef) -> &T {
        self.types[t.index()].as_ref().unwrap_or(&T::Remainder)
    }
    pub fn has_type(&self, t: TypeRef) -> bool {
        self.types[t.index()].is_some()
    }
    pub fn is_recursive(&self, t: TypeRef) -> bool {
        self.recursive[t.index()]
    }
    pub fn choice(&self, m: ChoiceMap, key: &str) -> Option<&T> {
        match m {
            ChoiceMap::Entities => self.entities.get(key),
            ChoiceMap::BlockEntities => self.block_entities.get(key),
        }
    }
    /// Whether a value of type `from` can contain a value of type `target` (strictly below or
    /// at itself).
    pub fn reaches(&self, from: TypeRef, target: TypeRef) -> bool {
        from == target || self.reach[from.index()] & (1u64 << target.index()) != 0
    }

    fn reg(&mut self, recursive: bool, t: TypeRef, tpl: T) {
        self.types[t.index()] = Some(tpl);
        self.recursive[t.index()] = recursive;
    }
    fn ent(&mut self, name: &str, tpl: T) {
        self.entities.insert(name.to_owned(), tpl);
    }
    fn simple(&mut self, name: &str) {
        self.ent(name, T::Remainder);
    }
    fn be(&mut self, name: &str, tpl: T) {
        self.block_entities.insert(name.to_owned(), tpl);
    }
    fn rename_ent(&mut self, from: &str, to: &str) {
        if let Some(t) = self.entities.remove(from) {
            self.entities.insert(to.to_owned(), t);
        }
    }

    fn compute_reach(&mut self) {
        // direct references of each type, then transitive closure
        let mut direct = vec![0u64; ALL_TYPES];
        for (i, d) in direct.iter_mut().enumerate() {
            if let Some(t) = &self.types[i] {
                *d = self.refs_of(t);
            }
        }
        let mut reach = direct.clone();
        loop {
            let mut changed = false;
            for i in 0..ALL_TYPES {
                let mut acc = reach[i];
                let mut bits = reach[i];
                while bits != 0 {
                    let j = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    acc |= reach[j];
                }
                if acc != reach[i] {
                    reach[i] = acc;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        self.reach = reach;
    }
    fn refs_of(&self, t: &T) -> u64 {
        match t {
            T::Remainder | T::NsString | T::Str | T::Int => 0,
            T::Ref(x) => 1u64 << x.index(),
            T::Field(_, a) | T::Opt(_, a) | T::List(a) | T::Hook(a, _) => self.refs_of(a),
            T::And(v) => v.iter().fold(0, |acc, x| acc | self.refs_of(x)),
            T::CompoundList(a, b) | T::Or(a, b) => self.refs_of(a) | self.refs_of(b),
            T::Choice(m) => {
                let map = match m {
                    ChoiceMap::Entities => &self.entities,
                    ChoiceMap::BlockEntities => &self.block_entities,
                };
                map.values().fold(0, |acc, x| acc | self.refs_of(x))
            }
            T::StrChoice(_, v) => v.iter().fold(0, |acc, (_, x)| acc | self.refs_of(x)),
        }
    }
}

fn of(pairs: Vec<(&'static str, T)>) -> T {
    ofields(pairs)
}

// ------------------------------------------------------------------------ shared templates
fn nameable_inventory() -> T {
    of(vec![("Items", list(r(R::ItemStack))), ("CustomName", r(R::TextComponent))])
}
fn nameable() -> T {
    of(vec![("CustomName", r(R::TextComponent))])
}
fn inventory() -> T {
    of(vec![("Items", list(r(R::ItemStack)))])
}
/// vanilla: V99.sign
fn sign_v99() -> T {
    of(["Text1", "Text2", "Text3", "Text4", "FilteredText1", "FilteredText2", "FilteredText3", "FilteredText4"]
        .into_iter()
        .map(|n| (n, r(R::TextComponent)))
        .collect())
}
/// vanilla: V3439.sign
fn sign_v3439() -> T {
    let side = || of(vec![("messages", list(r(R::TextComponent))), ("filtered_messages", list(r(R::TextComponent)))]);
    of(vec![("front_text", side()), ("back_text", side())])
}
/// vanilla: V99.itemStackTag
pub fn item_stack_tag() -> T {
    of(vec![
        ("EntityTag", r(R::EntityTree)),
        ("BlockEntityTag", r(R::BlockEntity)),
        ("CanDestroy", list(r(R::BlockName))),
        ("CanPlaceOn", list(r(R::BlockName))),
        ("Items", list(r(R::ItemStack))),
        ("ChargedProjectiles", list(r(R::ItemStack))),
        ("pages", list(r(R::TextComponent))),
        ("filtered_pages", compound_list(T::Str, r(R::TextComponent))),
        ("display", of(vec![("Name", r(R::TextComponent)), ("Lore", list(r(R::TextComponent)))])),
    ])
}
fn vibration_listener() -> T {
    of(vec![("listener", of(vec![("event", of(vec![("game_event", r(R::GameEventName))]))]))])
}
fn spawn_data_entity() -> T {
    fields(vec![("entity", r(R::EntityTree))])
}
fn criterion_types() -> Vec<(&'static str, T)> {
    let item = || of(vec![("id", r(R::ItemName))]);
    let block = || of(vec![("id", r(R::BlockName))]);
    let entity = || of(vec![("id", r(R::EntityName))]);
    vec![
        ("minecraft:mined", block()),
        ("minecraft:crafted", item()),
        ("minecraft:used", item()),
        ("minecraft:broken", item()),
        ("minecraft:picked_up", item()),
        ("minecraft:dropped", item()),
        ("minecraft:killed", entity()),
        ("minecraft:killed_by", entity()),
        ("minecraft:custom", of(vec![("id", T::NsString)])),
        ("_special", of(vec![("id", T::Str)])),
    ]
}
fn world_gen_settings_2551(multi_noise: T) -> T {
    let flat = of(vec![("settings", of(vec![("biome", r(R::Biome)), ("layers", list(of(vec![("block", r(R::BlockName))])))]))]);
    let mut sources = vec![
        ("minecraft:fixed", fields(vec![("biome", r(R::Biome))])),
        ("minecraft:multi_noise", multi_noise),
        ("minecraft:checkerboard", fields(vec![("biomes", list(r(R::Biome)))])),
    ];
    sources.push(("minecraft:the_end", T::Remainder));
    let noise = of(vec![
        ("biome_source", T::StrChoice("type", Arc::new(sources))),
        ("settings", or(T::Str, of(vec![("default_block", r(R::BlockName)), ("default_fluid", r(R::BlockName))]))),
    ]);
    let generator =
        T::StrChoice("type", Arc::new(vec![("minecraft:debug", T::Remainder), ("minecraft:flat", flat), ("minecraft:noise", noise)]));
    fields(vec![("dimensions", compound_list(T::NsString, fields(vec![("generator", generator)])))])
}

fn components_3818_3() -> Vec<(&'static str, T)> {
    let block_predicates = || of(vec![("predicates", list(of(vec![("blocks", or(r(R::BlockName), list(r(R::BlockName))))])))]);
    vec![
        ("minecraft:bees", list(of(vec![("entity_data", r(R::EntityTree))]))),
        ("minecraft:block_entity_data", r(R::BlockEntity)),
        ("minecraft:bundle_contents", list(r(R::ItemStack))),
        ("minecraft:can_break", block_predicates()),
        ("minecraft:can_place_on", block_predicates()),
        ("minecraft:charged_projectiles", list(r(R::ItemStack))),
        ("minecraft:container", list(of(vec![("item", r(R::ItemStack))]))),
        ("minecraft:entity_data", r(R::EntityTree)),
        ("minecraft:pot_decorations", list(r(R::ItemName))),
        ("minecraft:food", of(vec![("using_converts_to", r(R::ItemStack))])),
        ("minecraft:custom_name", r(R::TextComponent)),
        ("minecraft:item_name", r(R::TextComponent)),
        ("minecraft:lore", list(r(R::TextComponent))),
        (
            "minecraft:written_book_content",
            of(vec![("pages", list(or(of(vec![("raw", r(R::TextComponent)), ("filtered", r(R::TextComponent))]), r(R::TextComponent))))]),
        ),
    ]
}
fn components_4059() -> Vec<(&'static str, T)> {
    let mut c = components_3818_3();
    c.retain(|(k, _)| *k != "minecraft:food");
    c.push(("minecraft:use_remainder", r(R::ItemStack)));
    c.push(("minecraft:equippable", of(vec![("allowed_entities", or(r(R::EntityName), list(r(R::EntityName))))])));
    c.push(("minecraft:sulfur_cube_content", r(R::ItemStack)));
    c
}
fn put(c: &mut Vec<(&'static str, T)>, k: &'static str, t: T) {
    if let Some(e) = c.iter_mut().find(|(n, _)| *n == k) {
        e.1 = t;
    } else {
        c.push((k, t));
    }
}
fn components_4307() -> Vec<(&'static str, T)> {
    let mut c = components_4059();
    let pred = || {
        let p = of(vec![("blocks", or(r(R::BlockName), list(r(R::BlockName))))]);
        or(p.clone(), list(p))
    };
    put(&mut c, "minecraft:can_place_on", pred());
    put(&mut c, "minecraft:can_break", pred());
    c
}
fn components_4996() -> Vec<(&'static str, T)> {
    // vanilla V4996 starts from V4059.components (so V4307's predicates are dropped again)
    let mut c = components_4059();
    put(&mut c, "minecraft:pot_decorations", pot_sides());
    c
}
fn pot_sides() -> T {
    of(vec![("back", r(R::ItemStack)), ("left", r(R::ItemStack)), ("right", r(R::ItemStack)), ("front", r(R::ItemStack))])
}
fn text_component_4290() -> T {
    let tc = || r(R::TextComponent);
    or(
        or(T::Str, list(tc())),
        of(vec![
            ("extra", list(tc())),
            ("separator", tc()),
            (
                "hoverEvent",
                T::StrChoice(
                    "action",
                    Arc::new(vec![
                        ("show_text", of(vec![("contents", tc())])),
                        ("show_item", of(vec![("contents", or(r(R::ItemStack), r(R::ItemName)))])),
                        ("show_entity", of(vec![("type", r(R::EntityName)), ("name", tc())])),
                    ]),
                ),
            ),
        ]),
    )
}
fn text_component_4292() -> T {
    let tc = || r(R::TextComponent);
    or(
        or(T::Str, list(tc())),
        of(vec![
            ("extra", list(tc())),
            ("separator", tc()),
            (
                "hover_event",
                T::StrChoice(
                    "action",
                    Arc::new(vec![
                        ("show_text", of(vec![("value", tc())])),
                        ("show_item", r(R::ItemStack)),
                        ("show_entity", of(vec![("id", r(R::EntityName)), ("name", tc())])),
                    ]),
                ),
            ),
        ]),
    )
}
fn player_fields() -> Vec<(&'static str, T)> {
    vec![
        ("RootVehicle", of(vec![("Entity", r(R::EntityTree))])),
        ("ender_pearls", list(r(R::EntityTree))),
        ("Inventory", list(r(R::ItemStack))),
        ("EnderItems", list(r(R::ItemStack))),
        ("ShoulderEntityLeft", r(R::EntityTree)),
        ("ShoulderEntityRight", r(R::EntityTree)),
        ("recipeBook", of(vec![("recipes", list(r(R::Recipe))), ("toBeDisplayed", list(r(R::Recipe)))])),
    ]
}
fn chunk_sections_2832() -> T {
    list(of(vec![("biomes", of(vec![("palette", list(r(R::Biome)))])), ("block_states", of(vec![("palette", list(r(R::BlockState)))]))]))
}

// ------------------------------------------------------------------------ base (V1460..V2842)
fn base() -> Schema {
    let mut s = Schema {
        key: 28420,
        types: vec![None; ALL_TYPES],
        recursive: [false; ALL_TYPES],
        entities: HashMap::new(),
        block_entities: HashMap::new(),
        reach: Vec::new(),
    };
    let is = || r(R::ItemStack);
    let bs = || r(R::BlockState);
    let tc = || r(R::TextComponent);
    // V1460.registerEntities
    s.ent("minecraft:area_effect_cloud", of(vec![("Particle", r(R::Particle))]));
    for m in [
        "armor_stand",
        "bat",
        "blaze",
        "boat",
        "cave_spider",
        "chicken",
        "cow",
        "creeper",
        "dragon_fireball",
        "egg",
        "elder_guardian",
        "ender_crystal",
        "ender_dragon",
        "endermite",
        "ender_pearl",
        "evocation_fangs",
        "evocation_illager",
        "eye_of_ender_signal",
        "fireball",
        "ghast",
        "giant",
        "guardian",
        "husk",
        "illusion_illager",
        "leash_knot",
        "llama_spit",
        "magma_cube",
        "mooshroom",
        "ocelot",
        "painting",
        "parrot",
        "pig",
        "polar_bear",
        "rabbit",
        "sheep",
        "shulker",
        "shulker_bullet",
        "silverfish",
        "skeleton",
        "slime",
        "small_fireball",
        "snowball",
        "snowman",
        "spider",
        "squid",
        "stray",
        "tnt",
        "vex",
        "villager_golem",
        "vindication_illager",
        "witch",
        "wither",
        "wither_skeleton",
        "wither_skull",
        "wolf",
        "xp_bottle",
        "xp_orb",
        "zombie",
        "zombie_pigman",
    ] {
        s.simple(&format!("minecraft:{m}"));
    }
    s.ent("minecraft:arrow", of(vec![("inBlockState", bs())]));
    s.ent("minecraft:chest_minecart", of(vec![("DisplayState", bs()), ("Items", list(is()))]));
    s.ent("minecraft:commandblock_minecart", of(vec![("DisplayState", bs()), ("LastOutput", tc())]));
    s.ent("minecraft:donkey", of(vec![("Items", list(is())), ("SaddleItem", is())]));
    s.ent("minecraft:enderman", of(vec![("carriedBlockState", bs())]));
    s.ent("minecraft:falling_block", of(vec![("BlockState", bs()), ("TileEntityData", r(R::BlockEntity))]));
    s.ent("minecraft:fireworks_rocket", of(vec![("FireworksItem", is())]));
    s.ent("minecraft:furnace_minecart", of(vec![("DisplayState", bs())]));
    s.ent("minecraft:hopper_minecart", of(vec![("DisplayState", bs()), ("Items", list(is()))]));
    s.ent("minecraft:horse", of(vec![("ArmorItem", is()), ("SaddleItem", is())]));
    s.ent("minecraft:item", of(vec![("Item", is())]));
    s.ent("minecraft:item_frame", of(vec![("Item", is())]));
    s.ent("minecraft:llama", of(vec![("Items", list(is())), ("SaddleItem", is()), ("DecorItem", is())]));
    s.ent("minecraft:minecart", of(vec![("DisplayState", bs())]));
    s.ent("minecraft:mule", of(vec![("Items", list(is())), ("SaddleItem", is())]));
    s.ent("minecraft:potion", of(vec![("Potion", is())]));
    s.ent("minecraft:skeleton_horse", of(vec![("SaddleItem", is())]));
    s.ent("minecraft:spawner_minecart", ofields_rest(vec![("DisplayState", bs())], r(R::UntaggedSpawner)));
    s.ent("minecraft:spectral_arrow", of(vec![("inBlockState", bs())]));
    s.ent("minecraft:tnt_minecart", of(vec![("DisplayState", bs())]));
    let offers = || of(vec![("Recipes", list(r(R::VillagerTrade)))]);
    s.ent("minecraft:villager", of(vec![("Inventory", list(is())), ("Offers", offers())]));
    s.ent("minecraft:zombie_horse", of(vec![("SaddleItem", is())]));
    s.ent("minecraft:zombie_villager", of(vec![("Offers", offers())]));
    // V1460.registerBlockEntities
    for n in ["furnace", "chest", "trapped_chest", "dispenser", "dropper", "brewing_stand", "hopper", "shulker_box"] {
        s.be(&format!("minecraft:{n}"), nameable_inventory());
    }
    for n in ["ender_chest", "end_portal", "daylight_detector", "comparator", "structure_block", "end_gateway", "bed"] {
        s.be(&format!("minecraft:{n}"), T::Remainder);
    }
    for n in ["enchanting_table", "beacon", "banner"] {
        s.be(&format!("minecraft:{n}"), nameable());
    }
    s.be("minecraft:jukebox", of(vec![("RecordItem", is())]));
    s.be("minecraft:sign", sign_v99());
    s.be("minecraft:mob_spawner", r(R::UntaggedSpawner));
    s.be("minecraft:piston", of(vec![("blockState", bs())]));
    s.be("minecraft:skull", of(vec![("custom_name", tc())]));
    s.be("minecraft:command_block", of(vec![("LastOutput", tc())]));
    // V1460.registerTypes
    s.reg(
        false,
        R::Level,
        ofields_rest(vec![("CustomBossEvents", compound_list(T::Str, of(vec![("Name", tc())])))], r(R::LightweightLevel)),
    );
    s.reg(false, R::LightweightLevel, T::Remainder);
    s.reg(false, R::Recipe, T::NsString);
    s.reg(false, R::Player, of(player_fields()));
    s.reg(true, R::BlockEntity, ofields_rest(vec![("components", r(R::DataComponents))], T::Choice(ChoiceMap::BlockEntities)));
    s.reg(true, R::EntityTree, ofields_rest(vec![("Passengers", list(r(R::EntityTree)))], r(R::Entity)));
    s.reg(true, R::Entity, and(vec![r(R::EntityEquipment), ofields_rest(vec![("CustomName", tc())], T::Choice(ChoiceMap::Entities))]));
    s.reg(true, R::ItemStack, hook(of(vec![("id", r(R::ItemName)), ("tag", item_stack_tag())]), HookKind::AddNames));
    s.reg(false, R::Hotbar, compound_list(T::Str, list(is())));
    s.reg(false, R::Options, T::Remainder);
    s.reg(
        false,
        R::Structure,
        of(vec![
            ("entities", list(of(vec![("nbt", r(R::EntityTree))]))),
            ("blocks", list(of(vec![("nbt", r(R::BlockEntity))]))),
            ("palette", list(bs())),
            ("palettes", list(list(bs()))),
        ]),
    );
    s.reg(false, R::BlockName, T::NsString);
    s.reg(false, R::ItemName, T::NsString);
    s.reg(false, R::BlockState, T::Remainder);
    s.reg(false, R::FlatBlockState, T::Remainder);
    let item_stats = || compound_list(r(R::ItemName), T::Int);
    s.reg(
        false,
        R::Stats,
        of(vec![(
            "stats",
            of(vec![
                ("minecraft:mined", compound_list(r(R::BlockName), T::Int)),
                ("minecraft:crafted", item_stats()),
                ("minecraft:used", item_stats()),
                ("minecraft:broken", item_stats()),
                ("minecraft:picked_up", item_stats()),
                ("minecraft:dropped", item_stats()),
                ("minecraft:killed", compound_list(r(R::EntityName), T::Int)),
                ("minecraft:killed_by", compound_list(r(R::EntityName), T::Int)),
                ("minecraft:custom", compound_list(T::NsString, T::Int)),
            ]),
        )]),
    );
    for t in [
        R::SavedDataCommandStorage,
        R::SavedDataEnderDragonFight,
        R::SavedDataGameRules,
        R::SavedDataTickets,
        R::SavedDataMapIndex,
        R::SavedDataRaids,
        R::SavedDataRandomSequences,
        R::SavedDataScheduledEvents,
        R::SavedDataStopwatches,
        R::SavedDataWanderingTrader,
        R::SavedDataWeather,
        R::SavedDataWorldBorder,
        R::SavedDataWorldClocks,
        R::DebugProfile,
        R::StructureFeature,
        R::PoiChunk,
        R::WorldGenSettings,
    ] {
        s.reg(false, t, T::Remainder);
    }
    s.reg(false, R::SavedDataCustomBossEvents, of(vec![("data", compound_list(T::Str, of(vec![("Name", tc())])))]));
    s.reg(false, R::SavedDataMapData, of(vec![("data", of(vec![("banners", list(of(vec![("Name", tc())])))]))]));
    s.reg(
        false,
        R::SavedDataScoreboard,
        of(vec![(
            "data",
            of(vec![
                ("Objectives", list(r(R::Objective))),
                ("Teams", list(r(R::Team))),
                ("PlayerScores", list(of(vec![("display", tc())]))),
            ]),
        )]),
    );
    s.reg(
        false,
        R::SavedDataStructureFeatureIndices,
        of(vec![("data", of(vec![("Features", compound_list(T::Str, r(R::StructureFeature)))]))]),
    );
    s.reg(false, R::SavedDataWorldGenSettings, fields(vec![("data", r(R::WorldGenSettings))]));
    s.reg(
        false,
        R::Objective,
        hook(of(vec![("CriteriaType", T::StrChoice("type", Arc::new(criterion_types()))), ("DisplayName", tc())]), HookKind::Objective),
    );
    s.reg(false, R::Team, of(vec![("MemberNamePrefix", tc()), ("MemberNameSuffix", tc()), ("DisplayName", tc())]));
    s.reg(
        true,
        R::UntaggedSpawner,
        of(vec![("SpawnPotentials", list(fields(vec![("Entity", r(R::EntityTree))]))), ("SpawnData", r(R::EntityTree))]),
    );
    let crit = |k: T| of(vec![("criteria", compound_list(k, T::Str))]);
    s.reg(
        false,
        R::Advancements,
        of(vec![
            ("minecraft:adventure/adventuring_time", crit(r(R::Biome))),
            ("minecraft:adventure/kill_a_mob", crit(r(R::EntityName))),
            ("minecraft:adventure/kill_all_mobs", crit(r(R::EntityName))),
            ("minecraft:husbandry/bred_all_animals", crit(r(R::EntityName))),
        ]),
    );
    s.reg(false, R::Biome, T::NsString);
    s.reg(false, R::EntityName, T::NsString);
    s.reg(false, R::EntityChunk, of(vec![("Entities", list(r(R::EntityTree)))]));
    s.reg(true, R::DataComponents, T::Remainder);
    s.reg(true, R::VillagerTrade, of(vec![("buy", is()), ("buyB", is()), ("sell", is())]));
    s.reg(true, R::Particle, T::Str);
    s.reg(true, R::TextComponent, T::Str);
    s.reg(
        true,
        R::EntityEquipment,
        and(vec![opt("ArmorItems", list(is())), opt("HandItems", list(is())), opt("body_armor_item", is()), opt("saddle", is())]),
    );
    // V1466
    s.be("DUMMY", T::Remainder);
    // V1470
    for m in ["turtle", "cod_mob", "tropical_fish", "salmon_mob", "puffer_fish", "phantom", "dolphin", "drowned"] {
        s.simple(&format!("minecraft:{m}"));
    }
    s.ent("minecraft:trident", of(vec![("inBlockState", bs()), ("Trident", is())]));
    // V1481
    s.be("minecraft:conduit", T::Remainder);
    // V1483, V1486
    s.rename_ent("minecraft:puffer_fish", "minecraft:pufferfish");
    s.rename_ent("minecraft:cod_mob", "minecraft:cod");
    s.rename_ent("minecraft:salmon_mob", "minecraft:salmon");
    // V1488
    s.be("minecraft:command_block", of(vec![("CustomName", tc()), ("LastOutput", tc())]));
    // V1510
    for (a, b) in [
        ("commandblock_minecart", "command_block_minecart"),
        ("ender_crystal", "end_crystal"),
        ("snowman", "snow_golem"),
        ("evocation_illager", "evoker"),
        ("evocation_fangs", "evoker_fangs"),
        ("illusion_illager", "illusioner"),
        ("vindication_illager", "vindicator"),
        ("villager_golem", "iron_golem"),
        ("xp_orb", "experience_orb"),
        ("xp_bottle", "experience_bottle"),
        ("eye_of_ender_signal", "eye_of_ender"),
        ("fireworks_rocket", "firework_rocket"),
    ] {
        s.rename_ent(&format!("minecraft:{a}"), &format!("minecraft:{b}"));
    }
    // V1800, V1801, V1904
    s.simple("minecraft:panda");
    s.ent("minecraft:pillager", of(vec![("Inventory", list(is()))]));
    s.simple("minecraft:illager_beast");
    s.simple("minecraft:cat");
    // V1906
    for n in ["barrel", "smoker", "blast_furnace"] {
        s.be(&format!("minecraft:{n}"), nameable_inventory());
    }
    s.be("minecraft:lectern", of(vec![("Book", is())]));
    s.be("minecraft:bell", T::Remainder);
    // V1909, V1920
    s.be("minecraft:jigsaw", of(vec![("final_state", r(R::FlatBlockState))]));
    s.be("minecraft:campfire", inventory());
    // V1928, V1929, V1931
    s.entities.remove("minecraft:illager_beast");
    s.simple("minecraft:ravager");
    s.ent("minecraft:wandering_trader", of(vec![("Inventory", list(is())), ("Offers", offers())]));
    s.ent("minecraft:trader_llama", of(vec![("Items", list(is())), ("SaddleItem", is()), ("DecorItem", is())]));
    s.simple("minecraft:fox");
    // V2100
    s.simple("minecraft:bee");
    s.simple("minecraft:bee_stinger");
    s.be("minecraft:beehive", of(vec![("Bees", list(of(vec![("EntityData", r(R::EntityTree))])))]));
    // V2501
    for n in ["furnace", "smoker", "blast_furnace"] {
        s.be(
            &format!("minecraft:{n}"),
            of(vec![("Items", list(is())), ("CustomName", tc()), ("RecipesUsed", compound_list(r(R::Recipe), T::Int))]),
        );
    }
    // V2502 .. V2522
    s.simple("minecraft:hoglin");
    s.ent("minecraft:piglin", of(vec![("Inventory", list(is()))]));
    s.entities.remove("minecraft:zombie_pigman");
    s.simple("minecraft:zombified_piglin");
    s.ent("minecraft:potion", of(vec![("Item", is())]));
    s.simple("minecraft:strider");
    s.simple("minecraft:zoglin");
    // V2551 superseded by V2832 below; V2568, V2571
    s.simple("minecraft:piglin_brute");
    s.simple("minecraft:goat");
    // V2684
    s.reg(false, R::GameEventName, T::NsString);
    s.be("minecraft:sculk_sensor", vibration_listener());
    // V2686, V2688, V2704, V2707
    s.simple("minecraft:axolotl");
    s.simple("minecraft:glow_squid");
    s.ent("minecraft:glow_item_frame", of(vec![("Item", is())]));
    s.simple("minecraft:marker");
    // V2831
    s.reg(
        true,
        R::UntaggedSpawner,
        of(vec![("SpawnPotentials", list(fields(vec![("data", spawn_data_entity())]))), ("SpawnData", spawn_data_entity())]),
    );
    // V2832
    s.reg(false, R::MultiNoiseBiomeSourceParameterList, T::NsString);
    s.reg(
        false,
        R::WorldGenSettings,
        world_gen_settings_2551(or(
            fields(vec![("preset", r(R::MultiNoiseBiomeSourceParameterList))]),
            list(fields(vec![("biome", r(R::Biome))])),
        )),
    );
    // V2842
    s.reg(
        false,
        R::Chunk,
        of(vec![
            ("entities", list(r(R::EntityTree))),
            ("block_entities", list(or(r(R::BlockEntity), T::Remainder))),
            ("block_ticks", list(fields(vec![("i", r(R::BlockName))]))),
            ("sections", chunk_sections_2832()),
            ("structures", of(vec![("starts", compound_list(T::Str, r(R::StructureFeature)))])),
        ]),
    );
    let _ = field;
    s
}

type Delta = fn(&mut Schema);

/// Schema deltas after V2842, in version-key order.
pub const DELTAS: &[(u32, Delta)] = &[
    (30760, |s| s.be("minecraft:sculk_catalyst", T::Remainder)),
    (30780, |s| {
        s.simple("minecraft:frog");
        s.simple("minecraft:tadpole");
        s.be("minecraft:sculk_shrieker", vibration_listener());
    }),
    (30810, |s| s.ent("minecraft:warden", vibration_listener())),
    (30820, |s| s.ent("minecraft:chest_boat", inventory())),
    (30830, |s| {
        s.ent(
            "minecraft:allay",
            of(vec![
                ("Inventory", list(r(R::ItemStack))),
                ("listener", of(vec![("event", of(vec![("game_event", r(R::GameEventName))]))])),
            ]),
        )
    }),
    (32020, |s| s.be("minecraft:hanging_sign", sign_v99())),
    (32030, |s| s.simple("minecraft:camel")),
    (32040, |s| s.be("minecraft:chiseled_bookshelf", inventory())),
    (33250, |s| {
        s.ent("minecraft:item_display", of(vec![("item", r(R::ItemStack))]));
        s.ent("minecraft:block_display", of(vec![("block_state", r(R::BlockState))]));
        s.ent("minecraft:text_display", of(vec![("text", r(R::TextComponent))]));
    }),
    (33260, |s| s.simple("minecraft:sniffer")),
    (33270, |s| {
        s.be("minecraft:decorated_pot", of(vec![("shards", list(r(R::ItemName))), ("item", r(R::ItemStack))]));
        s.be("minecraft:suspicious_sand", of(vec![("item", r(R::ItemStack))]));
    }),
    (33280, |s| s.simple("minecraft:interaction")),
    (34380, |s| {
        if let Some(t) = s.block_entities.remove("minecraft:suspicious_sand") {
            s.be("minecraft:brushable_block", t);
        }
        s.be("minecraft:calibrated_sculk_sensor", T::Remainder);
    }),
    (34390, |s| s.be("minecraft:sign", sign_v3439())),
    (34391, |s| s.be("minecraft:hanging_sign", sign_v3439())),
    (34480, |s| s.be("minecraft:decorated_pot", of(vec![("sherds", list(r(R::ItemName))), ("item", r(R::ItemStack))]))),
    (36820, |s| s.be("minecraft:crafter", nameable_inventory())),
    (36830, |s| s.ent("minecraft:tnt", of(vec![("block_state", r(R::BlockState))]))),
    (36850, |s| {
        let arrow = || of(vec![("inBlockState", r(R::BlockState)), ("item", r(R::ItemStack))]);
        s.ent("minecraft:trident", arrow());
        s.ent("minecraft:spectral_arrow", arrow());
        s.ent("minecraft:arrow", arrow());
    }),
    (36890, |s| {
        s.simple("minecraft:breeze");
        s.simple("minecraft:wind_charge");
        s.simple("minecraft:breeze_wind_charge");
        s.be(
            "minecraft:trial_spawner",
            of(vec![("spawn_potentials", list(fields(vec![("data", spawn_data_entity())]))), ("spawn_data", spawn_data_entity())]),
        );
    }),
    (37990, |s| s.simple("minecraft:armadillo")),
    (38070, |s| {
        s.be(
            "minecraft:vault",
            of(vec![
                ("config", of(vec![("key_item", r(R::ItemStack))])),
                ("server_data", of(vec![("items_to_eject", list(r(R::ItemStack)))])),
                ("shared_data", of(vec![("display_item", r(R::ItemStack))])),
            ]),
        )
    }),
    (38080, |s| s.ent("minecraft:horse", of(vec![("SaddleItem", r(R::ItemStack))]))),
    (38081, |s| s.ent("minecraft:llama", of(vec![("Items", list(r(R::ItemStack))), ("SaddleItem", r(R::ItemStack))]))),
    (38082, |s| s.ent("minecraft:trader_llama", of(vec![("Items", list(r(R::ItemStack))), ("SaddleItem", r(R::ItemStack))]))),
    (38130, |s| {
        s.reg(false, R::SavedDataMapData, of(vec![("data", of(vec![("banners", list(of(vec![("name", r(R::TextComponent))])))]))]))
    }),
    (38160, |s| s.simple("minecraft:bogged")),
    (38180, |s| s.be("minecraft:beehive", of(vec![("bees", list(of(vec![("entity_data", r(R::EntityTree))])))]))),
    (38183, |s| s.reg(true, R::DataComponents, of(components_3818_3()))),
    (38184, |s| s.reg(true, R::Particle, of(vec![("item", r(R::ItemStack)), ("block_state", r(R::BlockState))]))),
    (38185, |s| {
        s.reg(true, R::ItemStack, hook(of(vec![("id", r(R::ItemName)), ("components", r(R::DataComponents))]), HookKind::UnpackPlainId))
    }),
    (38250, |s| s.ent("minecraft:ominous_item_spawner", of(vec![("item", r(R::ItemStack))]))),
    (39380, |s| {
        let arrow = || of(vec![("inBlockState", r(R::BlockState)), ("item", r(R::ItemStack)), ("weapon", r(R::ItemStack))]);
        s.ent("minecraft:spectral_arrow", arrow());
        s.ent("minecraft:arrow", arrow());
    }),
    (40590, |s| s.reg(true, R::DataComponents, of(components_4059()))),
    (40670, |s| {
        s.entities.remove("minecraft:boat");
        s.entities.remove("minecraft:chest_boat");
        for b in [
            "oak_boat",
            "spruce_boat",
            "birch_boat",
            "jungle_boat",
            "acacia_boat",
            "cherry_boat",
            "dark_oak_boat",
            "mangrove_boat",
            "bamboo_raft",
        ] {
            s.simple(&format!("minecraft:{b}"));
        }
        for b in [
            "oak_chest_boat",
            "spruce_chest_boat",
            "birch_chest_boat",
            "jungle_chest_boat",
            "acacia_chest_boat",
            "cherry_chest_boat",
            "dark_oak_chest_boat",
            "mangrove_chest_boat",
            "bamboo_chest_raft",
        ] {
            s.ent(&format!("minecraft:{b}"), inventory());
        }
    }),
    (40700, |s| {
        s.simple("minecraft:pale_oak_boat");
        s.ent("minecraft:pale_oak_chest_boat", inventory());
    }),
    (40710, |s| {
        s.simple("minecraft:creaking");
        s.simple("minecraft:creaking_transient");
        s.be("minecraft:creaking_heart", T::Remainder);
    }),
    (42900, |s| s.reg(true, R::TextComponent, text_component_4290())),
    (42920, |s| s.reg(true, R::TextComponent, text_component_4292())),
    (43000, |s| {
        for e in ["llama", "trader_llama", "donkey", "mule"] {
            s.ent(&format!("minecraft:{e}"), inventory());
        }
        for e in ["horse", "skeleton_horse", "zombie_horse"] {
            s.simple(&format!("minecraft:{e}"));
        }
    }),
    (43010, |s| {
        let slots = ["mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle"];
        let inner = of(slots.iter().map(|n| (*n, r(R::ItemStack))).collect());
        s.reg(true, R::EntityEquipment, opt("equipment", inner));
    }),
    (43020, |s| {
        s.be("minecraft:test_block", T::Remainder);
        s.be(
            "minecraft:test_instance_block",
            of(vec![("data", of(vec![("error_message", r(R::TextComponent))])), ("errors", list(of(vec![("text", r(R::TextComponent))])))]),
        );
    }),
    (43060, |s| {
        s.entities.remove("minecraft:potion");
        s.ent("minecraft:splash_potion", of(vec![("Item", r(R::ItemStack))]));
        s.ent("minecraft:lingering_potion", of(vec![("Item", r(R::ItemStack))]));
    }),
    (43070, |s| s.reg(true, R::DataComponents, of(components_4307()))),
    (43120, |s| {
        let mut f = vec![];
        f.extend(player_fields());
        s.reg(false, R::Player, and(vec![r(R::EntityEquipment), of(f)]));
    }),
    (44200, |s| s.ent("minecraft:area_effect_cloud", of(vec![("custom_particle", r(R::Particle))]))),
    (44210, |s| s.simple("minecraft:happy_ghast")),
    (45310, |s| s.simple("minecraft:copper_golem")),
    (45320, |s| s.be("minecraft:copper_golem_statue", T::Remainder)),
    (45330, |s| s.be("minecraft:shelf", inventory())),
    (45430, |s| s.simple("minecraft:mannequin")),
    (46480, |s| {
        s.simple("minecraft:nautilus");
        s.simple("minecraft:zombie_nautilus");
    }),
    (46560, |s| {
        s.simple("minecraft:camel_husk");
        s.simple("minecraft:parched");
    }),
    (47710, |s| s.reg(false, R::Level, r(R::LightweightLevel))),
    (48810, |s| {
        s.simple("minecraft:sulfur_cube");
        s.be("minecraft:potent_sulfur", T::Remainder);
    }),
    (48850, |s| {
        s.block_entities.remove("minecraft:bed");
    }),
    (49960, |s| s.reg(true, R::DataComponents, of(components_4996()))),
    (49961, |s| s.be("minecraft:decorated_pot", of(vec![("sherds", pot_sides()), ("item", r(R::ItemStack))]))),
    (49970, |s| {
        s.simple("minecraft:poplar_boat");
        s.ent("minecraft:poplar_chest_boat", inventory());
    }),
    (50000, |s| s.simple("minecraft:cushion")),
];

/// Schemas indexed by the number of deltas applied (0 = base V2842).
fn cache() -> &'static Vec<OnceLock<Arc<Schema>>> {
    static C: OnceLock<Vec<OnceLock<Arc<Schema>>>> = OnceLock::new();
    C.get_or_init(|| (0..=DELTAS.len()).map(|_| OnceLock::new()).collect())
}

fn build(n: usize) -> Schema {
    let mut s = base();
    for (k, d) in &DELTAS[..n] {
        d(&mut s);
        s.key = *k;
    }
    s.compute_reach();
    s
}

/// The schema in effect for data at version key `key` (largest schema key <= `key`).
pub fn schema_at(key: u32) -> Arc<Schema> {
    let n = DELTAS.iter().take_while(|(k, _)| *k <= key).count();
    cache()[n].get_or_init(|| Arc::new(build(n))).clone()
}

/// The input schema of a fix whose output schema has `key` (the schema just before it).
pub fn schema_before(key: u32) -> Arc<Schema> {
    schema_at(key - 1)
}
