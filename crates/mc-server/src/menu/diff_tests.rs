//! Differential tests of the anvil, enchanting table and grindstone against the official
//! server (`tools/oracle-c/run.sh menus`). Steps:
//! `cargo test -p mc-server --lib menu_write_spec -- --ignored`, then
//! `tools/oracle-c/run.sh menus run/gameplay-c/menu_spec.json run/gameplay-c/menu_expected.json`,
//! then `cargo test -p mc-server --lib menu_differential -- --ignored --nocapture`.

use serde_json::{Value, json};

use crate::item::ItemStack;

fn run_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c")
}

fn it(id: &str) -> Value {
    json!({"id": id, "count": 1})
}
fn it_c(id: &str, comps: Value) -> Value {
    json!({"id": id, "count": 1, "components": comps})
}
fn ench(list: &[(&str, i32)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in list {
        m.insert((*k).to_owned(), json!(v));
    }
    Value::Object(m)
}
fn book(list: &[(&str, i32)]) -> Value {
    it_c("minecraft:enchanted_book", json!({"minecraft:stored_enchantments": ench(list)}))
}

fn item_from_json(v: &Value) -> ItemStack {
    if v.is_null() {
        return ItemStack::EMPTY;
    }
    let Value::Object(o) = v else { return ItemStack::EMPTY };
    let mut c = mc_nbt::Compound::new();
    c.insert("id".into(), mc_nbt::Tag::String(o["id"].as_str().unwrap().to_owned()));
    c.insert("count".into(), mc_nbt::Tag::Int(o.get("count").and_then(|x| x.as_i64()).unwrap_or(1) as i32));
    if let Some(Value::Object(comps)) = o.get("components") {
        let mut cc = mc_nbt::Compound::new();
        for (k, cv) in comps {
            cc.insert(k.clone(), crate::loot::function::component_value(k, cv));
        }
        c.insert("components".into(), mc_nbt::Tag::Compound(cc));
    }
    ItemStack::from_nbt(&c).unwrap_or(ItemStack::EMPTY)
}

/// Every enchantment × a few levels applied as a book to a set of targets, renames, repairs
/// with materials, combining damaged tools, conflicts, creative/survival 40-level cap.
fn anvil_cases(res: &crate::item::resources::Resources) -> Vec<Value> {
    let mut v = Vec::new();
    let targets = [
        "minecraft:diamond_sword",
        "minecraft:diamond_pickaxe",
        "minecraft:bow",
        "minecraft:diamond_chestplate",
        "minecraft:trident",
        "minecraft:fishing_rod",
        "minecraft:book",
        "minecraft:mace",
    ];
    for e in res.enchantments.all() {
        for l in [1, e.max_level, e.max_level + 1] {
            for t in targets {
                v.push(json!({"kind": "anvil", "input": it(t), "addition": book(&[(&e.id, l)])}));
            }
            // book + book (same level → +1)
            v.push(json!({"kind": "anvil", "input": book(&[(&e.id, l)]), "addition": book(&[(&e.id, l)])}));
        }
        // a sword already carrying sharpness: conflicts with damage enchantments
        v.push(json!({"kind": "anvil", "input": it_c("minecraft:diamond_sword", json!({"minecraft:enchantments": ench(&[("minecraft:sharpness", 3)])})), "addition": book(&[(&e.id, e.max_level)])}));
        v.push(json!({"kind": "anvil", "creative": true, "input": it_c("minecraft:diamond_pickaxe", json!({"minecraft:enchantments": ench(&[("minecraft:silk_touch", 1)])})), "addition": book(&[(&e.id, e.max_level)])}));
    }
    let named = it_c("minecraft:diamond_sword", json!({"minecraft:custom_name": "Old"}));
    for name in [
        Value::Null,
        json!(""),
        json!("Test"),
        json!("Diamond Sword"),
        json!("Old"),
        json!("  "),
        json!("a§bc"),
        json!("x".repeat(50)),
        json!("x".repeat(51)),
    ] {
        v.push(json!({"kind": "anvil", "input": it("minecraft:diamond_sword"), "addition": null, "name": name.clone()}));
        v.push(json!({"kind": "anvil", "input": named.clone(), "addition": null, "name": name.clone()}));
        v.push(json!({"kind": "anvil", "input": it_c("minecraft:iron_pickaxe", json!({"minecraft:repair_cost": 39})), "addition": null, "name": name.clone()}));
        v.push(json!({"kind": "anvil", "creative": true, "input": it_c("minecraft:iron_pickaxe", json!({"minecraft:repair_cost": 45})), "addition": null, "name": name}));
    }
    for (dmg, n) in [(0, 1), (50, 1), (200, 1), (200, 3), (249, 64), (100, 2)] {
        let pick = it_c("minecraft:iron_pickaxe", json!({"minecraft:damage": dmg, "minecraft:repair_cost": 3}));
        v.push(json!({"kind": "anvil", "input": pick.clone(), "addition": {"id": "minecraft:iron_ingot", "count": n}}));
        v.push(json!({"kind": "anvil", "input": pick.clone(), "addition": {"id": "minecraft:iron_ingot", "count": n}, "name": "Fixed"}));
        v.push(json!({"kind": "anvil", "input": pick.clone(), "addition": it_c("minecraft:iron_pickaxe", json!({"minecraft:damage": 120, "minecraft:enchantments": ench(&[("minecraft:efficiency", 4), ("minecraft:unbreaking", 3)])}))}));
        v.push(json!({"kind": "anvil", "input": pick, "addition": it("minecraft:diamond")}));
    }
    // stacked input (price forced to 40), incompatible-only addition
    v.push(json!({"kind": "anvil", "input": {"id": "minecraft:enchanted_book", "count": 2, "components": {"minecraft:stored_enchantments": {"minecraft:mending": 1}}}, "addition": book(&[("minecraft:unbreaking", 3)])}));
    v.push(json!({"kind": "anvil", "input": it_c("minecraft:diamond_sword", json!({"minecraft:enchantments": ench(&[("minecraft:smite", 5)])})), "addition": book(&[("minecraft:sharpness", 5), ("minecraft:bane_of_arthropods", 5)])}));
    v.push(json!({"kind": "anvil", "input": it("minecraft:stone"), "addition": it("minecraft:stone")}));
    v
}

fn enchant_cases() -> Vec<Value> {
    let items = [
        "minecraft:diamond_sword",
        "minecraft:iron_pickaxe",
        "minecraft:book",
        "minecraft:bow",
        "minecraft:golden_helmet",
        "minecraft:fishing_rod",
        "minecraft:trident",
        "minecraft:crossbow",
        "minecraft:mace",
        "minecraft:diamond_boots",
        "minecraft:shears",
        "minecraft:stick",
    ];
    let seeds = [0, 1, -1, 42, 12345, 987654321, i32::MAX, i32::MIN, -77777, 31337];
    let mut v = Vec::new();
    for item in items {
        for &seed in &seeds {
            for shelves in [0, 1, 4, 8, 15, 20, 32] {
                v.push(json!({"kind": "enchant", "item": it(item), "seed": seed, "bookcases": shelves}));
            }
        }
    }
    // already enchanted items are not enchantable
    v.push(json!({"kind": "enchant", "item": it_c("minecraft:diamond_sword", json!({"minecraft:enchantments": ench(&[("minecraft:sharpness", 1)])})), "seed": 5, "bookcases": 15}));
    v
}

fn grindstone_cases() -> Vec<Value> {
    let sword =
        |e: &[(&str, i32)], d: i32| it_c("minecraft:diamond_sword", json!({"minecraft:enchantments": ench(e), "minecraft:damage": d}));
    vec![
        json!({"kind": "grindstone", "input": sword(&[("minecraft:sharpness", 5), ("minecraft:vanishing_curse", 1)], 10), "addition": null}),
        json!({"kind": "grindstone", "input": null, "addition": sword(&[("minecraft:looting", 3)], 0)}),
        json!({"kind": "grindstone", "input": sword(&[("minecraft:sharpness", 2)], 1000), "addition": sword(&[("minecraft:sharpness", 2), ("minecraft:binding_curse", 1)], 1200)}),
        json!({"kind": "grindstone", "input": book(&[("minecraft:mending", 1)]), "addition": null}),
        json!({"kind": "grindstone", "input": book(&[("minecraft:mending", 1), ("minecraft:vanishing_curse", 1)]), "addition": null}),
        json!({"kind": "grindstone", "input": book(&[("minecraft:mending", 1)]), "addition": book(&[("minecraft:unbreaking", 2)])}),
        json!({"kind": "grindstone", "input": it("minecraft:diamond_sword"), "addition": null}),
        json!({"kind": "grindstone", "input": it("minecraft:diamond_sword"), "addition": it("minecraft:iron_sword")}),
        json!({"kind": "grindstone", "input": {"id": "minecraft:diamond_sword", "count": 1, "components": {"minecraft:damage": 1500}}, "addition": {"id": "minecraft:diamond_sword", "count": 1, "components": {"minecraft:damage": 1500}}}),
    ]
}

#[test]
#[ignore]
fn menu_write_spec() {
    let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
    let mut spec = anvil_cases(&res);
    spec.extend(enchant_cases());
    spec.extend(grindstone_cases());
    std::fs::create_dir_all(run_dir()).unwrap();
    std::fs::write(run_dir().join("menu_spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
    eprintln!("{} menu cases", spec.len());
}

fn snbt_eq(got: &ItemStack, want: &Value) -> bool {
    match (got.to_nbt(), want.as_str()) {
        (None, None) => true,
        (Some(g), Some(w)) => mc_nbt::parse_snbt(w)
            .ok()
            .and_then(|t| t.as_compound().cloned())
            .is_some_and(|w| crate::item::json_nbt::nbt_eq(&mc_nbt::Tag::Compound(g), &mc_nbt::Tag::Compound(w))),
        _ => false,
    }
}

#[test]
#[ignore]
fn menu_differential() {
    let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
    // vanilla getHoverName().getString() translates with the server's en_us table
    let jar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/server-26.3.jar");
    if let Ok(lang) = crate::data::GameData::load_language(&jar) {
        mc_protocol::text::set_language(lang);
    }
    // vanilla SimpleContainer.setItem limits the stack to its max size
    let slot = |v: &Value| {
        let mut s = item_from_json(v);
        s.limit_size(s.max_stack_size().min(99));
        s
    };
    let spec: Vec<Value> = serde_json::from_slice(&std::fs::read(run_dir().join("menu_spec.json")).expect("spec")).unwrap();
    let exp: Vec<Value> = serde_json::from_slice(&std::fs::read(run_dir().join("menu_expected.json")).expect("oracle output")).unwrap();
    assert_eq!(spec.len(), exp.len());
    let mut counts: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();
    let mut shown = 0;
    for (c, e) in spec.iter().zip(&exp) {
        let kind = c["kind"].as_str().unwrap();
        let creative = c.get("creative").and_then(|v| v.as_bool()).unwrap_or(false);
        let same = match kind {
            "anvil" => {
                let name = c.get("name").and_then(|n| n.as_str());
                // vanilla setItemName refuses names over 50 characters (keeps the old one: null)
                let name = name.filter(|n| super::combiner::filter_text(n).encode_utf16().count() <= 50);
                let out = super::combiner::anvil_compute(
                    &slot(&c["input"]),
                    &slot(&c["addition"]),
                    name.map(super::combiner::filter_text).as_deref(),
                    creative,
                );
                out.cost as i64 == e["cost"].as_i64().unwrap() && snbt_eq(&out.result, &e["result"])
            }
            "enchant" => {
                let item = item_from_json(&c["item"]);
                let seed = c["seed"].as_i64().unwrap() as i32;
                let shelves = (c["bookcases"].as_i64().unwrap() as i32).min(32);
                let (costs, clues, levels) = if item.is_empty() || !super::enchanting::is_enchantable(&item) {
                    ([0; 3], [-1; 3], [-1; 3])
                } else {
                    super::enchanting::offers(seed, shelves, &item)
                };
                let mut ok = true;
                for i in 0..3 {
                    let clue = (clues[i] >= 0).then(|| res.enchantments.list[clues[i] as usize].id.clone());
                    ok &= costs[i] as i64 == e["costs"][i].as_i64().unwrap();
                    ok &= clue.as_deref() == e["clues"][i].as_str();
                    ok &= levels[i] as i64 == e["levels"][i].as_i64().unwrap();
                    let list: Vec<String> = if costs[i] > 0 {
                        let mut rng = mc_worldgen::random::LegacyRandom::new(0);
                        super::enchanting::enchantment_list(&mut rng, seed, &item, i as i32, costs[i])
                            .into_iter()
                            .map(|(k, l)| format!("{k}={l}"))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let want: Vec<String> = e["lists"][i].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_owned()).collect();
                    ok &= list == want;
                }
                ok
            }
            "grindstone" => {
                let out = super::station::grindstone_compute(&slot(&c["input"]), &slot(&c["addition"]));
                snbt_eq(&out, &e["result"])
            }
            _ => false,
        };
        let entry = counts.entry(kind).or_default();
        entry.0 += 1;
        if same {
            entry.1 += 1;
        } else if shown < 15 {
            shown += 1;
            eprintln!("DIFF {kind}: {c}\n  vanilla: {e}");
        }
    }
    let mut all_ok = true;
    for (k, (n, ok)) in &counts {
        eprintln!("{k}: {ok} / {n} equal");
        all_ok &= ok == n;
    }
    assert!(all_ok);
}
