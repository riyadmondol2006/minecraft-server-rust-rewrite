//! World creation and whole-world settings load/save.
//!
//! `create_new_world` writes what the vanilla dedicated server would hold for a fresh world
//! (`Main.createNewWorldData`): `level.dat`, `data/minecraft/world_gen_settings.dat`,
//! `data/minecraft/game_rules.dat` and optionally weather, clocks and world borders. The world is
//! left `initialized: false`, so the server picks the spawn point itself on first start.
use crate::gamerules::{GameRules, RuleValue};
use crate::level::*;
use crate::saved::*;
use crate::seed::SeedInput;
use crate::worldgen::*;
use crate::{Error, LevelData, Result, invalid, read_gzip_nbt};
use mc_registry::ResourceSource;
use serde_json::Value;
use std::path::Path;

/// `WorldPresets` ids selectable at world creation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldPreset {
    Normal,
    Flat,
    LargeBiomes,
    Amplified,
    SingleBiomeSurface,
    Debug,
    /// Any `worldgen/world_preset` id found in the supplied resources.
    Custom(String),
}
impl WorldPreset {
    pub fn id(&self) -> String {
        match self {
            WorldPreset::Normal => "minecraft:normal".into(),
            WorldPreset::Flat => "minecraft:flat".into(),
            WorldPreset::LargeBiomes => "minecraft:large_biomes".into(),
            WorldPreset::Amplified => "minecraft:amplified".into(),
            WorldPreset::SingleBiomeSurface => "minecraft:single_biome_surface".into(),
            WorldPreset::Debug => "minecraft:debug_all_block_states".into(),
            WorldPreset::Custom(s) => s.clone(),
        }
    }
    /// Parse a `level-type` value (`WorldDimensionData.create`: lowercase id, with the legacy
    /// names `default` and `largebiomes`).
    pub fn from_level_type(level_type: &str) -> WorldPreset {
        let t = level_type.to_lowercase();
        match t.as_str() {
            "default" | "minecraft:normal" | "normal" => WorldPreset::Normal,
            "largebiomes" | "minecraft:large_biomes" | "large_biomes" => WorldPreset::LargeBiomes,
            "minecraft:flat" | "flat" => WorldPreset::Flat,
            "minecraft:amplified" | "amplified" => WorldPreset::Amplified,
            "minecraft:single_biome_surface" | "single_biome_surface" => WorldPreset::SingleBiomeSurface,
            "minecraft:debug_all_block_states" | "debug_all_block_states" | "debug" => WorldPreset::Debug,
            other => match normalize_id(other) {
                Ok(id) => WorldPreset::Custom(id),
                Err(_) => WorldPreset::Normal,
            },
        }
    }
}

fn named(t: &str) -> Ref {
    Ref::named(t)
}
fn nether() -> LevelStem {
    LevelStem {
        dimension_type: named("minecraft:the_nether"),
        generator: Generator::Noise {
            biome_source: BiomeSource::MultiNoisePreset("minecraft:nether".into()),
            settings: named("minecraft:nether"),
        },
    }
}
fn end() -> LevelStem {
    LevelStem {
        dimension_type: named("minecraft:the_end"),
        generator: Generator::Noise { biome_source: BiomeSource::TheEnd, settings: named("minecraft:end") },
    }
}
fn overworld(biome: BiomeSource, settings: &str) -> LevelStem {
    LevelStem {
        dimension_type: named("minecraft:overworld"),
        generator: Generator::Noise { biome_source: biome, settings: named(settings) },
    }
}

/// The default flat world (`WorldPresets.createFlatWorldDimensions`): bedrock, 2 dirt, grass in plains.
pub fn default_flat_settings() -> FlatSettings {
    FlatSettings {
        structure_overrides: Some(HolderSet::Direct(vec!["minecraft:strongholds".into(), "minecraft:villages".into()])),
        layers: vec![
            FlatLayer { block: "minecraft:bedrock".into(), height: 1 },
            FlatLayer { block: "minecraft:dirt".into(), height: 2 },
            FlatLayer { block: "minecraft:grass_block".into(), height: 1 },
        ],
        lakes: false,
        features: false,
        biome: named("minecraft:plains"),
    }
}

/// Built-in definitions of the six standard presets (verified equal to the vanilla jar's
/// `world_preset` JSON by the `vanilla` integration test).
pub fn builtin_preset(p: &WorldPreset) -> Option<WorldDimensions> {
    let overworld_noise = || BiomeSource::MultiNoisePreset("minecraft:overworld".into());
    let ow = match p {
        WorldPreset::Normal => overworld(overworld_noise(), "minecraft:overworld"),
        WorldPreset::LargeBiomes => overworld(overworld_noise(), "minecraft:large_biomes"),
        WorldPreset::Amplified => overworld(overworld_noise(), "minecraft:amplified"),
        WorldPreset::SingleBiomeSurface => overworld(BiomeSource::Fixed(named("minecraft:plains")), "minecraft:overworld"),
        WorldPreset::Flat => LevelStem { dimension_type: named("minecraft:overworld"), generator: Generator::Flat(default_flat_settings()) },
        WorldPreset::Debug => LevelStem { dimension_type: named("minecraft:overworld"), generator: Generator::Debug },
        WorldPreset::Custom(_) => return None,
    };
    WorldDimensions::new(vec![(OVERWORLD.into(), ow), (THE_NETHER.into(), nether()), (THE_END.into(), end())]).ok()
}

/// Load a preset's dimensions from data-pack resources (`worldgen/world_preset/<id>.json`).
pub fn preset_from_resources(res: &dyn ResourceSource, p: &WorldPreset) -> Result<WorldDimensions> {
    let id = normalize_id(&p.id())?;
    let (ns, path) = id.split_once(':').ok_or_else(|| invalid("malformed preset id"))?;
    let json = res
        .read_json(&format!("data/{ns}/worldgen/world_preset/{path}.json"))
        .ok_or_else(|| invalid(format!("world preset {id} not found")))?;
    WorldDimensions::from_preset_json(&json)
}

/// Options for `create_new_world` (defaults = a fresh `server.properties`).
#[derive(Clone, Debug)]
pub struct NewWorldOptions {
    pub level_name: String,
    pub seed: SeedInput,
    pub preset: WorldPreset,
    /// `generator-settings`: FlatLevelGeneratorSettings JSON, used with the flat preset only.
    pub generator_settings_json: Option<String>,
    pub generate_structures: bool,
    pub bonus_chest: bool,
    pub hardcore: bool,
    pub difficulty: Difficulty,
    pub difficulty_locked: bool,
    pub game_mode: GameType,
    pub allow_commands: bool,
    /// Datapack selection; `None` = enabled `[vanilla]`, disabled the built-in feature packs.
    pub data_packs: Option<DataPackConfig>,
    /// Feature flags to enable; `None` = derived from the built-in packs that are enabled.
    pub enabled_features: Option<Vec<String>>,
    pub game_rules: Vec<(String, RuleValue)>,
    pub spawn: Option<RespawnData>,
    pub game_time: i64,
    /// Overworld clock ticks; writes `world_clocks.dat` when set.
    pub day_time: Option<i64>,
    pub weather: Option<Weather>,
    /// Per dimension world border; writes `world_border.dat` for each.
    pub world_borders: Vec<(String, WorldBorderSettings)>,
    pub overwrite: bool,
}
impl Default for NewWorldOptions {
    fn default() -> Self {
        Self {
            level_name: "world".into(),
            seed: SeedInput::Random,
            preset: WorldPreset::Normal,
            generator_settings_json: None,
            generate_structures: true,
            bonus_chest: false,
            hardcore: false,
            difficulty: Difficulty::Easy,
            difficulty_locked: false,
            game_mode: GameType::Survival,
            allow_commands: false,
            data_packs: None,
            enabled_features: None,
            game_rules: vec![],
            spawn: None,
            game_time: 0,
            day_time: None,
            weather: None,
            world_borders: vec![],
            overwrite: false,
        }
    }
}

/// What `create_new_world` decided (seed resolved, files written).
#[derive(Clone, Debug)]
pub struct CreatedWorld {
    pub seed: i64,
    pub settings: WorldSettings,
}

/// Complete typed settings of a world folder.
#[derive(Clone, Debug)]
pub struct WorldSettings {
    pub level: LevelSettings,
    pub world_gen: WorldGenSettings,
    pub game_rules: GameRules,
    pub weather: Option<Weather>,
    pub clocks: Option<WorldClocks>,
    /// Dimensions that have a `world_border.dat`.
    pub borders: Vec<(String, WorldBorderSettings)>,
    /// Unmodeled keys of `level.dat`'s `Data`, rewritten untouched by `save`.
    level_root: Option<LevelData>,
}

/// `NotFound` I/O errors become `None`; everything else propagates.
fn optional<T>(r: Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl WorldSettings {
    /// Read `level.dat`, `world_gen_settings.dat`, `game_rules.dat` and, when present,
    /// weather, world clocks and each dimension's world border.
    pub fn load(world: &Path) -> Result<Self> {
        let level_root = LevelData::read(world)?;
        let level = level_root.settings()?;
        let gen_file = global_data_path(world, "minecraft:world_gen_settings")?;
        let world_gen = WorldGenSettings::from_nbt(&read_saved_data(&gen_file)?)?;
        let game_rules = match read_saved_data(&global_data_path(world, "minecraft:game_rules")?) {
            Ok(d) => GameRules::from_nbt(&d, &level.enabled_features)?,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => GameRules::new(&level.enabled_features),
            Err(e) => return Err(e),
        };
        let weather = optional(Weather::read(world))?;
        let clocks = optional(WorldClocks::read(world))?;
        let mut borders = Vec::new();
        for (dim, _) in &world_gen.dimensions.dimensions {
            if let Some(b) = optional(WorldBorderSettings::read(world, dim))? {
                borders.push((dim.clone(), b));
            }
        }
        Ok(Self { level, world_gen, game_rules, weather, clocks, borders, level_root: Some(level_root) })
    }

    /// Write all held settings (level.dat keeps its backup behavior and unknown keys).
    pub fn save(&self, world: &Path, sync: bool) -> Result<()> {
        let mut level = self.level_root.clone().unwrap_or_else(|| LevelData::from_settings(&self.level));
        level.set_settings(&self.level)?;
        level.write(world, sync)?;
        write_saved_data(&global_data_path(world, "minecraft:world_gen_settings")?, &self.world_gen.to_nbt(), sync)?;
        write_saved_data(&global_data_path(world, "minecraft:game_rules")?, &self.game_rules.to_nbt(), sync)?;
        if let Some(w) = &self.weather {
            w.write(world, sync)?;
        }
        if let Some(c) = &self.clocks {
            c.write(world, sync)?;
        }
        for (dim, b) in &self.borders {
            b.write(world, dim, sync)?;
        }
        Ok(())
    }
}

/// Feature flags enabled by the built-in vanilla feature packs that are listed as enabled.
/// vanilla: built-in `datapacks/<id>` packs whose pack.mcmeta `features.enabled` adds the flag of
/// the same name.
pub fn features_for_packs(enabled_packs: &[String]) -> Vec<String> {
    let mut out = default_features();
    for p in enabled_packs {
        let id = format!("minecraft:{}", p.strip_prefix("minecraft:").unwrap_or(p));
        if matches!(
            id.as_str(),
            "minecraft:trade_rebalance" | "minecraft:redstone_experiments" | "minecraft:minecart_improvements"
        ) && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Create a world folder at `dir` with exactly the settings in `opts` and return what was
/// written. `resources` (the vanilla pack, possibly with data packs on top) supplies world presets
/// and the built-in feature packs; with `None` the built-in definitions of the standard presets
/// and the three vanilla feature packs are assumed.
pub fn create_new_world(dir: &Path, opts: &NewWorldOptions, resources: Option<std::sync::Arc<dyn ResourceSource>>) -> Result<CreatedWorld> {
    if dir.join("level.dat").exists() && !opts.overwrite {
        return Err(invalid(format!("{} already contains a world", dir.display())));
    }
    let mut dimensions = match (resources.as_ref(), &opts.preset) {
        (Some(r), p) => preset_from_resources(r.as_ref(), p)?,
        (None, p) => builtin_preset(p).ok_or_else(|| Error::Unsupported(format!("preset {} needs data-pack resources", p.id())))?,
    };
    if let Some(json) = opts.generator_settings_json.as_deref().filter(|j| !j.trim().is_empty()) {
        if opts.preset == WorldPreset::Flat {
            let v: Value = serde_json::from_str(json).map_err(|e| invalid(format!("generator-settings: {e}")))?;
            dimensions.set_overworld_generator(Generator::Flat(FlatSettings::from_json(&v)?));
        } else if json.trim() != "{}" {
            return Err(invalid("generator settings are only used with the flat preset"));
        }
    }
    let seed = opts.seed.resolve();
    let world_gen = WorldGenSettings {
        options: WorldOptions { seed, generate_structures: opts.generate_structures, bonus_chest: opts.bonus_chest, legacy_custom_options: None },
        dimensions,
    };
    let (data_packs, enabled_features) = match (resources.as_ref(), &opts.data_packs) {
        // With the vanilla resources the pack selection is computed like the server does for a
        // new world (`configurePackRepository` in init mode).
        (Some(r), requested) if opts.enabled_features.is_none() => {
            let initial = requested.clone().unwrap_or_default();
            let mut repo = mc_registry::PackRepository::new(r.clone(), Some(&dir.join("datapacks"))).map_err(|e| invalid(e.0))?;
            let cfg = repo.configure(
                &mc_registry::WorldDataConfig {
                    enabled: initial.enabled,
                    disabled: initial.disabled,
                    features: mc_registry::FeatureSet::VANILLA,
                },
                true,
                false,
            );
            (DataPackConfig { enabled: cfg.enabled, disabled: cfg.disabled }, cfg.features.names())
        }
        _ => {
            let data_packs = opts.data_packs.clone().unwrap_or_else(|| DataPackConfig {
                enabled: vec!["vanilla".into()],
                disabled: vec!["minecart_improvements".into(), "redstone_experiments".into(), "trade_rebalance".into()],
            });
            let features = opts.enabled_features.clone().unwrap_or_else(|| features_for_packs(&data_packs.enabled));
            (data_packs, features)
        }
    };
    let mut game_rules = GameRules::new(&enabled_features);
    for (name, v) in &opts.game_rules {
        game_rules.set(name, *v)?;
    }
    let level = LevelSettings {
        level_name: opts.level_name.clone(),
        game_type: opts.game_mode,
        difficulty: DifficultySettings { difficulty: opts.difficulty, hardcore: opts.hardcore, locked: opts.difficulty_locked },
        allow_commands: opts.allow_commands,
        data_packs,
        enabled_features,
        spawn: opts.spawn.clone().unwrap_or_default(),
        game_time: opts.game_time,
        last_played: now_millis(),
        version_history: vec![],
        server_brands: vec![],
        was_modded: false,
        removed_features: vec![],
        // a spawn given explicitly is final; otherwise the server places it on first start
        initialized: opts.spawn.is_some(),
        singleplayer_uuid: None,
    };
    let clocks = opts.day_time.map(|t| {
        let mut c = WorldClocks::default();
        c.set("minecraft:overworld", ClockState::new(t));
        c
    });
    let settings = WorldSettings {
        level,
        world_gen,
        game_rules,
        weather: opts.weather.clone(),
        clocks,
        borders: opts.world_borders.clone(),
        level_root: None,
    };
    std::fs::create_dir_all(dir)?;
    settings.save(dir, true)?;
    // sanity: the files we wrote parse back identically
    debug_assert!(read_gzip_nbt(dir.join("level.dat")).is_ok());
    Ok(CreatedWorld { seed, settings })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("mcrs-newworld-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }
    #[test]
    fn create_and_reload_all_builtin_presets() {
        for (i, preset) in [
            WorldPreset::Normal,
            WorldPreset::Flat,
            WorldPreset::LargeBiomes,
            WorldPreset::Amplified,
            WorldPreset::SingleBiomeSurface,
            WorldPreset::Debug,
        ]
        .into_iter()
        .enumerate()
        {
            let d = tmp(&format!("p{i}"));
            let o = NewWorldOptions { preset: preset.clone(), seed: SeedInput::Numeric(i as i64 * 1000 - 5), hardcore: i % 2 == 0, ..Default::default() };
            let c = create_new_world(&d, &o, None).unwrap();
            let back = WorldSettings::load(&d).unwrap();
            assert_eq!(back.world_gen, c.settings.world_gen);
            assert_eq!(back.world_gen.options.seed, i as i64 * 1000 - 5);
            assert_eq!(back.level.difficulty.hardcore, i % 2 == 0);
            assert!(!back.level.initialized);
            assert_eq!(back.world_gen.dimensions.is_flat(), preset == WorldPreset::Flat);
            assert_eq!(back.world_gen.dimensions.is_debug(), preset == WorldPreset::Debug);
            assert!(create_new_world(&d, &o, None).is_err(), "refuses to overwrite");
            std::fs::remove_dir_all(d).unwrap();
        }
    }
    #[test]
    fn text_seed_and_flat_settings() {
        let d = tmp("flat");
        let o = NewWorldOptions {
            seed: SeedInput::Text("hello".into()),
            preset: WorldPreset::Flat,
            generator_settings_json: Some(
                r##"{"biome":"desert","lakes":true,"features":true,"structure_overrides":"#minecraft:villages","layers":[{"block":"stone","height":10},{"block":"minecraft:grass_block","height":1}]}"##.into(),
            ),
            ..Default::default()
        };
        let c = create_new_world(&d, &o, None).unwrap();
        assert_eq!(c.seed, 99_162_322);
        let back = WorldSettings::load(&d).unwrap();
        match &back.world_gen.dimensions.overworld().unwrap().generator {
            Generator::Flat(f) => {
                assert_eq!(f.biome, Ref::named("minecraft:desert"));
                assert!(f.lakes && f.features);
                assert_eq!(f.structure_overrides, Some(HolderSet::Tag("minecraft:villages".into())));
                assert_eq!(f.layers[0], FlatLayer { block: "minecraft:stone".into(), height: 10 });
            }
            g => panic!("{g:?}"),
        }
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn invalid_flat_settings_rejected() {
        let d = tmp("badflat");
        for json in [
            r#"{}"#,
            r#"{"layers":[{"block":"minecraft:nope","height":1}]}"#,
            r#"{"layers":[{"block":"minecraft:stone","height":4065}]}"#,
            r#"{"layers":[{"block":"minecraft:stone","height":4000},{"block":"minecraft:stone","height":100}]}"#,
            r#"{"layers":[{"block":"minecraft:stone","height":-1}]}"#,
        ] {
            let o = NewWorldOptions { preset: WorldPreset::Flat, generator_settings_json: Some(json.into()), ..Default::default() };
            assert!(create_new_world(&d, &o, None).is_err(), "{json}");
        }
        assert!(!d.join("level.dat").exists());
        let o = NewWorldOptions { generator_settings_json: Some(r#"{"layers":[]}"#.into()), ..Default::default() };
        assert!(create_new_world(&d, &o, None).is_err());
    }
    #[test]
    fn rules_time_weather_border() {
        let d = tmp("misc");
        let o = NewWorldOptions {
            game_rules: vec![("minecraft:keep_inventory".into(), RuleValue::Bool(true)), ("random_tick_speed".into(), RuleValue::Int(7))],
            day_time: Some(13000),
            game_time: 99,
            weather: Some(Weather { raining: true, rain_time: 1000, ..Default::default() }),
            world_borders: vec![("minecraft:overworld".into(), WorldBorderSettings { size: 1000.0, lerp_target: 1000.0, ..Default::default() })],
            spawn: Some(RespawnData { pos: [5, 70, -5], ..Default::default() }),
            ..Default::default()
        };
        create_new_world(&d, &o, None).unwrap();
        let s = WorldSettings::load(&d).unwrap();
        assert_eq!(s.game_rules.get_bool("keep_inventory"), Some(true));
        assert_eq!(s.game_rules.get_int("random_tick_speed"), Some(7));
        assert_eq!(s.clocks.as_ref().unwrap().overworld_ticks(), Some(13000));
        assert_eq!(s.level.game_time, 99);
        assert!(s.weather.unwrap().raining);
        assert_eq!(s.borders.len(), 1);
        assert!(s.level.initialized);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn bad_rule_rejected_and_features() {
        let d = tmp("badrule");
        let o = NewWorldOptions { game_rules: vec![("random_tick_speed".into(), RuleValue::Int(-3))], ..Default::default() };
        assert!(create_new_world(&d, &o, None).is_err());
        let o = NewWorldOptions {
            data_packs: Some(DataPackConfig { enabled: vec!["vanilla".into(), "minecart_improvements".into()], disabled: vec![] }),
            game_rules: vec![("max_minecart_speed".into(), RuleValue::Int(20))],
            ..Default::default()
        };
        create_new_world(&d, &o, None).unwrap();
        let s = WorldSettings::load(&d).unwrap();
        assert!(s.level.enabled_features.contains(&"minecraft:minecart_improvements".to_string()));
        assert_eq!(s.game_rules.get_int("max_minecart_speed"), Some(20));
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn level_type_names() {
        assert_eq!(WorldPreset::from_level_type("DEFAULT"), WorldPreset::Normal);
        assert_eq!(WorldPreset::from_level_type("largebiomes"), WorldPreset::LargeBiomes);
        assert_eq!(WorldPreset::from_level_type("minecraft:flat"), WorldPreset::Flat);
        assert_eq!(WorldPreset::from_level_type("mypack:custom"), WorldPreset::Custom("mypack:custom".into()));
    }
}
