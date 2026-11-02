//! World-level saved state in the vanilla 26.3 layout:
//! `level.dat` (Data: DataVersion, LevelName, Time, spawn, difficulty_settings, ...),
//! `data/minecraft/{world_clocks,world_gen_settings,weather,game_rules}.dat`,
//! `players/data/<uuid>.dat`, and region files under `dimensions/<ns>/<name>/region`.

use std::path::{Path, PathBuf};

use mc_nbt::{Compound, List, Tag};
use tracing::warn;

use crate::config::properties::{Difficulty, GameMode};

#[derive(Clone, Debug, PartialEq)]
pub enum RuleValue {
    Bool(bool),
    Int(i32),
}

/// vanilla 26.3 game rules and defaults (as written by the official server to game_rules.dat).
pub const DEFAULT_RULES: &[(&str, RuleValue)] = &[
    ("minecraft:advance_time", RuleValue::Bool(true)),
    ("minecraft:advance_weather", RuleValue::Bool(true)),
    ("minecraft:allow_entering_nether_using_portals", RuleValue::Bool(true)),
    ("minecraft:block_drops", RuleValue::Bool(true)),
    ("minecraft:block_explosion_drop_decay", RuleValue::Bool(true)),
    ("minecraft:command_block_output", RuleValue::Bool(true)),
    ("minecraft:command_blocks_work", RuleValue::Bool(true)),
    ("minecraft:drowning_damage", RuleValue::Bool(true)),
    ("minecraft:elytra_movement_check", RuleValue::Bool(true)),
    ("minecraft:ender_pearls_vanish_on_death", RuleValue::Bool(true)),
    ("minecraft:entity_drops", RuleValue::Bool(true)),
    ("minecraft:fall_damage", RuleValue::Bool(true)),
    ("minecraft:fire_damage", RuleValue::Bool(true)),
    ("minecraft:fire_spread_radius_around_player", RuleValue::Int(128)),
    ("minecraft:forgive_dead_players", RuleValue::Bool(true)),
    ("minecraft:freeze_damage", RuleValue::Bool(true)),
    ("minecraft:global_sound_events", RuleValue::Bool(true)),
    ("minecraft:immediate_respawn", RuleValue::Bool(false)),
    ("minecraft:keep_inventory", RuleValue::Bool(false)),
    ("minecraft:lava_source_conversion", RuleValue::Bool(false)),
    ("minecraft:limited_crafting", RuleValue::Bool(false)),
    ("minecraft:locator_bar", RuleValue::Bool(true)),
    ("minecraft:log_admin_commands", RuleValue::Bool(true)),
    ("minecraft:max_block_modifications", RuleValue::Int(32768)),
    ("minecraft:max_command_forks", RuleValue::Int(65536)),
    ("minecraft:max_command_sequence_length", RuleValue::Int(65536)),
    ("minecraft:max_entity_cramming", RuleValue::Int(24)),
    ("minecraft:max_snow_accumulation_height", RuleValue::Int(1)),
    ("minecraft:mob_drops", RuleValue::Bool(true)),
    ("minecraft:mob_explosion_drop_decay", RuleValue::Bool(true)),
    ("minecraft:mob_griefing", RuleValue::Bool(true)),
    ("minecraft:natural_health_regeneration", RuleValue::Bool(true)),
    ("minecraft:player_movement_check", RuleValue::Bool(true)),
    ("minecraft:players_nether_portal_creative_delay", RuleValue::Int(0)),
    ("minecraft:players_nether_portal_default_delay", RuleValue::Int(80)),
    ("minecraft:players_sleeping_percentage", RuleValue::Int(100)),
    ("minecraft:projectiles_can_break_blocks", RuleValue::Bool(true)),
    ("minecraft:pvp", RuleValue::Bool(true)),
    ("minecraft:raids", RuleValue::Bool(true)),
    ("minecraft:random_tick_speed", RuleValue::Int(3)),
    ("minecraft:reduced_debug_info", RuleValue::Bool(false)),
    ("minecraft:respawn_radius", RuleValue::Int(10)),
    ("minecraft:send_command_feedback", RuleValue::Bool(true)),
    ("minecraft:show_advancement_messages", RuleValue::Bool(true)),
    ("minecraft:show_death_messages", RuleValue::Bool(true)),
    ("minecraft:spawn_mobs", RuleValue::Bool(true)),
    ("minecraft:spawn_monsters", RuleValue::Bool(true)),
    ("minecraft:spawn_patrols", RuleValue::Bool(true)),
    ("minecraft:spawn_phantoms", RuleValue::Bool(true)),
    ("minecraft:spawn_wandering_traders", RuleValue::Bool(true)),
    ("minecraft:spawn_wardens", RuleValue::Bool(true)),
    ("minecraft:spawner_blocks_work", RuleValue::Bool(true)),
    ("minecraft:spectators_generate_chunks", RuleValue::Bool(true)),
    ("minecraft:spread_vines", RuleValue::Bool(true)),
    ("minecraft:tnt_explodes", RuleValue::Bool(true)),
    ("minecraft:tnt_explosion_drop_decay", RuleValue::Bool(false)),
    ("minecraft:universal_anger", RuleValue::Bool(false)),
    ("minecraft:water_source_conversion", RuleValue::Bool(true)),
];

#[derive(Clone, Debug)]
pub struct GameRules {
    pub rules: Vec<(String, RuleValue)>,
}

impl Default for GameRules {
    fn default() -> Self {
        GameRules { rules: DEFAULT_RULES.iter().map(|(k, v)| (k.to_string(), v.clone())).collect() }
    }
}

impl GameRules {
    pub fn get(&self, key: &str) -> Option<&RuleValue> {
        let key = mc_registry::qualified(key);
        self.rules.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
    pub fn bool(&self, key: &str) -> bool {
        matches!(self.get(key), Some(RuleValue::Bool(true)))
    }
    /// Set a rule; the value type must match the rule's type.
    pub fn set(&mut self, key: &str, v: RuleValue) -> Result<(), String> {
        let key = mc_registry::qualified(key);
        let Some(slot) = self.rules.iter_mut().find(|(k, _)| *k == key) else {
            return Err(format!("unknown game rule {key}"));
        };
        if std::mem::discriminant(&slot.1) != std::mem::discriminant(&v) {
            return Err(format!("wrong value type for {key}"));
        }
        slot.1 = v;
        Ok(())
    }
}

/// Global world state (vanilla PrimaryLevelData + ServerClockManager + WeatherData + rules).
#[derive(Clone, Debug)]
pub struct WorldState {
    pub level_name: String,
    pub seed: i64,
    pub game_time: i64,
    /// (clock name, total ticks)
    pub clocks: Vec<(String, i64)>,
    pub spawn: (i32, i32, i32),
    pub spawn_yaw: f32,
    pub spawn_pitch: f32,
    pub difficulty: Difficulty,
    pub difficulty_locked: bool,
    pub hardcore: bool,
    pub default_game_mode: GameMode,
    pub rules: GameRules,
    pub generator: GeneratorSettings,
    pub generate_structures: bool,
    /// vanilla `WorldOptions.generateBonusChest` (`world_gen_settings.dat` `bonus_chest`).
    pub bonus_chest: bool,
    /// Raw `level.dat` Data compound of an existing world (unmodelled keys are preserved).
    pub raw_level: Compound,
    pub initialized: bool,
    /// vanilla `WeatherData` (data/minecraft/weather.dat)
    pub weather: Weather,
    /// vanilla FeatureFlags.REDSTONE_EXPERIMENTS enabled (level.dat `enabled_features` or the
    /// `redstone_experiments` data pack).
    pub redstone_experiments: bool,
    /// vanilla `ServerTickRateManager` (`/tick`; agent B, `ticks.rs`). Not persisted (vanilla
    /// neither).
    pub tick_rate: crate::ticks::TickRateManager,
}

/// vanilla `WeatherData`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weather {
    pub clear_weather_time: i32,
    pub rain_time: i32,
    pub thunder_time: i32,
    pub raining: bool,
    pub thundering: bool,
}

impl Weather {
    fn from_nbt(c: &Compound) -> Weather {
        let i = |k: &str| c.get(k).and_then(|v| v.as_i32()).unwrap_or(0);
        let b = |k: &str| c.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        Weather {
            clear_weather_time: i("clear_weather_time"),
            rain_time: i("rain_time"),
            thunder_time: i("thunder_time"),
            raining: b("raining"),
            thundering: b("thundering"),
        }
    }
    fn to_nbt(self) -> Compound {
        let mut w = Compound::new();
        w.insert("clear_weather_time".into(), Tag::Int(self.clear_weather_time));
        w.insert("rain_time".into(), Tag::Int(self.rain_time));
        w.insert("thunder_time".into(), Tag::Int(self.thunder_time));
        w.insert("raining".into(), Tag::Byte(self.raining as i8));
        w.insert("thundering".into(), Tag::Byte(self.thundering as i8));
        w
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GeneratorSettings {
    /// minecraft:noise overworld (written so the official server regenerates terrain itself)
    Noise,
    /// minecraft:flat with layers (block, height) and biome
    Flat { layers: Vec<(String, i32)>, biome: String },
}

pub fn world_dir(server_dir: &Path, level_name: &str) -> PathBuf {
    server_dir.join(level_name)
}

/// vanilla 26.3 entity storage folder (`dimensions/<ns>/<path>/entities`).
pub fn entities_dir(world: &Path, dimension: &str) -> PathBuf {
    let (ns, path) = dimension.split_once(':').unwrap_or(("minecraft", dimension));
    world.join("dimensions").join(ns).join(path).join("entities")
}

pub fn region_dir(world: &Path, dimension: &str) -> PathBuf {
    let (ns, path) = dimension.split_once(':').unwrap_or(("minecraft", dimension));
    world.join("dimensions").join(ns).join(path).join("region")
}

fn data_file(world: &Path, name: &str) -> PathBuf {
    world.join("data").join("minecraft").join(format!("{name}.dat"))
}

fn wrap_data(data: Compound) -> Compound {
    let mut c = Compound::new();
    c.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
    c.insert("data".into(), Tag::Compound(data));
    c
}

/// A `data/minecraft/<name>.dat` file's `data` compound, upgraded by mc-datafix if it was
/// written by an older version. `Ok(None)` = absent. Unreadable or newer files are an error:
/// they must never be replaced by defaults on the next save.
fn read_data(world: &Path, name: &str) -> anyhow::Result<Option<Compound>> {
    let p = data_file(world, name);
    if !p.exists() {
        return Ok(None);
    }
    let root = mc_anvil::read_gzip_nbt(&p).map_err(|e| anyhow::anyhow!("{} is unreadable ({e}); it is not overwritten", p.display()))?;
    let root = match mc_anvil::version_status(&root) {
        mc_anvil::VersionStatus::Current => root,
        mc_anvil::VersionStatus::Older(v) => {
            let kind = mc_datafix::SavedData::from_path("minecraft", name)
                .ok_or_else(|| anyhow::anyhow!("{}: no upgrade path for this saved data type", p.display()))?;
            let up = mc_datafix::upgrade(mc_datafix::DataKind::SavedData(kind), root, v)
                .map_err(|e| anyhow::anyhow!("{}: cannot upgrade from DataVersion {v}: {e}; nothing was changed", p.display()))?;
            tracing::info!("Upgraded {} from DataVersion {v}", p.display());
            up
        }
        mc_anvil::VersionStatus::Newer(v) => {
            anyhow::bail!("{} was written by a newer version (DataVersion {v}); refusing to load or overwrite it", p.display())
        }
        mc_anvil::VersionStatus::Missing => root,
    };
    Ok(root.get("data").and_then(|d| d.as_compound()).cloned())
}

/// First DataVersion with the 26.x world layout (vanilla FileFixerUpper fixes at 4772: dimension
/// folders, `players/data`, level.dat split into `data/*.dat`).
pub const LAYOUT_26_1: i32 = 4772;

/// Refuse a pre-26.1 folder layout: vanilla moves its files with `FileFixerUpper`
/// (`DimensionStorageFileFix`, `PlayerStorageFileFix`, `LevelDatToSavedDataFileFix`, ...),
/// which mcrs does not implement. Starting on such a world would create a fresh one next to
/// the old data, so nothing is touched and the server does not start.
pub fn check_layout(world: &Path) -> anyhow::Result<()> {
    let legacy: Vec<&str> = ["region", "DIM-1", "DIM1", "playerdata", "entities", "poi"]
        .into_iter()
        .filter(|d| world.join(d).is_dir())
        .collect();
    if legacy.is_empty() {
        return Ok(());
    }
    anyhow::bail!(
        "world {} uses the pre-26.1 folder layout ({}). It needs vanilla's world-layout upgrade \
         (FileFixerUpper: dimension and player folders, level.dat split into data/*.dat), which \
         mcrs does not implement yet. Open the world once with the official 26.3 server, then \
         start mcrs; mcrs upgrades older records (1.18+) itself afterwards. Nothing was changed.",
        world.display(),
        legacy.join(", ")
    )
}

fn get_i64(c: &Compound, k: &str) -> Option<i64> {
    c.get(k).and_then(|v| v.as_i64())
}

impl WorldState {
    /// Load an existing world or describe a new one from server.properties.
    pub fn load_or_new(
        world: &Path,
        props: &crate::config::properties::ServerProperties,
        engine: &crate::config::engine::EngineConfig,
    ) -> anyhow::Result<WorldState> {
        let level_dat = world.join("level.dat");
        let level_dat_old = world.join("level.dat_old");
        let mut st = WorldState {
            level_name: props.level_name.clone(),
            seed: parse_seed(&props.level_seed),
            game_time: 0,
            clocks: vec![("minecraft:overworld".into(), 0), ("minecraft:the_end".into(), 0)],
            spawn: (0, 0, 0),
            spawn_yaw: 0.0,
            spawn_pitch: 0.0,
            difficulty: props.difficulty,
            difficulty_locked: false,
            hardcore: props.hardcore,
            default_game_mode: props.gamemode,
            rules: GameRules::default(),
            generator: generator_from_props(props),
            generate_structures: props.generate_structures,
            bonus_chest: engine.world.bonus_chest,
            raw_level: Compound::new(),
            initialized: false,
            weather: Weather::default(),
            redstone_experiments: false,
            tick_rate: crate::ticks::TickRateManager::default(),
        };
        if !level_dat.exists() && !level_dat_old.exists() {
            return Ok(st);
        }
        // vanilla getUnfixedDataTagWithFallback + restoreLevelDataFromOld (caller holds the
        // session lock), then DataFixers for older worlds
        let load = mc_anvil::LevelData::load(world).map_err(|e| anyhow::anyhow!("level.dat: {e}"))?;
        if let mc_anvil::LevelSource::Backup { primary_error, corrupted } = &load.source {
            warn!(
                "level.dat was unreadable ({primary_error}); restored from level.dat_old{}",
                corrupted.as_ref().map(|c| format!(", damaged file kept as {}", c.display())).unwrap_or_default()
            );
        }
        let mut data = load.level.data().map_err(|e| anyhow::anyhow!("level.dat: {e}"))?.clone();
        match load.version {
            mc_anvil::VersionStatus::Current => {}
            mc_anvil::VersionStatus::Older(v) if v < LAYOUT_26_1 => anyhow::bail!(
                "level.dat has DataVersion {v} (before 26.1): this world needs vanilla's world-layout upgrade \
                 (FileFixerUpper), which mcrs does not implement yet. Open it once with the official 26.3 \
                 server first. Nothing was changed."
            ),
            mc_anvil::VersionStatus::Older(v) => {
                data = mc_datafix::upgrade(mc_datafix::DataKind::Level, data, v)
                    .map_err(|e| anyhow::anyhow!("level.dat: cannot upgrade from DataVersion {v}: {e}; nothing was changed"))?;
                tracing::info!("Upgraded level.dat from DataVersion {v} to {}", mc_data::WORLD_VERSION);
            }
            mc_anvil::VersionStatus::Newer(v) => anyhow::bail!(
                "level.dat was written by a newer version (DataVersion {v} > {}); refusing to load or overwrite it",
                mc_data::WORLD_VERSION
            ),
            mc_anvil::VersionStatus::Missing => anyhow::bail!("level.dat has no DataVersion; refusing to load or overwrite it"),
        }
        st.initialized = data.get("initialized").and_then(|v| v.as_bool()).unwrap_or(true);
        st.game_time = get_i64(&data, "Time").unwrap_or(0);
        if let Some(Tag::Compound(sp)) = data.get("spawn") {
            if let Some(Tag::IntArray(p)) = sp.get("pos")
                && p.len() == 3 {
                    st.spawn = (p[0], p[1], p[2]);
                }
            st.spawn_yaw = sp.get("yaw").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            st.spawn_pitch = sp.get("pitch").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        }
        if let Some(Tag::Compound(d)) = data.get("difficulty_settings") {
            if let Some(n) = d.get("difficulty").and_then(|v| v.as_str()) {
                st.difficulty = Difficulty::parse(n).unwrap_or(st.difficulty);
            }
            st.hardcore = d.get("hardcore").and_then(|v| v.as_bool()).unwrap_or(st.hardcore);
            st.difficulty_locked = d.get("locked").and_then(|v| v.as_bool()).unwrap_or(false);
        }
        // vanilla: DedicatedServer.forceDifficulty — server.properties `difficulty` is applied on
        // every start, ignoring the lock; hardcore worlds are always Hard.
        st.difficulty = if st.hardcore { Difficulty::Hard } else { props.difficulty };
        if let Some(g) = data.get("GameType").and_then(|v| v.as_i32()) {
            st.default_game_mode = GameMode::from_id(g).unwrap_or(GameMode::Survival);
        }
        // enabled feature flags: 26.3 level.dat `enabled_features`, else the data pack list
        let feature = |list: Option<&Tag>, name: &str| match list {
            Some(Tag::List(List::String(v))) => v.iter().any(|f| f == name || f == &format!("minecraft:{name}")),
            _ => false,
        };
        st.redstone_experiments = feature(data.get("enabled_features"), "redstone_experiments")
            || data
                .get("DataPacks")
                .and_then(|d| d.as_compound())
                .is_some_and(|d| feature(d.get("Enabled"), "redstone_experiments"));
        st.raw_level = data;
        if let Some(c) = read_data(world, "weather")? {
            st.weather = Weather::from_nbt(&c);
        }
        if let Some(c) = read_data(world, "world_clocks")? {
            st.clocks = c
                .iter()
                .map(|(k, v)| (k.clone(), v.as_compound().and_then(|c| get_i64(c, "total_ticks")).unwrap_or(0)))
                .collect();
        }
        if let Some(c) = read_data(world, "world_gen_settings")? {
            if let Some(s) = get_i64(&c, "seed") {
                st.seed = s;
            }
            st.generate_structures = c.get("generate_structures").and_then(|v| v.as_bool()).unwrap_or(true);
            st.bonus_chest = c.get("bonus_chest").and_then(|v| v.as_bool()).unwrap_or(false);
            st.generator = parse_generator(&c).unwrap_or(GeneratorSettings::Noise);
        }
        if let Some(c) = read_data(world, "game_rules")? {
            for (k, v) in &c {
                let val = match (st.rules.get(k), v) {
                    (Some(RuleValue::Bool(_)), t) => t.as_bool().map(RuleValue::Bool),
                    (Some(RuleValue::Int(_)), t) => t.as_i32().map(RuleValue::Int),
                    _ => None,
                };
                if let Some(val) = val {
                    let _ = st.rules.set(k, val);
                }
            }
        }
        Ok(st)
    }

    pub fn clock_ticks(&self, name: &str) -> i64 {
        self.clocks.iter().find(|(n, _)| n == name).map(|(_, t)| *t).unwrap_or(0)
    }

    pub fn set_clock(&mut self, name: &str, ticks: i64) {
        match self.clocks.iter_mut().find(|(n, _)| n == name) {
            Some(c) => c.1 = ticks,
            None => self.clocks.push((name.to_owned(), ticks)),
        }
    }

    /// Write level.dat (temp + rename + level.dat_old) and the data/minecraft files.
    pub fn save(&self, world: &Path, sync: bool) -> anyhow::Result<()> {
        std::fs::create_dir_all(world.join("data").join("minecraft"))?;
        let mut data = self.raw_level.clone();
        let now_ms = chrono::Utc::now().timestamp_millis();
        data.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
        data.insert("LevelName".into(), Tag::String(self.level_name.clone()));
        data.insert("Time".into(), Tag::Long(self.game_time));
        data.insert("LastPlayed".into(), Tag::Long(now_ms));
        data.insert("GameType".into(), Tag::Int(self.default_game_mode as i32));
        data.insert("initialized".into(), Tag::Byte(1));
        data.entry("allowCommands".to_owned()).or_insert(Tag::Byte(0));
        data.entry("WasModded".to_owned()).or_insert(Tag::Byte(0));
        // vanilla: PrimaryLevelData.version = 19133 (anvil format id)
        data.entry("version".to_owned()).or_insert(Tag::Int(19133));
        let mut brands = match data.get("ServerBrands") {
            Some(Tag::List(List::String(v))) => v.clone(),
            _ => Vec::new(),
        };
        if !brands.iter().any(|b| b == "mcrs") {
            brands.push("mcrs".into());
        }
        data.insert("ServerBrands".into(), Tag::List(List::String(brands)));
        let mut history = match data.get("version_history") {
            Some(Tag::IntArray(v)) => v.clone(),
            _ => Vec::new(),
        };
        if history.last() != Some(&mc_data::WORLD_VERSION) {
            history.push(mc_data::WORLD_VERSION);
        }
        data.insert("version_history".into(), Tag::IntArray(history));
        let mut version = Compound::new();
        version.insert("Id".into(), Tag::Int(mc_data::WORLD_VERSION));
        version.insert("Name".into(), Tag::String(mc_data::GAME_VERSION.into()));
        version.insert("Series".into(), Tag::String("main".into()));
        version.insert("Snapshot".into(), Tag::Byte(0));
        data.insert("Version".into(), Tag::Compound(version));
        let mut packs = Compound::new();
        packs.insert("Disabled".into(), Tag::List(List::String(vec![
            "minecart_improvements".into(),
            "redstone_experiments".into(),
            "trade_rebalance".into(),
        ])));
        packs.insert("Enabled".into(), Tag::List(List::String(vec!["vanilla".into()])));
        data.entry("DataPacks".to_owned()).or_insert(Tag::Compound(packs));
        let mut diff = Compound::new();
        diff.insert("difficulty".into(), Tag::String(self.difficulty.name().into()));
        diff.insert("hardcore".into(), Tag::Byte(self.hardcore as i8));
        diff.insert("locked".into(), Tag::Byte(self.difficulty_locked as i8));
        data.insert("difficulty_settings".into(), Tag::Compound(diff));
        let mut spawn = Compound::new();
        spawn.insert("dimension".into(), Tag::String("minecraft:overworld".into()));
        spawn.insert("pitch".into(), Tag::Float(self.spawn_pitch));
        spawn.insert("pos".into(), Tag::IntArray(vec![self.spawn.0, self.spawn.1, self.spawn.2]));
        spawn.insert("yaw".into(), Tag::Float(self.spawn_yaw));
        data.insert("spawn".into(), Tag::Compound(spawn));
        let mut root = Compound::new();
        root.insert("Data".into(), Tag::Compound(data));
        mc_anvil::write_gzip_nbt(world.join("level.dat"), &root, sync, true).map_err(|e| anyhow::anyhow!("{e}"))?;

        let mut clocks = Compound::new();
        for (name, t) in &self.clocks {
            let mut c = Compound::new();
            c.insert("total_ticks".into(), Tag::Long(*t));
            clocks.insert(name.clone(), Tag::Compound(c));
        }
        write_data(world, "world_clocks", clocks, sync)?;
        let mut rules = Compound::new();
        for (k, v) in &self.rules.rules {
            rules.insert(
                k.clone(),
                match v {
                    RuleValue::Bool(b) => Tag::Byte(*b as i8),
                    RuleValue::Int(i) => Tag::Int(*i),
                },
            );
        }
        write_data(world, "game_rules", rules, sync)?;
        write_data(world, "world_gen_settings", self.world_gen_settings(), sync)?;
        write_data(world, "weather", self.weather.to_nbt(), sync)?;
        Ok(())
    }

    /// vanilla WorldGenSettings NBT for the generator in use.
    fn world_gen_settings(&self) -> Compound {
        let mut dims = Compound::new();
        let mut ow = Compound::new();
        ow.insert("type".into(), Tag::String("minecraft:overworld".into()));
        let mut generator = Compound::new();
        match &self.generator {
            GeneratorSettings::Noise => {
                let mut bs = Compound::new();
                bs.insert("preset".into(), Tag::String("minecraft:overworld".into()));
                bs.insert("type".into(), Tag::String("minecraft:multi_noise".into()));
                generator.insert("biome_source".into(), Tag::Compound(bs));
                generator.insert("settings".into(), Tag::String("minecraft:overworld".into()));
                generator.insert("type".into(), Tag::String("minecraft:noise".into()));
            }
            GeneratorSettings::Flat { layers, biome } => {
                let mut settings = Compound::new();
                settings.insert("biome".into(), Tag::String(biome.clone()));
                settings.insert("features".into(), Tag::Byte(0));
                settings.insert("lakes".into(), Tag::Byte(0));
                let l: Vec<Compound> = layers
                    .iter()
                    .map(|(b, h)| {
                        let mut c = Compound::new();
                        c.insert("block".into(), Tag::String(b.clone()));
                        c.insert("height".into(), Tag::Int(*h));
                        c
                    })
                    .collect();
                settings.insert("layers".into(), Tag::List(List::Compound(l)));
                settings.insert("structure_overrides".into(), Tag::String("minecraft:villages".into()));
                generator.insert("settings".into(), Tag::Compound(settings));
                generator.insert("type".into(), Tag::String("minecraft:flat".into()));
            }
        }
        ow.insert("generator".into(), Tag::Compound(generator));
        dims.insert("minecraft:overworld".into(), Tag::Compound(ow));
        for (name, preset, settings) in [
            ("minecraft:the_nether", Some("minecraft:nether"), "minecraft:nether"),
            ("minecraft:the_end", None, "minecraft:end"),
        ] {
            let mut d = Compound::new();
            let mut g = Compound::new();
            let mut bs = Compound::new();
            match preset {
                Some(p) => {
                    bs.insert("preset".into(), Tag::String(p.into()));
                    bs.insert("type".into(), Tag::String("minecraft:multi_noise".into()));
                }
                None => {
                    bs.insert("type".into(), Tag::String("minecraft:the_end".into()));
                }
            }
            g.insert("biome_source".into(), Tag::Compound(bs));
            g.insert("settings".into(), Tag::String(settings.into()));
            g.insert("type".into(), Tag::String("minecraft:noise".into()));
            d.insert("generator".into(), Tag::Compound(g));
            d.insert("type".into(), Tag::String(name.into()));
            dims.insert(name.into(), Tag::Compound(d));
        }
        let mut c = Compound::new();
        c.insert("bonus_chest".into(), Tag::Byte(self.bonus_chest as i8));
        c.insert("dimensions".into(), Tag::Compound(dims));
        c.insert("generate_structures".into(), Tag::Byte(self.generate_structures as i8));
        c.insert("seed".into(), Tag::Long(self.seed));
        c
    }
}


fn write_data(world: &Path, name: &str, data: Compound, sync: bool) -> anyhow::Result<()> {
    mc_anvil::write_gzip_nbt(data_file(world, name), &wrap_data(data), sync, true).map_err(|e| anyhow::anyhow!("{e}"))
}

/// vanilla: WorldOptions.parseSeed — empty → random; numeric (Java `Long.parseLong`, incl.
/// non-ASCII digits) → long; otherwise `String.hashCode`. Single shared implementation in mc-anvil.
pub fn parse_seed(s: &str) -> i64 {
    mc_anvil::parse_seed(s).unwrap_or_else(mc_anvil::seed::random_seed)
}

/// Java `String.hashCode` (UTF-16 code units).
pub fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

fn generator_from_props(props: &crate::config::properties::ServerProperties) -> GeneratorSettings {
    match props.level_type.as_str() {
        "minecraft:flat" | "flat" => {
            // generator-settings JSON may override the classic superflat preset.
            let parsed: Option<serde_json::Value> = serde_json::from_str(&props.generator_settings).ok();
            let layers = parsed
                .as_ref()
                .and_then(|v| v.get("layers"))
                .and_then(|l| l.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|l| {
                            Some((l.get("block")?.as_str()?.to_owned(), l.get("height")?.as_i64()? as i32))
                        })
                        .collect::<Vec<_>>()
                })
                .filter(|v| !v.is_empty());
            let biome = parsed
                .as_ref()
                .and_then(|v| v.get("biome"))
                .and_then(|b| b.as_str())
                .unwrap_or("minecraft:plains")
                .to_owned();
            GeneratorSettings::Flat {
                layers: layers.unwrap_or_else(|| {
                    vec![
                        ("minecraft:bedrock".into(), 1),
                        ("minecraft:dirt".into(), 2),
                        ("minecraft:grass_block".into(), 1),
                    ]
                }),
                biome,
            }
        }
        _ => GeneratorSettings::Noise,
    }
}

fn parse_generator(c: &Compound) -> Option<GeneratorSettings> {
    let ow = c.get("dimensions")?.as_compound()?.get("minecraft:overworld")?.as_compound()?;
    let g = ow.get("generator")?.as_compound()?;
    match g.get("type")?.as_str()? {
        "minecraft:flat" => {
            let s = g.get("settings")?.as_compound()?;
            let layers = s
                .get("layers")
                .and_then(|l| l.as_list())
                .map(|l| {
                    l.as_compounds()
                        .iter()
                        .filter_map(|c| Some((c.get("block")?.as_str()?.to_owned(), c.get("height")?.as_i32()?)))
                        .collect()
                })
                .unwrap_or_default();
            let biome = s.get("biome").and_then(|b| b.as_str()).unwrap_or("minecraft:plains").to_owned();
            Some(GeneratorSettings::Flat { layers, biome })
        }
        _ => Some(GeneratorSettings::Noise),
    }
}

/// Player data path in the 26.3 layout (`players/data/<uuid>.dat`).
pub fn player_file(world: &Path, id: &uuid::Uuid) -> PathBuf {
    world.join("players").join("data").join(format!("{id}.dat"))
}

/// Saved player data; `Err` if a file exists but cannot be read (the caller must then refuse
/// the login so the original file is never overwritten).
pub fn load_player(world: &Path, id: &uuid::Uuid) -> anyhow::Result<Option<Compound>> {
    let p = player_file(world, id);
    if !p.exists() {
        return Ok(None);
    }
    let c = mc_anvil::read_gzip_nbt(&p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
    match mc_anvil::version_status(&c) {
        mc_anvil::VersionStatus::Newer(v) => {
            anyhow::bail!("{} has DataVersion {v}, newer than this server ({})", p.display(), mc_data::WORLD_VERSION)
        }
        // vanilla PlayerDataStorage.load → DataFixTypes.PLAYER.updateToCurrentVersion; written
        // back at 5023 by the next save
        mc_anvil::VersionStatus::Older(v) => {
            let up = mc_datafix::upgrade(mc_datafix::DataKind::Player, c, v)
                .map_err(|e| anyhow::anyhow!("{}: cannot upgrade from DataVersion {v}: {e}", p.display()))?;
            tracing::info!("Upgraded player data {} from DataVersion {v}", p.display());
            Ok(Some(up))
        }
        mc_anvil::VersionStatus::Current | mc_anvil::VersionStatus::Missing => Ok(Some(c)),
    }
}

/// Player data written off the tick thread (a synced write took 80–220 ms on a busy disk when a
/// player left). The newest snapshot of a player wins; [`PlayerSaves::pending`] serves it to a
/// login before it reached the disk; [`PlayerSaves::wait`] blocks until every write finished
/// (`save-all flush`, shutdown).
#[derive(Clone)]
pub struct PlayerSaves {
    pending: std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<uuid::Uuid, std::sync::Arc<Compound>>>>,
    write_lock: std::sync::Arc<parking_lot::Mutex<()>>,
    pool: std::sync::Arc<rayon::ThreadPool>,
}

impl PlayerSaves {
    pub fn new(pool: std::sync::Arc<rayon::ThreadPool>) -> Self {
        PlayerSaves { pending: Default::default(), write_lock: Default::default(), pool }
    }

    /// Queue `nbt` as the player's data (written in the background).
    pub fn save(&self, world: &Path, id: uuid::Uuid, nbt: Compound, sync: bool) {
        let snap = std::sync::Arc::new(nbt);
        self.pending.lock().insert(id, snap.clone());
        let (pending, lock, world) = (self.pending.clone(), self.write_lock.clone(), world.to_path_buf());
        self.pool.spawn(move || {
            let _g = lock.lock();
            let latest = |p: &std::collections::HashMap<uuid::Uuid, std::sync::Arc<Compound>>| p.get(&id).is_some_and(|s| std::sync::Arc::ptr_eq(s, &snap));
            if !latest(&pending.lock()) {
                return; // a newer snapshot is queued
            }
            if let Err(e) = save_player(&world, &id, &snap, sync) {
                tracing::error!("Failed to save player data for {id}: {e}");
            }
            let mut p = pending.lock();
            if latest(&p) {
                p.remove(&id);
            }
        });
    }

    /// The not yet written data of a player.
    pub fn pending(&self, id: &uuid::Uuid) -> Option<std::sync::Arc<Compound>> {
        self.pending.lock().get(id).cloned()
    }

    /// Block until every queued write finished.
    pub fn wait(&self) {
        while !self.pending.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

pub fn save_player(world: &Path, id: &uuid::Uuid, nbt: &Compound, sync: bool) -> anyhow::Result<()> {
    let p = player_file(world, id);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    mc_anvil::write_gzip_nbt(p, nbt, sync, true).map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_saves_newest_wins_and_wait() {
        let dir = tempfile::tempdir().unwrap();
        let pool = std::sync::Arc::new(rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap());
        let saves = PlayerSaves::new(pool);
        let id = uuid::Uuid::from_u128(5);
        for n in 0..20 {
            let mut c = Compound::new();
            c.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
            c.insert("n".into(), Tag::Int(n));
            saves.save(dir.path(), id, c, false);
            // a login meanwhile sees the newest queued data
            if let Some(p) = saves.pending(&id) {
                assert!(p.get("n").and_then(|t| t.as_i32()).unwrap() <= n);
            }
        }
        saves.wait();
        assert!(saves.pending(&id).is_none());
        assert_eq!(load_player(dir.path(), &id).unwrap().unwrap().get("n").and_then(|t| t.as_i32()), Some(19));
    }

    #[test]
    fn seeds() {
        assert_eq!(parse_seed("12345"), 12345);
        assert_eq!(parse_seed("hello"), 99162322); // "hello".hashCode()
        assert_eq!(java_string_hash(""), 0);
    }

    #[test]
    fn rules() {
        let mut r = GameRules::default();
        assert!(r.bool("advance_time"));
        assert!(r.set("minecraft:random_tick_speed", RuleValue::Int(5)).is_ok());
        assert!(r.set("minecraft:random_tick_speed", RuleValue::Bool(true)).is_err());
        assert_eq!(r.rules.len(), 58);
    }

    #[test]
    fn properties_difficulty_applied_on_every_start() {
        // vanilla DedicatedServer.forceDifficulty: server.properties wins over level.dat (even a
        // locked difficulty); hardcore is always Hard.
        let dir = tempfile::tempdir().unwrap();
        let props = |d: &str, hardcore: &str| {
            crate::config::properties::ServerProperties::from_map(
                [
                    ("level-type".to_string(), "minecraft:flat".to_string()),
                    ("difficulty".into(), d.into()),
                    ("hardcore".into(), hardcore.into()),
                ]
                .into(),
            )
        };
        let mut st = WorldState::load_or_new(dir.path(), &props("easy", "false"), &Default::default()).unwrap();
        st.difficulty_locked = true;
        st.save(dir.path(), false).unwrap();
        let st2 = WorldState::load_or_new(dir.path(), &props("hard", "false"), &Default::default()).unwrap();
        assert_eq!(st2.difficulty, Difficulty::Hard);
        assert!(st2.difficulty_locked, "the lock itself is kept");
        let hc = tempfile::tempdir().unwrap();
        let st3 = WorldState::load_or_new(hc.path(), &props("peaceful", "true"), &Default::default()).unwrap();
        st3.save(hc.path(), false).unwrap();
        let st4 = WorldState::load_or_new(hc.path(), &props("peaceful", "true"), &Default::default()).unwrap();
        assert_eq!(st4.difficulty, Difficulty::Hard);
    }

    #[test]
    fn save_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let props = crate::config::properties::ServerProperties::from_map(
            [("level-type".to_string(), "minecraft:flat".to_string()), ("level-seed".into(), "42".into())].into(),
        );
        let mut st = WorldState::load_or_new(dir.path(), &props, &Default::default()).unwrap();
        st.game_time = 1234;
        st.spawn = (1, -60, 2);
        st.set_clock("minecraft:overworld", 6000);
        st.save(dir.path(), false).unwrap();
        let st2 = WorldState::load_or_new(dir.path(), &props, &Default::default()).unwrap();
        assert_eq!(st2.game_time, 1234);
        assert_eq!(st2.seed, 42);
        assert_eq!(st2.spawn, (1, -60, 2));
        assert_eq!(st2.clock_ticks("minecraft:overworld"), 6000);
        assert!(matches!(st2.generator, GeneratorSettings::Flat { .. }));
    }
}
