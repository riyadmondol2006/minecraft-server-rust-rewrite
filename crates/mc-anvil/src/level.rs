//! Typed view of 26.3 `level.dat` (`PrimaryLevelData`, `LevelSettings`, `WorldDataConfiguration`,
//! `LevelData.RespawnData`). Unknown keys in `Data` are preserved when writing.
use crate::worldgen::normalize_id;
use crate::{DATA_VERSION, Result, invalid};
use mc_nbt::{Compound, CompoundExt, List, Tag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameType {
    Survival,
    Creative,
    Adventure,
    Spectator,
}
impl GameType {
    pub fn id(self) -> i32 {
        self as i32
    }
    /// `GameType.byId` (out of range -> survival).
    pub fn by_id(id: i32) -> GameType {
        match id {
            1 => GameType::Creative,
            2 => GameType::Adventure,
            3 => GameType::Spectator,
            _ => GameType::Survival,
        }
    }
    pub fn name(self) -> &'static str {
        ["survival", "creative", "adventure", "spectator"][self as usize]
    }
    pub fn by_name(n: &str) -> Option<GameType> {
        [GameType::Survival, GameType::Creative, GameType::Adventure, GameType::Spectator]
            .into_iter()
            .find(|g| g.name() == n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difficulty {
    Peaceful,
    Easy,
    Normal,
    Hard,
}
impl Difficulty {
    pub fn id(self) -> i32 {
        self as i32
    }
    /// `Difficulty.byId` (wraps).
    pub fn by_id(id: i32) -> Difficulty {
        [Difficulty::Peaceful, Difficulty::Easy, Difficulty::Normal, Difficulty::Hard][id.rem_euclid(4) as usize]
    }
    pub fn name(self) -> &'static str {
        ["peaceful", "easy", "normal", "hard"][self as usize]
    }
    pub fn by_name(n: &str) -> Option<Difficulty> {
        (0..4).map(Difficulty::by_id).find(|d| d.name() == n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DifficultySettings {
    pub difficulty: Difficulty,
    pub hardcore: bool,
    pub locked: bool,
}
impl Default for DifficultySettings {
    /// `DifficultySettings.DEFAULT`
    fn default() -> Self {
        Self { difficulty: Difficulty::Normal, hardcore: false, locked: false }
    }
}

/// vanilla: `LevelData.RespawnData` (world spawn).
#[derive(Clone, Debug, PartialEq)]
pub struct RespawnData {
    pub dimension: String,
    pub pos: [i32; 3],
    pub yaw: f32,
    pub pitch: f32,
}
impl Default for RespawnData {
    fn default() -> Self {
        Self { dimension: "minecraft:overworld".into(), pos: [0, 0, 0], yaw: 0.0, pitch: 0.0 }
    }
}
impl RespawnData {
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("pos".into(), Tag::IntArray(self.pos.to_vec()));
        c.insert("pitch".into(), Tag::Float(self.pitch));
        c.insert("dimension".into(), self.dimension.as_str().into());
        c.insert("yaw".into(), Tag::Float(self.yaw));
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let pos = match c.get("pos") {
            Some(Tag::IntArray(v)) if v.len() == 3 => [v[0], v[1], v[2]],
            _ => return Err(invalid("spawn.pos must be an int[3]")),
        };
        let f = |k: &str, lo: f32, hi: f32| -> Result<f32> {
            let v = c.get(k).and_then(Tag::as_f64).ok_or_else(|| invalid(format!("spawn.{k} missing")))? as f32;
            if (lo..=hi).contains(&v) { Ok(v) } else { Err(invalid(format!("spawn.{k} out of range"))) }
        };
        Ok(Self {
            dimension: normalize_id(c.get_str("dimension").ok_or_else(|| invalid("spawn.dimension missing"))?)?,
            pos,
            yaw: f("yaw", -180.0, 180.0)?,
            pitch: f("pitch", -90.0, 90.0)?,
        })
    }
}

/// vanilla: `DataPackConfig`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataPackConfig {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}
impl Default for DataPackConfig {
    fn default() -> Self {
        Self { enabled: vec!["vanilla".into()], disabled: vec![] }
    }
}

/// The feature set `FeatureFlags.DEFAULT_FLAGS`.
pub fn default_features() -> Vec<String> {
    vec!["minecraft:vanilla".into()]
}
/// Known vanilla feature flags in registry order (`FeatureFlags`).
pub const FEATURE_FLAGS: [&str; 4] = mc_registry::FEATURE_FLAGS;

/// All typed fields of `level.dat`'s `Data` compound.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelSettings {
    pub level_name: String,
    pub game_type: GameType,
    pub difficulty: DifficultySettings,
    pub allow_commands: bool,
    pub data_packs: DataPackConfig,
    /// Namespaced flag ids; serialized only when different from `[minecraft:vanilla]`.
    pub enabled_features: Vec<String>,
    pub spawn: RespawnData,
    /// Total game time (`Time`).
    pub game_time: i64,
    pub last_played: i64,
    pub version_history: Vec<i32>,
    pub server_brands: Vec<String>,
    pub was_modded: bool,
    pub removed_features: Vec<String>,
    pub initialized: bool,
    pub singleplayer_uuid: Option<[i32; 4]>,
}
impl Default for LevelSettings {
    fn default() -> Self {
        Self {
            level_name: String::new(),
            game_type: GameType::Survival,
            difficulty: DifficultySettings::default(),
            allow_commands: false,
            data_packs: DataPackConfig::default(),
            enabled_features: default_features(),
            spawn: RespawnData::default(),
            game_time: 0,
            last_played: 0,
            version_history: vec![],
            server_brands: vec![],
            was_modded: false,
            removed_features: vec![],
            initialized: false,
            singleplayer_uuid: None,
        }
    }
}

fn string_list(c: &Compound, k: &str) -> Vec<String> {
    match c.get(k) {
        Some(Tag::List(List::String(v))) => v.clone(),
        _ => vec![],
    }
}
fn str_list_tag(v: &[String]) -> Tag {
    Tag::List(if v.is_empty() { List::Empty } else { List::String(v.to_vec()) })
}

impl LevelSettings {
    /// Parse `level.dat`'s `Data` leniently, mirroring `LevelSettings.parse` /
    /// `PrimaryLevelData.parse` / `WorldDataConfiguration.CODEC` defaults.
    pub fn from_data(d: &Compound) -> Result<Self> {
        let game_type = GameType::by_id(d.get_i32("GameType").unwrap_or(0));
        let difficulty = match d.get_compound("difficulty_settings") {
            Some(c) => match (c.get_str("difficulty").and_then(Difficulty::by_name), c.get_bool("hardcore"), c.get_bool("locked")) {
                (Some(difficulty), Some(hardcore), Some(locked)) => DifficultySettings { difficulty, hardcore, locked },
                _ => DifficultySettings::default(),
            },
            None => DifficultySettings::default(),
        };
        let data_packs = match d.get_compound("DataPacks") {
            Some(c) if matches!(c.get("Enabled"), Some(Tag::List(_))) && matches!(c.get("Disabled"), Some(Tag::List(_))) => {
                DataPackConfig { enabled: string_list(c, "Enabled"), disabled: string_list(c, "Disabled") }
            }
            _ => DataPackConfig::default(),
        };
        let enabled_features = match d.get("enabled_features") {
            Some(Tag::List(List::String(v))) => v.iter().map(|s| normalize_id(s)).collect::<Result<Vec<_>>>()?,
            Some(Tag::List(List::Empty)) => vec![],
            _ => default_features(),
        };
        Ok(Self {
            level_name: d.get_str("LevelName").unwrap_or("").to_owned(),
            game_type,
            difficulty,
            allow_commands: d.get_bool("allowCommands").unwrap_or(game_type == GameType::Creative),
            data_packs,
            enabled_features,
            spawn: d.get_compound("spawn").and_then(|c| RespawnData::from_nbt(c).ok()).unwrap_or_default(),
            game_time: d.get_i64("Time").unwrap_or(0),
            last_played: d.get_i64("LastPlayed").unwrap_or(0),
            version_history: match d.get("version_history") {
                Some(Tag::List(List::Int(v))) => v.clone(),
                _ => vec![],
            },
            server_brands: string_list(d, "ServerBrands"),
            was_modded: d.get_bool("WasModded").unwrap_or(false),
            removed_features: string_list(d, "removed_features"),
            initialized: d.get_bool("initialized").unwrap_or(true),
            singleplayer_uuid: match d.get("singleplayer_uuid") {
                Some(Tag::IntArray(v)) if v.len() == 4 => Some([v[0], v[1], v[2], v[3]]),
                _ => None,
            },
        })
    }

    /// Write every typed field into `d` (vanilla `PrimaryLevelData.setTagData`); other keys of `d`
    /// (legacy `Player`, unknown mod data, ...) are untouched.
    pub fn write_into(&self, d: &mut Compound) {
        d.insert("ServerBrands".into(), str_list_tag(&self.server_brands));
        d.insert("WasModded".into(), Tag::Byte(self.was_modded as i8));
        if self.removed_features.is_empty() {
            d.shift_remove("removed_features");
        } else {
            d.insert("removed_features".into(), str_list_tag(&self.removed_features));
        }
        let mut version = Compound::new();
        version.insert("Name".into(), mc_data::GAME_VERSION.into());
        version.insert("Id".into(), Tag::Int(DATA_VERSION));
        version.insert("Snapshot".into(), Tag::Byte(0));
        version.insert("Series".into(), "main".into());
        d.insert("Version".into(), Tag::Compound(version));
        let mut history = self.version_history.clone();
        if history.last() != Some(&DATA_VERSION) {
            history.push(DATA_VERSION);
        }
        d.insert("version_history".into(), Tag::List(List::Int(history)));
        d.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
        d.insert("GameType".into(), Tag::Int(self.game_type.id()));
        d.insert("spawn".into(), Tag::Compound(self.spawn.to_nbt()));
        d.insert("Time".into(), Tag::Long(self.game_time));
        d.insert("LastPlayed".into(), Tag::Long(self.last_played));
        d.insert("LevelName".into(), self.level_name.as_str().into());
        d.insert("version".into(), Tag::Int(19133));
        d.insert("allowCommands".into(), Tag::Byte(self.allow_commands as i8));
        d.insert("initialized".into(), Tag::Byte(self.initialized as i8));
        let mut diff = Compound::new();
        diff.insert("difficulty".into(), self.difficulty.difficulty.name().into());
        diff.insert("hardcore".into(), Tag::Byte(self.difficulty.hardcore as i8));
        diff.insert("locked".into(), Tag::Byte(self.difficulty.locked as i8));
        d.insert("difficulty_settings".into(), Tag::Compound(diff));
        match self.singleplayer_uuid {
            Some(u) => {
                d.insert("singleplayer_uuid".into(), Tag::IntArray(u.to_vec()));
            }
            None => {
                d.shift_remove("singleplayer_uuid");
            }
        }
        let mut packs = Compound::new();
        packs.insert("Enabled".into(), str_list_tag(&self.data_packs.enabled));
        packs.insert("Disabled".into(), str_list_tag(&self.data_packs.disabled));
        d.insert("DataPacks".into(), Tag::Compound(packs));
        if self.enabled_features == default_features() {
            d.shift_remove("enabled_features");
        } else {
            // registry order like FeatureFlagRegistry.toNames; unknown ids keep input order after
            let mut out: Vec<String> = FEATURE_FLAGS
                .iter()
                .filter(|f| self.enabled_features.iter().any(|e| e == *f))
                .map(|s| s.to_string())
                .collect();
            out.extend(self.enabled_features.iter().filter(|e| !FEATURE_FLAGS.contains(&e.as_str())).cloned());
            d.insert("enabled_features".into(), str_list_tag(&out));
        }
    }
}

impl LevelSettings {
    /// `WorldDataConfiguration` (data packs + enabled features) of this level.
    pub fn world_data_config(&self) -> Result<mc_registry::WorldDataConfig> {
        Ok(mc_registry::WorldDataConfig {
            enabled: self.data_packs.enabled.clone(),
            disabled: self.data_packs.disabled.clone(),
            features: mc_registry::FeatureSet::from_names(&self.enabled_features).map_err(|e| invalid(e.0))?,
        })
    }
    pub fn set_world_data_config(&mut self, c: &mc_registry::WorldDataConfig) {
        self.data_packs = DataPackConfig { enabled: c.enabled.clone(), disabled: c.disabled.clone() };
        self.enabled_features = c.features.names();
    }
    /// What the server does at start-up (`MinecraftServer.configurePackRepository`): discover the
    /// available packs (vanilla, the jar's feature packs, `world/datapacks`), keep the stored
    /// selection where its features are enabled, add new compatible world packs and force packs
    /// for enabled features. Updates `self` and returns the layered packs.
    pub fn configure_packs(
        &mut self,
        vanilla: std::sync::Arc<dyn mc_registry::ResourceSource>,
        world: &std::path::Path,
        init_mode: bool,
    ) -> Result<mc_registry::PackStack> {
        let mut repo = mc_registry::PackRepository::new(vanilla, Some(&world.join("datapacks"))).map_err(|e| invalid(e.0))?;
        let cfg = repo.configure(&self.world_data_config()?, init_mode, false);
        self.set_world_data_config(&cfg);
        repo.build_stack().map_err(|e| invalid(e.0))
    }
}

impl crate::LevelData {
    /// Typed fields of `Data`.
    pub fn settings(&self) -> Result<LevelSettings> {
        LevelSettings::from_data(self.data()?)
    }
    /// Store typed fields into `Data` (other keys preserved).
    pub fn set_settings(&mut self, s: &LevelSettings) -> Result<()> {
        s.write_into(self.data_mut()?);
        Ok(())
    }
    /// Build a fresh `level.dat` root for `settings`.
    pub fn from_settings(s: &LevelSettings) -> Self {
        let mut data = Compound::new();
        s.write_into(&mut data);
        let mut root = Compound::new();
        root.insert("Data".into(), Tag::Compound(data));
        Self { root }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enums() {
        assert_eq!(GameType::by_id(9), GameType::Survival);
        assert_eq!(GameType::by_id(3).name(), "spectator");
        assert_eq!(Difficulty::by_id(5), Difficulty::Easy);
        assert_eq!(Difficulty::by_name("hard"), Some(Difficulty::Hard));
        assert_eq!(GameType::by_name("creative").map(GameType::id), Some(1));
    }
    #[test]
    fn roundtrip_and_preserve_unknown_keys() {
        let s = LevelSettings {
            level_name: "w".into(),
            game_type: GameType::Adventure,
            difficulty: DifficultySettings { difficulty: Difficulty::Hard, hardcore: true, locked: true },
            allow_commands: true,
            data_packs: DataPackConfig { enabled: vec!["vanilla".into(), "x".into()], disabled: vec![] },
            enabled_features: vec!["minecraft:minecart_improvements".into(), "minecraft:vanilla".into()],
            spawn: RespawnData { dimension: "minecraft:the_nether".into(), pos: [1, 2, 3], yaw: 90.0, pitch: -10.0 },
            game_time: 77,
            last_played: 5,
            version_history: vec![4000],
            server_brands: vec!["vanilla".into()],
            was_modded: true,
            removed_features: vec!["minecraft:foo".into()],
            initialized: true,
            singleplayer_uuid: Some([1, 2, 3, 4]),
        };
        let mut lv = crate::LevelData::from_settings(&s);
        lv.data_mut().unwrap().insert("Unknown".into(), Tag::Int(1));
        let mut back = lv.settings().unwrap();
        assert_eq!(back.version_history, vec![4000, DATA_VERSION]);
        back.version_history = s.version_history.clone();
        assert_eq!(back.enabled_features, ["minecraft:vanilla", "minecraft:minecart_improvements"]);
        back.enabled_features = s.enabled_features.clone();
        assert_eq!(back, s);
        lv.set_settings(&back).unwrap();
        assert!(lv.data().unwrap().contains_key("Unknown"));
        crate::check_version(lv.data().unwrap()).unwrap();
    }
    #[test]
    fn lenient_defaults() {
        let mut d = Compound::new();
        d.insert("GameType".into(), Tag::Int(1));
        let s = LevelSettings::from_data(&d).unwrap();
        assert!(s.allow_commands, "allowCommands defaults to creative");
        assert!(s.initialized);
        assert_eq!(s.difficulty, DifficultySettings::default());
        assert_eq!(s.enabled_features, default_features());
        assert_eq!(s.data_packs, DataPackConfig::default());
    }
    #[test]
    fn default_features_omitted() {
        let lv = crate::LevelData::from_settings(&LevelSettings::default());
        assert!(!lv.data().unwrap().contains_key("enabled_features"));
        assert!(!lv.data().unwrap().contains_key("singleplayer_uuid"));
    }
}
