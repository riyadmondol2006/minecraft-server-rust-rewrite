//! Regression records with expected outputs produced by the official 26.3 DataFixer
//! (`fixtures/expected.txt`, regenerate with `probe <work> --fixtures fixtures/inputs.txt
//! fixtures/expected.txt`).

use mc_datafix::{ChunkContext, DataKind, SavedData, TypeRef, Value, upgrade};

fn kind(r: &str) -> DataKind {
    match r {
        "CHUNK" => DataKind::Chunk(ChunkContext::overworld()),
        "ENTITY_CHUNK" => DataKind::Entities,
        "POI_CHUNK" => DataKind::Poi,
        "PLAYER" => DataKind::Player,
        "LEVEL" => DataKind::Level,
        "STRUCTURE" => DataKind::StructureTemplate,
        "SAVED_DATA_SCOREBOARD" => DataKind::SavedData(SavedData::Scoreboard),
        "SAVED_DATA_MAP_DATA" => DataKind::SavedData(SavedData::MapData),
        "SAVED_DATA_RAIDS" => DataKind::SavedData(SavedData::Raids),
        "SAVED_DATA_TICKETS" => DataKind::SavedData(SavedData::Tickets),
        "ITEM_STACK" => DataKind::Raw(TypeRef::ItemStack),
        other => panic!("fixture kind {other}"),
    }
}

fn parse(s: &str) -> mc_nbt::Compound {
    match mc_nbt::parse_snbt(s).unwrap_or_else(|e| panic!("{e}: {s}")) {
        mc_nbt::Tag::Compound(c) => c,
        _ => panic!("not a compound: {s}"),
    }
}

#[test]
fn vanilla_fixtures() {
    let text = include_str!("fixtures/expected.txt");
    let mut n = 0;
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 4, "bad fixture line {line}");
        let (r, v, input, expected) = (cols[0], cols[1].parse::<i32>().unwrap(), cols[2], cols[3]);
        let mut ours = Value::Compound(Value::from_compound(upgrade(kind(r), parse(input), v).unwrap_or_else(|e| panic!("{r} {v}: {e}"))));
        ours.remove("DataVersion");
        let want = Value::Compound(Value::from_compound(parse(expected)));
        assert!(
            ours.same(&want),
            "{r} {v} {input}\n ours:    {}\n vanilla: {expected}",
            mc_nbt::to_snbt(&ours.to_tag())
        );
        n += 1;
    }
    assert!(n >= 35, "only {n} fixtures");
}

#[test]
fn unsupported_and_newer_versions_are_refused() {
    let c = parse(r#"{DataVersion:2730,Level:{}}"#);
    assert!(matches!(upgrade(DataKind::Chunk(ChunkContext::overworld()), c.clone(), 2730), Err(mc_datafix::Error::Unsupported { .. })));
    assert!(matches!(upgrade(DataKind::Chunk(ChunkContext::overworld()), c, 6000), Err(mc_datafix::Error::Newer { .. })));
}

#[test]
fn current_version_is_untouched() {
    let c = parse(r#"{DataVersion:5023,Entities:[{id:"minecraft:pig"}],Position:[I;0,0]}"#);
    let out = upgrade(DataKind::Entities, c.clone(), 5023).unwrap();
    assert!(Value::Compound(Value::from_compound(out)).same(&Value::Compound(Value::from_compound(c))));
}

#[test]
fn malformed_optional_fields_do_not_fail_the_record() {
    // DFU `optional` fields that fail to decode fall back to "absent" (kept as untyped data)
    let c = parse(r#"{sections:[],block_entities:"not a list",Status:"minecraft:full",xPos:0,zPos:0}"#);
    let out = upgrade(DataKind::Chunk(ChunkContext::overworld()), c, 3000).unwrap();
    assert!(matches!(out.get("block_entities"), Some(mc_nbt::Tag::String(_))));
}

#[test]
fn vanilla_json_fixtures() {
    use mc_datafix::text::{Json, parse_strict, to_stable_string};
    let strip = |mut j: Json| {
        if let Json::Object(m) = &mut j {
            m.retain(|(k, _)| k != "DataVersion");
        }
        to_stable_string(&j)
    };
    let mut n = 0;
    for line in include_str!("fixtures/json_expected.txt").lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 3, "bad fixture line {line}");
        let kind = match cols[0] {
            "STATS" => DataKind::Stats,
            "ADVANCEMENTS" => DataKind::Advancements,
            other => panic!("fixture kind {other}"),
        };
        let ours = mc_datafix::upgrade_json(kind, cols[1]).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert_eq!(ours.get("DataVersion").and_then(|v| match v {
            Json::Number(n) => n.parse::<i32>().ok(),
            _ => None,
        }), Some(mc_datafix::CURRENT_VERSION));
        assert_eq!(strip(ours), strip(parse_strict(cols[2]).unwrap()), "{}", cols[1]);
        n += 1;
    }
    assert!(n >= 4);
}

#[test]
fn json_without_data_version_is_refused() {
    // vanilla assumes 1343 (pre-1.13), which this crate does not upgrade
    let r = mc_datafix::upgrade_json(DataKind::Stats, r#"{"stats":{}}"#);
    assert!(matches!(r, Err(mc_datafix::Error::Unsupported { from: 1343, .. })));
    assert!(mc_datafix::upgrade_json(DataKind::Stats, "{\"stats\":").is_err());
    assert!(mc_datafix::upgrade_json(DataKind::Player, "{}").is_err());
}
