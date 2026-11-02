//! Loot engine tests. Vanilla-data tests load `reference/generated` (skipped when absent).

use super::*;
use crate::predicate::WorldView;
use crate::predicate::entity::DamageSourceSnapshot;

/// A fixed world for tests and the differential harness: the overworld, all air, plains, clear
/// weather, clocks at 0 (what the oracle's fresh flat world reports above y=64 at spawn).
pub struct TestWorld;

impl WorldView for TestWorld {
    fn dimension(&self) -> &str {
        "minecraft:overworld"
    }
    fn is_loaded(&self, _pos: BlockPos) -> bool {
        true
    }
    fn block_state(&self, _pos: BlockPos) -> BlockState {
        BlockState::AIR
    }
    fn block_entity(&self, _pos: BlockPos) -> Option<(String, Compound)> {
        None
    }
    fn biome(&self, _pos: BlockPos) -> Option<String> {
        Some("minecraft:plains".into())
    }
    fn can_see_sky(&self, _pos: BlockPos) -> bool {
        true
    }
    fn max_local_raw_brightness(&self, _pos: BlockPos) -> Option<i32> {
        Some(15)
    }
    fn structure_with_piece_at(&self, _pos: BlockPos, _set: &crate::predicate::NameSet) -> Option<bool> {
        Some(false)
    }
    fn is_raining(&self) -> bool {
        false
    }
    fn is_thundering(&self) -> bool {
        false
    }
    fn clock_ticks(&self, _clock: &str) -> Option<i64> {
        Some(0)
    }
    fn world_seed(&self) -> i64 {
        12345
    }
    fn game_time(&self) -> i64 {
        0
    }
}

#[test]
fn all_vanilla_tables_parse() {
    let Some(res) = crate::item::resources::install_vanilla_for_tests() else { return };
    let loot_errors: Vec<&String> = res.errors.iter().filter(|e| !e.starts_with("recipe")).collect();
    assert!(loot_errors.is_empty(), "loot load errors: {loot_errors:#?}");
    assert!(res.loot.tables.len() >= 1400, "{} tables", res.loot.tables.len());
    assert_eq!(res.loot.predicates.len(), 3);
    assert!(res.enchantments.list.len() >= 40);
}

#[test]
fn stone_drops_itself_and_seeds_are_deterministic() {
    let Some(res) = crate::item::resources::install_vanilla_for_tests() else { return };
    let t = res.loot.tables.get("minecraft:blocks/stone").unwrap().clone();
    let params = LootParams {
        origin: Some(Vec3::new(0.5, 100.5, 0.5)),
        tool: ItemStack::of("minecraft:diamond_pickaxe", 1),
        block_state: Some(BlockState::parse("minecraft:stone").unwrap()),
        ..Default::default()
    };
    let mut rng = mc_worldgen::random::LegacyRandom::new(42);
    let mut ctx = LootContext::new(&params, &mut rng, &TestWorld, &res);
    let out = t.get_random_items(&mut ctx);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].item_name(), "minecraft:cobblestone");
}

/// Differential test against the official server (`tools/oracle-c`):
///
/// 1. `cargo test -p mc-server --lib -- --ignored loot_write_spec` writes
///    `run/gameplay-c/loot_spec.json` (every vanilla table with parameters per table type);
/// 2. `tools/oracle-c/run.sh loot run/gameplay-c/loot_spec.json run/gameplay-c/loot_expected.json`;
/// 3. `cargo test -p mc-server --lib -- --ignored loot_differential` compares NBT-exactly.
mod diff {
    use super::*;
    use serde_json::{Value, json};

    fn run_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c")
    }

    fn tool(id: &str, ench: &[(&str, i32)]) -> Value {
        if ench.is_empty() {
            return json!({"id": id, "count": 1});
        }
        let e: serde_json::Map<String, Value> = ench.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
        json!({"id": id, "count": 1, "components": {"minecraft:enchantments": e}})
    }

    /// States to test for a block: the default state plus, per integer property, its maximum,
    /// and both halves / slab double.
    fn states(b: mc_data::Block) -> Vec<String> {
        let mut out = vec![b.default_state().to_string()];
        for p in b.properties() {
            let last = p.values[p.values.len() - 1];
            let interesting = p.values.iter().all(|v| v.parse::<i32>().is_ok()) || matches!(p.name, "half" | "type" | "part");
            if !interesting {
                continue;
            }
            for v in p.values {
                if (*v == last || matches!(p.name, "half" | "type" | "part"))
                    && let Some(s) = b.default_state().with(p.name, v)
                {
                    let st = s.to_string();
                    if !out.contains(&st) {
                        out.push(st);
                    }
                }
            }
        }
        out.truncate(4);
        out
    }

    pub fn build_spec(res: &Resources) -> Vec<Value> {
        let mut ids: Vec<&String> = res.loot.tables.keys().collect();
        ids.sort();
        let tools = [
            Value::Null,
            tool("minecraft:diamond_pickaxe", &[]),
            tool("minecraft:diamond_pickaxe", &[("minecraft:fortune", 3)]),
            tool("minecraft:diamond_pickaxe", &[("minecraft:silk_touch", 1)]),
            tool("minecraft:shears", &[]),
            tool("minecraft:diamond_hoe", &[("minecraft:fortune", 2)]),
        ];
        let mut block_of: HashMap<String, mc_data::Block> = HashMap::new();
        for id in 0..mc_data::Block::COUNT as u16 {
            let b = mc_data::Block(id);
            if let Some(t) = block_tables::loot_table_of(b) {
                block_of.entry(t).or_insert(b);
            }
        }
        let mut cases = Vec::new();
        let mut seed: i64 = 1;
        let mut next_seed = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed | 1
        };
        for id in ids {
            let t = &res.loot.tables[id];
            match t.param_set.as_str() {
                "minecraft:block" => {
                    let Some(b) = block_of.get(id.as_str()) else { continue };
                    for st in states(*b) {
                        for tl in &tools {
                            for _ in 0..2 {
                                let mut c = json!({"table": id, "seed": next_seed(), "block_state": st});
                                c["tool"] = if tl.is_null() { json!({"id": "minecraft:air"}) } else { tl.clone() };
                                if tl.is_null() {
                                    c.as_object_mut().unwrap().remove("tool");
                                    c["tool_empty"] = json!(true);
                                }
                                cases.push(c);
                            }
                        }
                        cases.push(json!({"table": id, "seed": next_seed(), "block_state": st, "tool": tools[1], "explosion_radius": 4.0}));
                    }
                }
                "minecraft:chest" => {
                    for _ in 0..6 {
                        cases.push(json!({"table": id, "seed": next_seed()}));
                    }
                    for _ in 0..3 {
                        cases.push(json!({"table": id, "seed": next_seed(), "fill": 27}));
                    }
                }
                "minecraft:entity" => {
                    let ty = id.strip_prefix("minecraft:entities/").unwrap_or("").split('/').next().unwrap_or("");
                    let ty = format!("minecraft:{ty}");
                    // players cannot be created stand-alone by the oracle
                    if !mc_data::EntityKind::from_name(&ty).is_some_and(|k| k.properties().summonable) {
                        continue;
                    }
                    for k in 0..6 {
                        let mut c = json!({"table": id, "seed": next_seed(), "this_entity": {"type": ty}});
                        if k >= 2 {
                            let sword = if k >= 4 {
                                tool("minecraft:diamond_sword", &[("minecraft:looting", 3)])
                            } else {
                                tool("minecraft:diamond_sword", &[])
                            };
                            c["killer"] = json!({"mainhand": sword});
                        }
                        if k % 2 == 1 {
                            c["this_entity"]["fire_ticks"] = json!(100);
                        }
                        cases.push(c);
                    }
                }
                "minecraft:fishing" => {
                    for _ in 0..12 {
                        cases.push(json!({"table": id, "seed": next_seed(), "tool": tool("minecraft:fishing_rod", &[])}));
                    }
                }
                _ => {}
            }
        }
        // the oracle needs an explicit empty tool
        for c in &mut cases {
            if c.get("tool_empty").is_some() {
                c.as_object_mut().unwrap().remove("tool_empty");
                c["tool"] = json!({"id": "minecraft:stone", "count": 0});
            }
        }
        cases
    }

    #[test]
    #[ignore]
    fn loot_write_spec() {
        let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        let spec = build_spec(&res);
        std::fs::create_dir_all(run_dir()).unwrap();
        std::fs::write(run_dir().join("loot_spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
        eprintln!("{} cases", spec.len());
    }

    fn item_from_json(v: &Value) -> ItemStack {
        if v.get("count").and_then(|c| c.as_i64()) == Some(0) {
            return ItemStack::EMPTY;
        }
        match crate::item::json_nbt::json_to_nbt(v) {
            Tag::Compound(c) => ItemStack::from_nbt(&c).unwrap_or(ItemStack::EMPTY),
            _ => ItemStack::EMPTY,
        }
    }

    fn killer(mainhand: ItemStack) -> crate::predicate::entity::EntitySnapshot {
        crate::predicate::entity::EntitySnapshot {
            type_name: "minecraft:player".into(),
            name: "Oracle".into(),
            uuid: uuid::Uuid::new_v3(&uuid::Uuid::NAMESPACE_OID, b"Oracle"),
            pos: Vec3::new(0.5, 100.5, 0.5),
            living: Some(crate::predicate::entity::LivingSnapshot { equipment: vec![("mainhand", mainhand)], ..Default::default() }),
            player: Some(crate::predicate::entity::PlayerSnapshot {
                game_mode: "survival",
                food: 20,
                saturation: 5.0,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    pub fn eval_case(res: &Resources, c: &Value, entity_nbt: Option<&str>) -> Vec<Option<Compound>> {
        let table = res.loot.tables.get(c["table"].as_str().unwrap()).unwrap().clone();
        let origin = Vec3::new(0.5, 100.5, 0.5);
        let mut p = LootParams { origin: Some(origin), ..Default::default() };
        if let Some(t) = c.get("tool") {
            p.tool = Some(item_from_json(t));
        }
        if let Some(s) = c.get("block_state").and_then(|s| s.as_str()) {
            p.block_state = BlockState::parse(s);
        }
        if let Some(r) = c.get("explosion_radius").and_then(|r| r.as_f64()) {
            p.explosion_radius = Some(r as f32);
        }
        if let Some(te) = c.get("this_entity") {
            let ty = te["type"].as_str().unwrap();
            let nbt = entity_nbt.and_then(|s| mc_nbt::parse_snbt(s).ok()).and_then(|t| t.as_compound().cloned()).unwrap_or_default();
            let snap = world::snapshot_from_nbt(ty, nbt, origin);
            p.this_entity = Some(Arc::new(snap));
            if let Some(k) = c.get("killer") {
                let kp = Arc::new(killer(item_from_json(&k["mainhand"])));
                p.attacking_entity = Some(kp.clone());
                p.direct_attacking_entity = Some(kp.clone());
                p.last_damage_player = Some(kp.clone());
                p.damage_source = Some(DamageSourceSnapshot {
                    damage_type: "minecraft:player_attack".into(),
                    direct: Some(Box::new((*kp).clone())),
                    causing: Some(Box::new((*kp).clone())),
                });
            } else {
                p.damage_source = Some(DamageSourceSnapshot { damage_type: "minecraft:generic".into(), ..Default::default() });
            }
        }
        let seed = c["seed"].as_i64().unwrap();
        let mut rng = mc_worldgen::random::LegacyRandom::new(seed);
        let mut ctx = LootContext::new(&p, &mut rng, &TestWorld, res);
        if let Some(n) = c.get("fill").and_then(|f| f.as_u64()) {
            let mut items = vec![ItemStack::EMPTY; n as usize];
            table.fill(&mut ctx, &mut items);
            return items.iter().map(|s| s.to_nbt()).collect();
        }
        table.get_random_items(&mut ctx).iter().map(|s| s.to_nbt()).collect()
    }

    #[test]
    #[ignore]
    fn loot_differential() {
        let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        let spec: Vec<Value> =
            serde_json::from_slice(&std::fs::read(run_dir().join("loot_spec.json")).expect("run loot_write_spec")).unwrap();
        let expected: Vec<Value> =
            serde_json::from_slice(&std::fs::read(run_dir().join("loot_expected.json")).expect("run the oracle")).unwrap();
        assert_eq!(spec.len(), expected.len());
        let (mut ok, mut bad) = (0usize, 0usize);
        let mut by_table: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
        let mut shown = 0;
        for (c, e) in spec.iter().zip(&expected) {
            let want: Vec<Option<Compound>> = e["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().map(|s| mc_nbt::parse_snbt(s).unwrap().as_compound().cloned().unwrap()))
                .collect();
            let got = eval_case(&res, c, e["entity"].as_str());
            let entry = by_table.entry(c["table"].as_str().unwrap().to_owned()).or_default();
            if got == want {
                ok += 1;
                entry.0 += 1;
            } else {
                bad += 1;
                entry.1 += 1;
                if shown < 25 {
                    shown += 1;
                    let f = |v: &Vec<Option<Compound>>| {
                        v.iter()
                            .map(|x| x.as_ref().map(|c| mc_nbt::to_snbt(&Tag::Compound(c.clone()))).unwrap_or("-".into()))
                            .collect::<Vec<_>>()
                    };
                    eprintln!("MISMATCH {}\n  want {:?}\n  got  {:?}", c, f(&want), f(&got));
                }
            }
        }
        let tables_ok = by_table.values().filter(|(_, b)| *b == 0).count();
        eprintln!("loot differential: {ok}/{} cases equal ({bad} differ); {tables_ok}/{} tables fully equal", ok + bad, by_table.len());
        for (t, (_, b)) in by_table.iter().filter(|(_, (_, b))| *b > 0).take(60) {
            eprintln!("  differs: {t} ({b} cases)");
        }
        assert_eq!(bad, 0, "loot differential mismatches");
    }
}
