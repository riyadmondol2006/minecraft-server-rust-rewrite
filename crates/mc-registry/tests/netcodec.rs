use mc_nbt::Tag;
use mc_registry::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Default)]
struct Memory(BTreeMap<String, Vec<u8>>);
impl Memory {
    fn with(mut self, path: &str, content: impl AsRef<[u8]>) -> Self {
        self.0.insert(path.into(), content.as_ref().to_vec());
        self
    }
}
impl ResourceSource for Memory {
    fn read(&self, p: &str) -> Option<Vec<u8>> {
        self.0.get(p).cloned()
    }
    fn list(&self, p: &str) -> Vec<String> {
        self.0.keys().filter(|k| k.starts_with(p)).cloned().collect()
    }
}
const PACK_MCMETA: &str = r#"{"pack":{"description":"t","min_format":121,"max_format":121}}"#;

fn painting(w: u32, asset: &str) -> String {
    json!({"width": w, "height": 1, "asset_id": asset, "title": {"translate": "t"}}).to_string()
}

#[test]
fn synced_for_sends_data_only_for_entries_the_client_cannot_know() {
    let vanilla = Memory::default()
        .with("data/minecraft/painting_variant/alban.json", painting(1, "minecraft:alban"))
        .with("data/minecraft/painting_variant/aztec.json", painting(1, "minecraft:aztec"));
    let custom = Memory::default()
        .with("pack.mcmeta", PACK_MCMETA)
        // overrides a vanilla entry and adds a new one
        .with("data/minecraft/painting_variant/aztec.json", painting(2, "mine:aztec"))
        .with("data/mine/painting_variant/new.json", painting(3, "new"));
    let mut stack = PackStack::new(Arc::new(vanilla));
    stack.push(Arc::new(custom)).unwrap();
    let reg = DataRegistries::load(&stack).unwrap();
    assert_eq!(stack.known_packs(), vec![CORE_PACK]);

    let synced = reg.synced_for(&[CORE_PACK]).unwrap();
    let pv = synced.iter().find(|r| r.id == "minecraft:painting_variant").unwrap();
    let by_id: BTreeMap<_, _> = pv.entries.iter().map(|e| (e.id.as_str(), &e.data)).collect();
    assert_eq!(by_id["minecraft:alban"], &None, "untouched vanilla entry: known pack, no data");
    let aztec = by_id["minecraft:aztec"].as_ref().expect("overridden entry carries its data");
    assert_eq!(aztec.as_compound().unwrap()["width"], Tag::Int(2));
    assert_eq!(aztec.as_compound().unwrap()["asset_id"], Tag::String("mine:aztec".into()));
    let new = by_id["mine:new"].as_ref().expect("added entry carries data");
    assert_eq!(new.as_compound().unwrap()["asset_id"], Tag::String("minecraft:new".into()), "ids normalized");
    // order: path first, then namespace
    assert_eq!(pv.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["minecraft:alban", "minecraft:aztec", "mine:new"]);

    // a client that knows no packs gets every entry with data
    let all = reg.synced_with_data().unwrap();
    let pv = all.iter().find(|r| r.id == "minecraft:painting_variant").unwrap();
    assert!(pv.entries.iter().all(|e| e.data.is_some()));
    // other synchronized registries without entries stay present and empty
    assert_eq!(all.len(), SYNCHRONIZED_REGISTRIES.len());
}

#[test]
fn unencodable_entries_fail_with_context() {
    let vanilla = Memory::default().with("data/minecraft/painting_variant/bad.json", r#"{"width":1}"#);
    let stack = PackStack::new(Arc::new(vanilla));
    let reg = DataRegistries::load(&stack).unwrap();
    let e = reg.synced_for(&[]).unwrap_err().0;
    assert!(e.contains("painting_variant") && e.contains("minecraft:bad") && e.contains("height"), "{e}");
    // ... but known and acknowledged entries are never encoded
    assert!(reg.synced_for(&[CORE_PACK]).is_ok());
}

#[test]
fn codec_engine_rules() {
    use mc_registry::netcodec::*;
    // optionalFieldOf(default) omitted when equal, explicit/different values kept
    let dt = network_codec("damage_type").unwrap();
    let t = encode(&dt, &json!({"message_id": "m", "scaling": "never", "exhaustion": 1, "effects": "hurt"})).unwrap();
    assert_eq!(t.as_compound().unwrap().len(), 3, "default effects/death_message_type omitted");
    assert_eq!(t.as_compound().unwrap()["exhaustion"], Tag::Float(1.0), "int JSON -> float tag");
    let t = encode(&dt, &json!({"message_id": "m", "scaling": "never", "exhaustion": 0.5, "effects": "thorns"})).unwrap();
    assert_eq!(t.as_compound().unwrap()["effects"], Tag::String("thorns".into()));
    // always-present default (decal)
    let tp = network_codec("trim_pattern").unwrap();
    let t = encode(&tp, &json!({"asset_id": "x", "description": "d"})).unwrap();
    assert_eq!(t.as_compound().unwrap()["decal"], Tag::Byte(0));
    // errors: wrong enum, missing field, range
    assert!(encode(&dt, &json!({"message_id": "m", "scaling": "bogus", "exhaustion": 1})).is_err());
    assert!(encode(&dt, &json!({"scaling": "never", "exhaustion": 1})).is_err());
    assert!(encode(&network_codec("painting_variant").unwrap(), &json!({"width": 17, "height": 1, "asset_id": "a"})).is_err());
    // identifiers must be valid
    assert!(encode(&network_codec("banner_pattern").unwrap(), &json!({"asset_id": "Bad ID", "translation_key": "k"})).is_err());
    // unknown registries have no codec
    assert!(network_codec("minecraft:loot_table").is_none());
    // unknown JSON fields are dropped like a decoded-then-encoded record
    let t = encode(&network_codec("decorated_pot_pattern").unwrap(), &json!({"asset_id": "p", "extra": 1})).unwrap();
    assert_eq!(t.as_compound().unwrap().len(), 1);
}

#[test]
fn attributes_filter_to_syncable_and_keep_identity_default_rule() {
    use mc_registry::netcodec::*;
    let dt = network_codec("dimension_type").unwrap();
    let base = json!({"has_skylight": true, "has_ceiling": false, "has_ender_dragon_fight": false, "coordinate_scale": 1, "min_y": 0, "height": 16,
                      "logical_height": 16, "infiniburn": "#minecraft:infiniburn_overworld", "ambient_light": 0, "monster_spawn_light_level": 7, "monster_spawn_block_light_limit": 0});
    let none = encode(&dt, &base).unwrap();
    assert!(!none.as_compound().unwrap().contains_key("attributes"), "absent attributes are omitted");
    let mut with = base.clone();
    with["attributes"] = json!({"minecraft:gameplay/can_start_raid": false});
    let t = encode(&dt, &with).unwrap();
    assert_eq!(
        t.as_compound().unwrap()["attributes"],
        Tag::Compound(Default::default()),
        "only unsyncable attributes -> empty map is still written"
    );
    with["attributes"] = json!({"minecraft:visual/sky_color": "#ABCDEF", "minecraft:gameplay/can_start_raid": false});
    let t = encode(&dt, &with).unwrap();
    let a = t.as_compound().unwrap()["attributes"].as_compound().unwrap().clone();
    assert_eq!(a.len(), 1);
    assert_eq!(a["minecraft:visual/sky_color"], Tag::String("#abcdef".into()));
    with["attributes"] = json!({"minecraft:nope": 1});
    assert!(encode(&dt, &with).is_err());
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Compare with the dump of `tools/NetDump.java` (vanilla `RegistrySynchronization.packRegistry`).
fn compare_with_dump(dump_dir: &Path, reg: &DataRegistries) -> (usize, usize) {
    let (mut total, mut ok) = (0, 0);
    for r in SYNCHRONIZED_REGISTRIES {
        let stem = r.replace([':', '/'], "_");
        let Ok(bytes) = std::fs::read(dump_dir.join(format!("{stem}.bin"))) else { continue };
        let codec = netcodec::network_codec(r).unwrap_or_else(|| panic!("no codec for {r}"));
        let mut p = 0;
        while p < bytes.len() {
            let n = u16::from_be_bytes([bytes[p], bytes[p + 1]]) as usize;
            let id = std::str::from_utf8(&bytes[p + 2..p + 2 + n]).unwrap().to_string();
            p += 2 + n;
            let len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
            p += 4;
            let (expected, _) = mc_nbt::read_network(&bytes[p..p + len], mc_nbt::ReadLimits::NETWORK).unwrap();
            p += len;
            total += 1;
            let got = netcodec::encode(&codec, reg.get_json(r, &id).unwrap_or_else(|| panic!("{r} {id} missing")));
            match got {
                Ok(t) if Some(&t) == expected.as_ref() => ok += 1,
                other => panic!("{r} {id}: {other:?} vs {expected:?}"),
            }
        }
    }
    (ok, total)
}

#[test]
fn every_vanilla_entry_matches_the_java_network_codec() {
    let (generated, dump) = (root().join("reference/generated"), root().join("run/storage2/netdump"));
    if !generated.exists() || !dump.exists() {
        eprintln!("skipped: needs reference data and run/storage2/netdump (tools/NetDump.java)");
        return;
    }
    let reg = DataRegistries::load(&DirSource::new(generated)).unwrap();
    let (ok, total) = compare_with_dump(&dump, &reg);
    eprintln!("vanilla network NBT: {ok}/{total} entries identical");
    assert_eq!((ok, total), (432, 432));
}

#[test]
fn stress_pack_entries_match_the_java_network_codec() {
    let (generated, dump, pack) =
        (root().join("reference/generated"), root().join("run/storage2/netdump-stress"), root().join("run/storage2/stresspack"));
    if !generated.exists() || !dump.exists() || !pack.exists() {
        eprintln!("skipped: needs run/storage2/{{netdump-stress,stresspack}} (tools/gen_stress_pack.py + NetDump)");
        return;
    }
    let mut stack = PackStack::new(Arc::new(DirSource::new(generated)));
    stack.push(Arc::new(DirSource::new(pack))).unwrap();
    let reg = DataRegistries::load(&stack).unwrap();
    let (ok, total) = compare_with_dump(&dump, &reg);
    eprintln!("stress network NBT: {ok}/{total} entries identical");
    assert_eq!(ok, total);
    assert!(total >= 546);
}

// ---- feature packs ----

fn vanilla_with_feature_packs() -> Arc<dyn ResourceSource> {
    let m = |f: &str| {
        format!(r#"{{"pack":{{"description":"t","min_format":121,"max_format":121}},"features":{{"enabled":["minecraft:{f}"]}}}}"#)
    };
    Arc::new(
        Memory::default()
            .with("data/minecraft/datapacks/trade_rebalance/pack.mcmeta", m("trade_rebalance"))
            .with("data/minecraft/datapacks/trade_rebalance/data/minecraft/tags/item/x.json", r#"{"values":["minecraft:stone"]}"#)
            .with("data/minecraft/datapacks/minecart_improvements/pack.mcmeta", m("minecart_improvements"))
            .with("data/minecraft/datapacks/redstone_experiments/pack.mcmeta", m("redstone_experiments"))
            .with("data/minecraft/tags/item/x.json", r#"{"values":["minecraft:dirt"]}"#),
    )
}

#[test]
fn repository_discovers_builtin_packs_and_sorts_ids() {
    let repo = PackRepository::new(vanilla_with_feature_packs(), None).unwrap();
    assert_eq!(repo.available_ids(), ["minecart_improvements", "redstone_experiments", "trade_rebalance", "vanilla"]);
    assert_eq!(repo.available("trade_rebalance").unwrap().requested_features.names(), ["minecraft:trade_rebalance"]);
    assert_eq!(repo.available("vanilla").unwrap().requested_features, FeatureSet::VANILLA);
    assert_eq!(repo.available("trade_rebalance").unwrap().known.as_ref().unwrap().id, "trade_rebalance");
    assert_eq!(repo.available("trade_rebalance").unwrap().kind, PackKind::Feature);
}

#[test]
fn configure_matches_minecraft_server() {
    let mut repo = PackRepository::new(vanilla_with_feature_packs(), None).unwrap();
    // new world, default properties
    let c = repo.configure(&WorldDataConfig::default(), true, false);
    assert_eq!(c.enabled, ["vanilla"]);
    assert_eq!(c.disabled, ["minecart_improvements", "redstone_experiments", "trade_rebalance"]);
    assert_eq!(c.features, FeatureSet::VANILLA);
    // new world with a feature pack requested
    let c = repo.configure(
        &WorldDataConfig { enabled: vec!["vanilla".into(), "trade_rebalance".into()], disabled: vec![], features: FeatureSet::VANILLA },
        true,
        false,
    );
    assert_eq!(c.enabled, ["vanilla", "trade_rebalance"]);
    assert_eq!(c.features.names(), ["minecraft:vanilla", "minecraft:trade_rebalance"]);
    // existing world: a selected pack whose feature is not enabled is dropped
    let c = repo.configure(
        &WorldDataConfig { enabled: vec!["vanilla".into(), "trade_rebalance".into()], disabled: vec![], features: FeatureSet::VANILLA },
        false,
        false,
    );
    assert_eq!(c.enabled, ["vanilla"]);
    assert!(c.disabled.contains(&"trade_rebalance".to_string()));
    // existing world: an enabled feature forces its feature pack on
    let c = repo.configure(
        &WorldDataConfig {
            enabled: vec!["vanilla".into()],
            disabled: vec![],
            features: FeatureSet::from_names(&["vanilla", "minecart_improvements"]).unwrap(),
        },
        false,
        false,
    );
    assert_eq!(c.enabled, ["vanilla", "minecart_improvements"]);
    // safe mode: only vanilla (feature packs are still forced on for the world's enabled features)
    let c = repo.configure(
        &WorldDataConfig { enabled: vec!["vanilla".into(), "trade_rebalance".into()], disabled: vec![], features: FeatureSet::VANILLA },
        false,
        true,
    );
    assert_eq!(c.enabled, ["vanilla"]);
    let c = repo.configure(&WorldDataConfig { enabled: vec!["vanilla".into()], disabled: vec![], features: FeatureSet::ALL }, false, true);
    assert_eq!(c.enabled, ["vanilla", "minecart_improvements", "redstone_experiments", "trade_rebalance"]);
    // unknown packs are ignored; nothing selected -> vanilla
    let c = repo.configure(
        &WorldDataConfig { enabled: vec!["file/gone".into()], disabled: vec![], features: FeatureSet::VANILLA },
        false,
        false,
    );
    assert_eq!(c.enabled, ["vanilla"]);
}

#[test]
fn feature_pack_layers_override_vanilla_and_report_known_packs() {
    let mut repo = PackRepository::new(vanilla_with_feature_packs(), None).unwrap();
    repo.set_selected(&["vanilla".into(), "trade_rebalance".into()]);
    let stack = repo.build_stack().unwrap();
    assert_eq!(stack.read_stack("data/minecraft/tags/item/x.json").len(), 2, "both packs contribute to the tag");
    assert_eq!(stack.known_pack("data/minecraft/tags/item/x.json").unwrap().id, "trade_rebalance", "topmost pack decides provenance");
    assert_eq!(stack.known_packs().iter().map(|k| k.id).collect::<Vec<_>>(), ["core", "trade_rebalance"]);
    // the vanilla layer alone
    repo.set_selected(&["vanilla".into()]);
    assert_eq!(repo.build_stack().unwrap().known_pack("data/minecraft/tags/item/x.json"), Some(CORE_PACK));
}

#[test]
fn pack_features_in_mcmeta_are_validated() {
    let ok = Memory::default().with(
        "pack.mcmeta",
        r#"{"pack":{"description":"t","min_format":121,"max_format":121},"features":{"enabled":["minecraft:trade_rebalance"]}}"#,
    );
    let mut stack = PackStack::new(Arc::new(Memory::default()));
    stack.push(Arc::new(ok)).unwrap();
    let bad = Memory::default()
        .with("pack.mcmeta", r#"{"pack":{"description":"t","min_format":121,"max_format":121},"features":{"enabled":["minecraft:nope"]}}"#);
    assert!(stack.push(Arc::new(bad)).is_err());
}

#[test]
fn official_jar_is_the_core_known_pack_and_everything_encodes() {
    let jar = root().join("server.jar");
    if !jar.exists() {
        eprintln!("skipped: no server.jar");
        return;
    }
    let reg = DataRegistries::load(&JarSource::new(jar).unwrap()).unwrap();
    assert!(reg.known_packs_in_use().contains(&CORE_PACK));
    let known = reg.synced_for(&[CORE_PACK]).unwrap();
    assert!(
        known.iter().all(|r| r.entries.iter().all(|e| e.data.is_none())),
        "vanilla entries are not sent to a client with minecraft:core"
    );
    let all = reg.synced_with_data().unwrap();
    let n: usize = all.iter().map(|r| r.entries.len()).sum();
    assert_eq!(n, 432);
    assert!(all.iter().all(|r| r.entries.iter().all(|e| e.data.is_some())));
}
