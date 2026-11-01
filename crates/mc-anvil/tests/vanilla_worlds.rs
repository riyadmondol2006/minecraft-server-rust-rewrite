//! Differential tests against worlds created by the official server (kept in the gitignored
//! `run/storage2/v-<preset>` and `run/storage/vanilla`). Tests skip when the worlds are absent.
use mc_anvil::*;
use mc_nbt::{Compound, Tag};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run")
}
fn worlds() -> Vec<(String, PathBuf, WorldPreset, i64)> {
    let r = root();
    let mut v = vec![];
    for (name, preset, seed) in [
        ("normal", WorldPreset::Normal, 111),
        ("flat", WorldPreset::Flat, 222),
        ("large_biomes", WorldPreset::LargeBiomes, 333),
        ("amplified", WorldPreset::Amplified, 444),
        ("single_biome_surface", WorldPreset::SingleBiomeSurface, 555),
        ("debug", WorldPreset::Debug, 666),
    ] {
        let p = r.join(format!("storage2/v-{name}/world"));
        if p.join("level.dat").exists() {
            v.push((name.to_string(), p, preset, seed));
        }
    }
    let base = r.join("storage/vanilla/world");
    if base.join("level.dat").exists() {
        v.push(("storage-vanilla".into(), base, WorldPreset::Normal, 12345));
    }
    v
}

fn data(p: &Path, id: &str) -> Compound {
    read_saved_data(&global_data_path(p, id).unwrap()).unwrap()
}

#[test]
fn typed_codecs_round_trip_vanilla_files_exactly() {
    let ws = worlds();
    if ws.is_empty() {
        eprintln!("skipped: no vanilla worlds");
        return;
    }
    for (name, p, _, seed) in &ws {
        // world_gen_settings: typed -> NBT is identical to what vanilla wrote
        let raw = data(p, "minecraft:world_gen_settings");
        let typed = WorldGenSettings::from_nbt(&raw).unwrap();
        assert_eq!(typed.to_nbt(), raw, "{name}: world_gen_settings");
        assert_eq!(typed.options.seed, *seed, "{name}");
        // game rules
        let raw = data(p, "minecraft:game_rules");
        let rules = GameRules::from_nbt(&raw, &default_features()).unwrap();
        assert_eq!(rules.to_nbt(), raw, "{name}: game_rules");
        assert_eq!(rules.len(), raw.len());
        // weather / clocks
        let raw = data(p, "minecraft:weather");
        assert_eq!(Weather::from_nbt(&raw).unwrap().to_nbt(), raw, "{name}: weather");
        let raw = data(p, "minecraft:world_clocks");
        assert_eq!(WorldClocks::from_nbt(&raw).unwrap().to_nbt(), raw, "{name}: clocks");
        // world borders in all dimensions
        for dim in ["overworld", "the_nether", "the_end"] {
            let f = dimension_data_path(p, &format!("minecraft:{dim}"), "minecraft:world_border").unwrap();
            let raw = read_saved_data(&f).unwrap();
            assert_eq!(WorldBorderSettings::from_nbt(&raw).unwrap().to_nbt(), raw, "{name}: border {dim}");
        }
        // level.dat: typed write into the original Data reproduces it (modulo identical keys)
        let lv = LevelData::read(p).unwrap();
        let s = lv.settings().unwrap();
        let mut again = lv.data().unwrap().clone();
        s.write_into(&mut again);
        // version_history already ends with 5023 so it is not extended
        assert_eq!(&again, lv.data().unwrap(), "{name}: level.dat");
        // whole-world load
        let w = WorldSettings::load(p).unwrap();
        assert_eq!(w.world_gen.options.seed, *seed);
        assert!(w.weather.is_some() && w.clocks.is_some());
        assert_eq!(w.borders.len(), 3, "{name}");
    }
    eprintln!("round-tripped {} vanilla worlds", ws.len());
}

#[test]
fn created_worlds_match_what_vanilla_creates() {
    let ws = worlds();
    for (name, p, preset, seed) in ws.iter().filter(|w| w.0 != "storage-vanilla") {
        let d = std::env::temp_dir().join(format!("mcrs-diff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // vanilla (flat + `{}` settings) falls back to the preset's own settings; our Flat uses them too
        let o = NewWorldOptions { preset: preset.clone(), seed: SeedInput::Numeric(*seed), ..Default::default() };
        create_new_world(&d, &o, None).unwrap();
        let ours = data(&d, "minecraft:world_gen_settings");
        let theirs = data(p, "minecraft:world_gen_settings");
        assert_eq!(ours, theirs, "{name}: world_gen_settings differs from vanilla");
        // the debug world's runtime init (MinecraftServer.setupDebugLevel) turns advance_weather off
        let mut theirs_rules = data(p, "minecraft:game_rules");
        if *preset == WorldPreset::Debug {
            assert_eq!(theirs_rules.insert("minecraft:advance_weather".into(), Tag::Byte(1)), Some(Tag::Byte(0)));
        }
        assert_eq!(data(&d, "minecraft:game_rules"), theirs_rules, "{name}: game_rules");
        // level.dat: same typed fields except runtime-owned ones
        let a = LevelData::read(&d).unwrap().settings().unwrap();
        let b = LevelData::read(p).unwrap().settings().unwrap();
        assert_eq!(a.level_name, b.level_name);
        assert_eq!(a.difficulty.difficulty, b.difficulty.difficulty);
        assert_eq!(a.data_packs, b.data_packs, "{name}: DataPacks");
        assert_eq!(a.enabled_features, b.enabled_features);
        assert_eq!(a.allow_commands, b.allow_commands);
        assert_eq!(a.game_type, if *preset == WorldPreset::Debug { GameType::Survival } else { b.game_type });
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn builtin_presets_equal_vanilla_jar_presets() {
    let jar = root().join("../reference/generated");
    if !jar.join("data").exists() {
        eprintln!("skipped: no reference data");
        return;
    }
    let src = mc_registry::DirSource::new(jar);
    for p in [
        WorldPreset::Normal,
        WorldPreset::Flat,
        WorldPreset::LargeBiomes,
        WorldPreset::Amplified,
        WorldPreset::SingleBiomeSurface,
        WorldPreset::Debug,
    ] {
        assert_eq!(builtin_preset(&p).unwrap(), preset_from_resources(&src, &p).unwrap(), "{}", p.id());
    }
    // flat_all_dimensions comes from resources only
    let all = preset_from_resources(&src, &WorldPreset::Custom("minecraft:flat_all_dimensions".into())).unwrap();
    assert!(all.dimensions.iter().all(|(_, s)| matches!(s.generator, Generator::Flat(_))));
    let _ = Tag::Byte(0);
}
