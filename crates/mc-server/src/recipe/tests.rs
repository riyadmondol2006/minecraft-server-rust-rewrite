use super::*;

#[test]
fn all_vanilla_recipes_parse() {
    let Some(res) = crate::item::resources::install_vanilla_for_tests() else { return };
    let errs: Vec<&String> = res.errors.iter().filter(|e| e.starts_with("recipe")).collect();
    assert!(errs.is_empty(), "recipe load errors: {errs:#?}");
    assert!(res.recipes.len() >= 2000, "{} recipes", res.recipes.len());
}

fn grid(names: &[&str]) -> Vec<ItemStack> {
    names.iter().map(|n| if n.is_empty() { ItemStack::EMPTY } else { ItemStack::of(n, 1).unwrap() }).collect()
}

#[test]
fn crafting_table_and_sticks() {
    let Some(res) = crate::item::resources::install_vanilla_for_tests() else { return };
    let p = "minecraft:oak_planks";
    let items = grid(&[p, p, p, p]);
    let input = CraftingInput::of_positioned(2, 2, &items).input;
    let r = res.recipes.crafting_recipe_for(&input, None).expect("crafting table recipe");
    assert_eq!(r.id, "minecraft:crafting_table");
    assert_eq!(crafting_assemble(r, &input, &res).item_name(), "minecraft:crafting_table");
    let items = grid(&["", p, "", p]);
    let input = CraftingInput::of_positioned(2, 2, &items).input;
    assert_eq!((input.width, input.height), (1, 2));
    let r = res.recipes.crafting_recipe_for(&input, None).expect("stick recipe");
    let out = crafting_assemble(r, &input, &res);
    assert_eq!((out.item_name(), out.count), ("minecraft:stick", 4));
}

#[test]
fn shrink_pattern() {
    let p: Vec<String> = ["   ", " # ", "   "].iter().map(|s| s.to_string()).collect();
    assert_eq!(shrink(&p), vec!["#".to_string()]);
    let p: Vec<String> = ["# ", "  "].iter().map(|s| s.to_string()).collect();
    assert_eq!(shrink(&p), vec!["#".to_string()]);
}

/// Differential test against the official server (`tools/oracle-c`, command `craft`):
/// `--ignored recipe_write_spec`, then `run.sh craft run/gameplay-c/craft_spec.json
/// run/gameplay-c/craft_expected.json`, then `--ignored recipe_differential`.
mod diff {
    use super::*;
    use serde_json::{Value, json};

    fn run_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c")
    }

    fn first(i: &Ingredient, pick_last: bool) -> String {
        let id = if pick_last { *i.0.last().unwrap() } else { i.0[0] };
        mc_data::registries::ITEM.name_of(id).unwrap().to_owned()
    }

    fn it(name: &str) -> Value {
        json!({"id": name, "count": 1})
    }

    fn grid(cells: Vec<Value>) -> Value {
        json!({"width": 3, "height": 3, "items": cells})
    }

    /// Inputs exercising one recipe: first and last ingredient alternatives, mirrored shapes,
    /// a 3×3 offset, and the special recipes' component-driven inputs.
    pub fn inputs_for(r: &Recipe) -> Vec<Value> {
        let mut out = Vec::new();
        let null = Value::Null;
        match &r.kind {
            RecipeKind::Shaped(p) => {
                for last in [false, true] {
                    for (ox, oy) in [(0, 0), (3 - p.width, 3 - p.height)] {
                        for mirror in [false, true] {
                            let mut cells = vec![null.clone(); 9];
                            for y in 0..p.height {
                                for x in 0..p.width {
                                    let sx = if mirror { p.width - 1 - x } else { x };
                                    if let Some(i) = &p.ingredients[sx + y * p.width] {
                                        cells[(x + ox) + (y + oy) * 3] = it(&first(i, last));
                                    }
                                }
                            }
                            out.push(grid(cells));
                        }
                    }
                }
            }
            RecipeKind::Shapeless { ingredients, .. } => {
                for last in [false, true] {
                    let mut cells: Vec<Value> = ingredients.iter().map(|i| it(&first(i, last))).collect();
                    cells.resize(9, null.clone());
                    out.push(grid(cells.clone()));
                    cells.reverse();
                    out.push(grid(cells));
                }
            }
            RecipeKind::Transmute { input, material, material_count, .. } => {
                let n = material_count.min.unwrap_or(1).max(1) as usize;
                for last in [false, true] {
                    let mut cells = vec![it(&first(input, last))];
                    for _ in 0..n {
                        cells.push(it(&first(material, last)));
                    }
                    cells.resize(9, null.clone());
                    out.push(grid(cells));
                }
            }
            RecipeKind::Dye { target, dye, .. } => {
                for last in [false, true] {
                    let mut cells = vec![it(&first(target, last)), it(&first(dye, last))];
                    if last {
                        cells.push(it(&first(dye, false)));
                    }
                    cells.resize(9, null.clone());
                    out.push(grid(cells));
                }
                // already dyed target
                let mut cells = vec![
                    json!({"id": first(target, false), "count": 1, "components": {"minecraft:dyed_color": 12345}}),
                    it(&first(dye, true)),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            RecipeKind::Imbue { source, material, .. } => {
                let mut cells = vec![it(&first(material, false)); 9];
                cells[4] = json!({"id": first(source, false), "count": 1, "components": {"minecraft:potion_contents": {"potion": "minecraft:swiftness"}}});
                out.push(grid(cells));
            }
            RecipeKind::DecoratedPot { back, left, right, front, .. } => {
                let mut cells = vec![null.clone(); 9];
                cells[1] = it(&first(back, false));
                cells[3] = it(&first(left, true));
                cells[5] = it(&first(right, false));
                cells[7] = it(&first(front, true));
                out.push(grid(cells));
            }
            RecipeKind::FireworkRocket { shell, fuel, .. } => {
                for n in 1..=3 {
                    let mut cells = vec![it(&first(shell, false))];
                    for _ in 0..n {
                        cells.push(it(&first(fuel, false)));
                    }
                    cells.push(json!({"id": "minecraft:firework_star", "count": 1, "components": {"minecraft:firework_explosion": {"shape": "star", "colors": [1, 2]}}}));
                    cells.resize(9, null.clone());
                    out.push(grid(cells));
                }
            }
            RecipeKind::FireworkStar { fuel, .. } => {
                let mut cells = vec![
                    it(&first(fuel, false)),
                    it("minecraft:red_dye"),
                    it("minecraft:blue_dye"),
                    it("minecraft:diamond"),
                    it("minecraft:glowstone_dust"),
                    it("minecraft:fire_charge"),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
                let mut cells = vec![it(&first(fuel, false)), it("minecraft:lime_dye")];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            RecipeKind::FireworkStarFade { .. } => {
                let mut cells = vec![
                    json!({"id": "minecraft:firework_star", "count": 1, "components": {"minecraft:firework_explosion": {"shape": "burst", "colors": [5]}}}),
                    it("minecraft:white_dye"),
                    it("minecraft:black_dye"),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            RecipeKind::RepairItem => {
                let mut cells = vec![
                    json!({"id": "minecraft:iron_pickaxe", "count": 1, "components": {"minecraft:damage": 200, "minecraft:enchantments": {"minecraft:efficiency": 2, "minecraft:vanishing_curse": 1}}}),
                    json!({"id": "minecraft:iron_pickaxe", "count": 1, "components": {"minecraft:damage": 100, "minecraft:enchantments": {"minecraft:binding_curse": 1}}}),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            RecipeKind::BannerDuplicate { .. } => {
                let mut cells = vec![
                    json!({"id": "minecraft:red_banner", "count": 1, "components": {"minecraft:banner_patterns": [{"pattern": "minecraft:stripe_top", "color": "blue"}]}}),
                    it("minecraft:red_banner"),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            RecipeKind::ShieldDecoration { .. } => {
                let mut cells = vec![
                    json!({"id": "minecraft:lime_banner", "count": 1, "components": {"minecraft:banner_patterns": [{"pattern": "minecraft:cross", "color": "black"}]}}),
                    it("minecraft:shield"),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            RecipeKind::BookCloning { material, .. } => {
                let mut cells = vec![
                    json!({"id": "minecraft:written_book", "count": 1, "components": {"minecraft:written_book_content": {"title": "T", "author": "A", "generation": 0, "pages": ["hello"]}}}),
                    it(&first(material, false)),
                    it(&first(material, false)),
                ];
                cells.resize(9, null.clone());
                out.push(grid(cells));
            }
            _ => {}
        }
        out
    }

    pub fn build_spec(res: &crate::item::resources::Resources) -> Vec<Value> {
        let mut v = Vec::new();
        for r in res.recipes.of_type(RecipeType::Crafting) {
            v.extend(inputs_for(r));
        }
        v
    }

    #[test]
    #[ignore]
    fn recipe_write_spec() {
        let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        let spec = build_spec(&res);
        std::fs::create_dir_all(run_dir()).unwrap();
        std::fs::write(run_dir().join("craft_spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
        eprintln!("{} crafting cases", spec.len());
    }

    fn item_from_json(v: &Value) -> ItemStack {
        if v.is_null() {
            return ItemStack::EMPTY;
        }
        let Value::Object(o) = v else { return ItemStack::EMPTY };
        let mut c = mc_nbt::Compound::new();
        c.insert("id".into(), Tag::String(o["id"].as_str().unwrap().to_owned()));
        c.insert("count".into(), Tag::Int(o.get("count").and_then(|x| x.as_i64()).unwrap_or(1) as i32));
        if let Some(Value::Object(comps)) = o.get("components") {
            let mut cc = mc_nbt::Compound::new();
            for (k, cv) in comps {
                cc.insert(k.clone(), crate::loot::function::component_value(k, cv));
            }
            c.insert("components".into(), Tag::Compound(cc));
        }
        ItemStack::from_nbt(&c).unwrap_or(ItemStack::EMPTY)
    }

    #[test]
    #[ignore]
    fn recipe_differential() {
        let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        let spec: Vec<Value> = serde_json::from_slice(&std::fs::read(run_dir().join("craft_spec.json")).expect("spec")).unwrap();
        let exp: Vec<Value> =
            serde_json::from_slice(&std::fs::read(run_dir().join("craft_expected.json")).expect("oracle output")).unwrap();
        assert_eq!(spec.len(), exp.len());
        let parse = |v: &Value| v.as_str().map(|s| mc_nbt::parse_snbt(s).unwrap().as_compound().cloned().unwrap());
        let (mut ok, mut bad) = (0, 0);
        let mut recipes_seen = std::collections::BTreeSet::new();
        let mut recipes_bad = std::collections::BTreeSet::new();
        for (c, e) in spec.iter().zip(&exp) {
            let items: Vec<ItemStack> = c["items"].as_array().unwrap().iter().map(item_from_json).collect();
            let input = CraftingInput::of_positioned(3, 3, &items).input;
            let r = res.recipes.crafting_recipe_for(&input, None);
            let got_id = r.map(|r| r.id.clone());
            let want_id = e["recipe"].as_str().map(str::to_owned);
            let mut same = got_id == want_id;
            if let (true, Some(r)) = (same, r) {
                let res_got = crafting_assemble(r, &input, &res).to_nbt();
                let res_want = parse(&e["result"]);
                let rem_got: Vec<Option<mc_nbt::Compound>> = crafting_remaining(r, &input).iter().map(|s| s.to_nbt()).collect();
                let rem_want: Vec<Option<mc_nbt::Compound>> = e["remaining"].as_array().unwrap().iter().map(parse).collect();
                same = res_got == res_want && rem_got == rem_want;
                if !same && bad < 20 {
                    eprintln!(
                        "MISMATCH {}\n  result want {:?}\n         got  {:?}\n  remaining want {:?}\n            got  {:?}",
                        r.id, res_want, res_got, rem_want, rem_got
                    );
                }
            } else if !same && bad < 20 {
                eprintln!("MISMATCH recipe want {want_id:?} got {got_id:?} for {}", c["items"]);
            }
            if let Some(w) = &want_id {
                recipes_seen.insert(w.clone());
                if !same {
                    recipes_bad.insert(w.clone());
                }
            }
            if same { ok += 1 } else { bad += 1 }
        }
        eprintln!(
            "recipe differential: {ok}/{} crafting cases equal; {}/{} recipes fully equal; {} crafting recipes in data",
            ok + bad,
            recipes_seen.len() - recipes_bad.len(),
            recipes_seen.len(),
            res.recipes.of_type(RecipeType::Crafting).count()
        );
        assert_eq!(bad, 0);
    }
}

/// Furnace tick logic on a real level: coal smelts 8 iron ores, timers like vanilla.
#[test]
fn furnace_smelts_with_coal() {
    let Some(mut w) = crate::block::testkit::TestWorld::flat(1) else { return };
    use super::furnace::{FurnaceState, server_tick};
    let id = |n: &str| mc_data::registries::ITEM.id_of(n).unwrap() as i32;
    let pos = mc_protocol::types::BlockPos::new(0, 70, 0);
    let state = mc_data::Block::from_name("furnace").unwrap().default_state();
    let mut items = [ItemStack::new(id("minecraft:raw_iron"), 2), ItemStack::new(id("minecraft:coal"), 1), ItemStack::EMPTY];
    let mut st = FurnaceState::default();
    // vanilla setItem(0, ..) sets cookingTotalTime for the new ingredient
    st.cooking_total_time = super::furnace::total_cook_time_for(super::CookingKind::Smelting, &items[0], &st);
    assert_eq!(st.cooking_total_time, 200);
    let mut hint = None;
    let mut ctx = w.g.ctx(0);
    // vanilla: the first tick lights (coal = 1600 ticks) and starts cooking (200 ticks)
    let r = server_tick(&mut ctx, pos, state, super::CookingKind::Smelting, &mut items, &mut st, 64, &mut hint);
    assert_eq!(r.lit, Some(true));
    assert_eq!(st.lit_total_time, 1600, "coal burn time from the cooking_fuel component");
    assert_eq!(items[1].get_count(), 0);
    let mut done = 0;
    for _ in 0..400 {
        let r = server_tick(&mut ctx, pos, state, super::CookingKind::Smelting, &mut items, &mut st, 64, &mut hint);
        done += r.recipe_used.is_some() as i32;
    }
    assert_eq!(done, 2, "{st:?} {items:?}");
    assert_eq!(items[2].item, id("minecraft:iron_ingot"));
    assert_eq!(items[2].get_count(), 2);
    assert!(items[0].is_empty());
}
