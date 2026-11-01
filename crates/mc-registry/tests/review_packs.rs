//! Regression tests for docs/reviews/storage-review.md (M6, m1, m2, m7) with the reviewer's
//! three data packs, rebuilt in a temp world. Uses only the public API that existed at review
//! time. Expected values are what the official 26.3 server logged/sent (review evidence).
use mc_registry::{DataRegistries, DirSource, PackStack, ResourceSource};
use std::{path::PathBuf, sync::Arc};

fn write(p: PathBuf, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}
/// A tiny "vanilla" pack plus the reviewer's world packs.
fn world(name: &str) -> (PathBuf, Arc<dyn ResourceSource>) {
    let root = std::env::temp_dir().join(format!("mcrs-review-packs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let v = root.join("vanilla");
    write(v.join("pack.mcmeta"), r#"{"pack":{"description":"vanilla","min_format":121,"max_format":121}}"#);
    write(v.join("data/minecraft/damage_type/generic.json"), r#"{"message_id":"generic","scaling":"never","exhaustion":0.0}"#);
    let w = root.join("world/datapacks");
    write(w.join("oldfmt/pack.mcmeta"), r#"{"pack":{"description":"old","pack_format":48}}"#);
    write(w.join("oldfmt/data/minecraft/tags/item/review_oldfmt.json"), r#"{"values":["minecraft:stone"]}"#);
    write(w.join("review/pack.mcmeta"), r#"{"pack":{"description":"review","min_format":121,"max_format":121}}"#);
    write(
        w.join("ovl/pack.mcmeta"),
        r#"{"pack":{"description":"overlay","min_format":121,"max_format":121},"overlays":{"entries":[{"min_format":121,"max_format":121,"directory":"ov.1"}]}}"#,
    );
    for id in ["aaa:a-b", "review:a.b", "review:a-b", "review:a", "review:a0", "review:a_b", "review:ab", "review:a/b"] {
        let (ns, p) = id.split_once(':').unwrap();
        write(w.join(format!("review/data/{ns}/damage_type/{p}.json")), r#"{"message_id":"x","scaling":"never","exhaustion":0.0}"#);
    }
    write(w.join("ovl/data/minecraft/tags/item/review_overlay.json"), r#"{"values":["minecraft:stone"]}"#);
    write(w.join("ovl/ov.1/data/minecraft/tags/item/review_overlay.json"), r#"{"values":["minecraft:dirt"]}"#);
    write(w.join("review/data/minecraft/tags/worldgen/structure/review_structures.json"), r#"{"values":[]}"#);
    write(w.join("badtag/pack.mcmeta"), r#"{"pack":{"description":"b","min_format":121,"max_format":121}}"#);
    write(w.join("badtag/data/minecraft/tags/item/review_good.json"), r#"{"values":["minecraft:stone"]}"#);
    write(w.join("badtag/data/minecraft/tags/item/review_bad.json"), r#"{"values":["minecraft:no_such_item"]}"#);
    write(w.join("badtag/data/minecraft/tags/item/review_syntax.json"), r##"{"values":["#minecraft:review_bad"]"##);
    (root.join("world"), Arc::new(DirSource::new(v)))
}
fn item(name: &str) -> u32 {
    mc_data::registries::ITEM.id_of(name).unwrap()
}

/// M6: an old pack_format, an overlay directory with '.', and one bad tag load like vanilla.
#[test]
fn m6_packs_vanilla_accepts_load() {
    let (w, vanilla) = world("m6");
    let enabled: Vec<String> = ["vanilla", "file/oldfmt", "file/ovl", "file/badtag"].map(String::from).to_vec();
    let stack = PackStack::from_world(vanilla, &w, &enabled, &[]).expect("vanilla loads all three packs");
    let db = DataRegistries::load(&stack).expect("one bad tag does not fail the load");
    let items = &db.tags_for_sync()["minecraft:item"];
    assert_eq!(items["minecraft:review_oldfmt"], vec![item("minecraft:stone")]);
    assert_eq!(items["minecraft:review_overlay"], vec![item("minecraft:dirt")], "overlay ov.1 wins");
    assert_eq!(items["minecraft:review_good"], vec![item("minecraft:stone")]);
    assert!(!items.contains_key("minecraft:review_bad"), "only the broken tag is dropped");
    std::fs::remove_dir_all(w.parent().unwrap()).unwrap();
}

/// m1: entries are ordered by file identifier (`<path>.json`, then namespace), like the wire
/// order the official server sent for these ids.
#[test]
fn m1_registry_order_uses_file_ids() {
    let (w, vanilla) = world("m1");
    let enabled: Vec<String> = ["vanilla", "file/review"].map(String::from).to_vec();
    let db = DataRegistries::load(&PackStack::from_world(vanilla, &w, &enabled, &[]).unwrap()).unwrap();
    let names: Vec<&str> = db.entry_names("minecraft:damage_type").unwrap().into_iter().filter(|n| !n.starts_with("minecraft:")).collect();
    assert_eq!(names, ["aaa:a-b", "review:a-b", "review:a.b", "review:a", "review:a/b", "review:a0", "review:a_b", "review:ab"]);
    std::fs::remove_dir_all(w.parent().unwrap()).unwrap();
}

/// m2: tags of registries vanilla never synchronizes are not in `tags_for_sync`.
#[test]
fn m2_tags_for_sync_only_network_safe_registries() {
    let (w, vanilla) = world("m2");
    let enabled: Vec<String> = ["vanilla", "file/review"].map(String::from).to_vec();
    let db = DataRegistries::load(&PackStack::from_world(vanilla, &w, &enabled, &[]).unwrap()).unwrap();
    assert!(db.tags_for_sync().contains_key("minecraft:item"));
    assert!(!db.tags_for_sync().contains_key("minecraft:worldgen/structure"));
    std::fs::remove_dir_all(w.parent().unwrap()).unwrap();
}

/// m7: new world packs in neither list are enabled automatically ("Found new data pack").
#[test]
fn m7_new_world_packs_are_enabled() {
    let (w, vanilla) = world("m7");
    let disabled: Vec<String> = ["file/badtag", "file/ovl"].map(String::from).to_vec();
    let stack = PackStack::from_world(vanilla, &w, &["vanilla".into()], &disabled).unwrap();
    let db = DataRegistries::load(&stack).unwrap();
    assert!(db.tags_for_sync()["minecraft:item"].contains_key("minecraft:review_oldfmt"));
    // a pack listed as disabled is not auto-enabled
    let (w2, vanilla2) = world("m7b");
    let disabled: Vec<String> = ["file/badtag", "file/ovl", "file/oldfmt"].map(String::from).to_vec();
    let stack = PackStack::from_world(vanilla2, &w2, &["vanilla".into(), "file/review".into()], &disabled).unwrap();
    let db = DataRegistries::load(&stack).unwrap();
    assert!(!db.tags_for_sync().get("minecraft:item").is_some_and(|t| t.contains_key("minecraft:review_oldfmt")));
    std::fs::remove_dir_all(w.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(w2.parent().unwrap()).unwrap();
}
