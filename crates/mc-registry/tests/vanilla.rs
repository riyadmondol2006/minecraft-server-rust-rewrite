use mc_registry::*;
use std::path::PathBuf;
#[test]
#[ignore = "requires user's official jar and generated reference data"]
fn official_jar_matches_generated() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = DirSource::new(root.join("reference/generated"));
    let jar = JarSource::new(root.join("server.jar")).unwrap();
    let a = DataRegistries::load(&dir).unwrap();
    let b = DataRegistries::load(&jar).unwrap();
    assert_eq!(a, b);
    assert!(a.biome_id("minecraft:plains").is_some());
    assert_eq!(a.synced().len(), SYNCHRONIZED_REGISTRIES.len());
    assert!(!a.tags_for_sync().is_empty());
    println!(
        "{} registries, {} entries, {} tag registries",
        a.registries.len(),
        a.registries.values().map(|v| v.len()).sum::<usize>(),
        a.tags_for_sync().len()
    );
}
#[test]
fn pack_tags_replace_optional_and_nested() {
    use std::{collections::BTreeMap, sync::Arc};
    struct Memory(BTreeMap<String, Vec<u8>>);
    impl ResourceSource for Memory {
        fn read(&self, p: &str) -> Option<Vec<u8>> {
            self.0.get(p).cloned()
        }
        fn list(&self, p: &str) -> Vec<String> {
            self.0
                .keys()
                .filter(|k| k.starts_with(p))
                .cloned()
                .collect()
        }
    }
    let make = |replace| {
        Arc::new(Memory(BTreeMap::from([
        ("pack.mcmeta".into(),br#"{"pack":{"min_format":121,"max_format":121,"description":"test"}}"#.to_vec()),
        ("data/minecraft/tags/item/base.json".into(),format!(r#"{{"replace":{replace},"values":["minecraft:stone",{{"id":"minecraft:missing","required":false}}]}}"#).into_bytes()),
        ("data/minecraft/tags/item/nested.json".into(),br##"{"values":["#minecraft:base"]}"##.to_vec())
    ])))
    };
    let mut stack = PackStack::new(make(false));
    stack.push(make(true)).unwrap();
    let db = DataRegistries::load(&stack).unwrap();
    assert_eq!(
        db.tags_for_sync()["minecraft:item"]["minecraft:nested"],
        vec![mc_data::registries::ITEM.id_of("stone").unwrap()]
    );
}
#[test]
fn overlays_shadow_tags_within_pack_and_identifier_path_order() {
    use std::{collections::BTreeMap, sync::Arc};
    struct Memory(BTreeMap<String, Vec<u8>>);
    impl ResourceSource for Memory {
        fn read(&self, p: &str) -> Option<Vec<u8>> {
            self.0.get(p).cloned()
        }
        fn list(&self, p: &str) -> Vec<String> {
            self.0
                .keys()
                .filter(|s| s.starts_with(p))
                .cloned()
                .collect()
        }
    }
    let source=Arc::new(Memory(BTreeMap::from([
        ("pack.mcmeta".into(),br#"{"pack":{"description":"test","min_format":[121,0],"max_format":[121,0]},"overlays":{"entries":[{"min_format":121,"max_format":121,"directory":"new"},{"min_format":122,"max_format":122,"directory":"future"}]}}"#.to_vec()),
        ("data/minecraft/tags/item/test.json".into(),br#"{"values":["minecraft:stone"]}"#.to_vec()),
        ("new/data/minecraft/tags/item/test.json".into(),br#"{"values":["minecraft:dirt"]}"#.to_vec()),
        ("data/a/worldgen/biome/z.json".into(),b"{}".to_vec()),
        ("data/z/worldgen/biome/a.json".into(),b"{}".to_vec()),
    ])));
    let mut stack = PackStack::default();
    stack.push(source).unwrap();
    let db = DataRegistries::load(&stack).unwrap();
    assert_eq!(
        db.tags_for_sync()["minecraft:item"]["minecraft:test"],
        vec![mc_data::registries::ITEM.id_of("dirt").unwrap()]
    );
    assert_eq!(db.biome_id("z:a"), Some(0));
    assert_eq!(db.biome_id("a:z"), Some(1));
    assert_eq!(db.biome_name(0), Some("z:a"));
}
