//! 26.3 `SavedData` files (`<dir>/data/<namespace>/<path>.dat`: `{data: ..., DataVersion}`),
//! with typed weather, world clock and world border data.
use crate::{DATA_VERSION, Result, check_version, invalid, read_gzip_nbt, write_gzip_nbt};
use mc_nbt::{Compound, CompoundExt, Tag};
use std::path::{Path, PathBuf};

/// `world/data/<ns>/<path>.dat` for server-wide saved data (game_rules, weather, world_clocks,
/// world_gen_settings, scheduled_events, scoreboard, stopwatches, random_sequences, ...).
pub fn global_data_path(world: &Path, id: &str) -> Result<PathBuf> {
    data_path(&world.join("data"), id)
}

/// `world/dimensions/<ns>/<path>/data/<ns>/<path>.dat` for per-dimension saved data
/// (world_border, raids, chunk_tickets, ender_dragon_fight, ...).
pub fn dimension_data_path(world: &Path, dimension: &str, id: &str) -> Result<PathBuf> {
    let dim = crate::normalize_id(dimension)?;
    let (ns, path) = dim.split_once(':').ok_or_else(|| invalid("malformed dimension id"))?;
    data_path(&world.join("dimensions").join(ns).join(path).join("data"), id)
}

fn data_path(base: &Path, id: &str) -> Result<PathBuf> {
    let id = crate::normalize_id(id)?;
    let (ns, path) = id.split_once(':').ok_or_else(|| invalid("malformed saved data id"))?;
    if path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(invalid(format!("unsafe saved data id {id}")));
    }
    Ok(base.join(ns).join(format!("{path}.dat")))
}

/// Read the `data` compound of a saved-data file (checks DataVersion).
pub fn read_saved_data(file: &Path) -> Result<Compound> {
    let root = read_gzip_nbt(file)?;
    check_version(&root)?;
    match root.get("data") {
        Some(Tag::Compound(c)) => Ok(c.clone()),
        _ => Err(invalid(format!("{} has no data compound", file.display()))),
    }
}

/// Write `{data, DataVersion}` atomically (no backup, like `NbtIo.writeCompressed`).
pub fn write_saved_data(file: &Path, data: &Compound, sync: bool) -> Result<()> {
    let mut root = Compound::new();
    root.insert("data".into(), Tag::Compound(data.clone()));
    root.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
    write_gzip_nbt(file, &root, sync, false)
}

/// vanilla: `WeatherData`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Weather {
    pub clear_weather_time: i32,
    pub rain_time: i32,
    pub thunder_time: i32,
    pub raining: bool,
    pub thundering: bool,
}
impl Weather {
    pub const ID: &'static str = "minecraft:weather";
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("rain_time".into(), Tag::Int(self.rain_time));
        c.insert("raining".into(), Tag::Byte(self.raining as i8));
        c.insert("thundering".into(), Tag::Byte(self.thundering as i8));
        c.insert("thunder_time".into(), Tag::Int(self.thunder_time));
        c.insert("clear_weather_time".into(), Tag::Int(self.clear_weather_time));
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let int = |k: &str| c.get_i32(k).ok_or_else(|| invalid(format!("weather: missing {k}")));
        let flag = |k: &str| c.get_bool(k).ok_or_else(|| invalid(format!("weather: missing {k}")));
        Ok(Self {
            clear_weather_time: int("clear_weather_time")?,
            rain_time: int("rain_time")?,
            thunder_time: int("thunder_time")?,
            raining: flag("raining")?,
            thundering: flag("thundering")?,
        })
    }
    pub fn read(world: &Path) -> Result<Self> {
        Self::from_nbt(&read_saved_data(&global_data_path(world, Self::ID)?)?)
    }
    pub fn write(&self, world: &Path, sync: bool) -> Result<()> {
        write_saved_data(&global_data_path(world, Self::ID)?, &self.to_nbt(), sync)
    }
}

/// vanilla: `ClockState` (`partial_tick`, `rate`, `paused` are omitted when default).
#[derive(Clone, Debug, PartialEq)]
pub struct ClockState {
    pub total_ticks: i64,
    pub partial_tick: f32,
    pub rate: f32,
    pub paused: bool,
}
impl ClockState {
    pub fn new(total_ticks: i64) -> Self {
        Self { total_ticks, partial_tick: 0.0, rate: 1.0, paused: false }
    }
    fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("total_ticks".into(), Tag::Long(self.total_ticks));
        if self.partial_tick != 0.0 {
            c.insert("partial_tick".into(), Tag::Float(self.partial_tick));
        }
        if self.rate != 1.0 {
            c.insert("rate".into(), Tag::Float(self.rate));
        }
        if self.paused {
            c.insert("paused".into(), Tag::Byte(1));
        }
        c
    }
    fn from_nbt(c: &Compound) -> Result<Self> {
        let f = |k: &str, d: f32| {
            c.get(k).map_or(Ok(d), |t| t.as_f64().map(|v| v as f32).ok_or_else(|| invalid(format!("clock {k} is not a number"))))
        };
        let rate = f("rate", 1.0)?;
        if rate <= 0.0 || !rate.is_finite() {
            return Err(invalid("clock rate must be positive"));
        }
        Ok(Self {
            total_ticks: c.get_i64("total_ticks").ok_or_else(|| invalid("clock without total_ticks"))?,
            partial_tick: f("partial_tick", 0.0)?,
            rate,
            paused: c.get_bool("paused").unwrap_or(false),
        })
    }
}

/// vanilla: `ServerClockManager` / `PackedClockStates` (`world_clocks.dat`): clock id -> state.
/// `minecraft:overworld` total_ticks is the day time.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WorldClocks {
    pub clocks: Vec<(String, ClockState)>,
}
impl WorldClocks {
    pub const ID: &'static str = "minecraft:world_clocks";
    pub fn get(&self, id: &str) -> Option<&ClockState> {
        self.clocks.iter().find(|(k, _)| k == id).map(|(_, v)| v)
    }
    pub fn set(&mut self, id: &str, state: ClockState) {
        match self.clocks.iter_mut().find(|(k, _)| k == id) {
            Some(slot) => slot.1 = state,
            None => self.clocks.push((id.to_string(), state)),
        }
    }
    /// Overworld clock ticks (= `/time query daytime` basis).
    pub fn overworld_ticks(&self) -> Option<i64> {
        self.get("minecraft:overworld").map(|c| c.total_ticks)
    }
    pub fn to_nbt(&self) -> Compound {
        self.clocks.iter().map(|(k, v)| (k.clone(), Tag::Compound(v.to_nbt()))).collect()
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let mut clocks = Vec::new();
        for (k, v) in c {
            let st = v.as_compound().ok_or_else(|| invalid(format!("clock {k} is not a compound")))?;
            clocks.push((crate::normalize_id(k)?, ClockState::from_nbt(st)?));
        }
        Ok(Self { clocks })
    }
    pub fn read(world: &Path) -> Result<Self> {
        Self::from_nbt(&read_saved_data(&global_data_path(world, Self::ID)?)?)
    }
    pub fn write(&self, world: &Path, sync: bool) -> Result<()> {
        write_saved_data(&global_data_path(world, Self::ID)?, &self.to_nbt(), sync)
    }
}

/// vanilla: `WorldBorder.Settings` (`world_border.dat`, per dimension).
#[derive(Clone, Debug, PartialEq)]
pub struct WorldBorderSettings {
    pub center_x: f64,
    pub center_z: f64,
    pub damage_per_block: f64,
    pub safe_zone: f64,
    pub warning_blocks: i32,
    pub warning_time: i32,
    pub size: f64,
    pub lerp_time: i64,
    pub lerp_target: f64,
}
impl Default for WorldBorderSettings {
    /// `WorldBorder.Settings.DEFAULT`.
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_z: 0.0,
            damage_per_block: 0.2,
            safe_zone: 5.0,
            warning_blocks: 5,
            warning_time: 300,
            size: 5.999_996_8E7,
            lerp_time: 0,
            lerp_target: 0.0,
        }
    }
}
impl WorldBorderSettings {
    pub const ID: &'static str = "minecraft:world_border";
    const MAX_CENTER: f64 = 2.999_998_4E7;
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("center_z".into(), Tag::Double(self.center_z));
        c.insert("damage_per_block".into(), Tag::Double(self.damage_per_block));
        c.insert("warning_time".into(), Tag::Int(self.warning_time));
        c.insert("size".into(), Tag::Double(self.size));
        c.insert("safe_zone".into(), Tag::Double(self.safe_zone));
        c.insert("warning_blocks".into(), Tag::Int(self.warning_blocks));
        c.insert("lerp_target".into(), Tag::Double(self.lerp_target));
        c.insert("lerp_time".into(), Tag::Long(self.lerp_time));
        c.insert("center_x".into(), Tag::Double(self.center_x));
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let d = |k: &str| c.get_f64(k).ok_or_else(|| invalid(format!("world border: missing {k}")));
        let out = Self {
            center_x: d("center_x")?,
            center_z: d("center_z")?,
            damage_per_block: d("damage_per_block")?,
            safe_zone: d("safe_zone")?,
            warning_blocks: c.get_i32("warning_blocks").ok_or_else(|| invalid("world border: missing warning_blocks"))?,
            warning_time: c.get_i32("warning_time").ok_or_else(|| invalid("world border: missing warning_time"))?,
            size: d("size")?,
            lerp_time: c.get_i64("lerp_time").ok_or_else(|| invalid("world border: missing lerp_time"))?,
            lerp_target: d("lerp_target")?,
        };
        out.validate()?;
        Ok(out)
    }
    pub fn validate(&self) -> Result<()> {
        for (name, v) in [("center_x", self.center_x), ("center_z", self.center_z)] {
            if !(-Self::MAX_CENTER..=Self::MAX_CENTER).contains(&v) {
                return Err(invalid(format!("world border {name} outside +-{}", Self::MAX_CENTER)));
            }
        }
        Ok(())
    }
    pub fn read(world: &Path, dimension: &str) -> Result<Self> {
        Self::from_nbt(&read_saved_data(&dimension_data_path(world, dimension, Self::ID)?)?)
    }
    pub fn write(&self, world: &Path, dimension: &str, sync: bool) -> Result<()> {
        self.validate()?;
        write_saved_data(&dimension_data_path(world, dimension, Self::ID)?, &self.to_nbt(), sync)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mcrs-saved-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn paths() {
        let w = Path::new("/w");
        assert_eq!(global_data_path(w, "minecraft:game_rules").unwrap(), Path::new("/w/data/minecraft/game_rules.dat"));
        assert_eq!(global_data_path(w, "maps/last_id").unwrap(), Path::new("/w/data/minecraft/maps/last_id.dat"));
        assert_eq!(
            dimension_data_path(w, "minecraft:the_nether", "world_border").unwrap(),
            Path::new("/w/dimensions/minecraft/the_nether/data/minecraft/world_border.dat")
        );
        assert!(global_data_path(w, "minecraft:../x").is_err());
        assert!(global_data_path(w, "minecraft:a//b").is_err());
    }
    #[test]
    fn weather_clock_border_roundtrip() {
        let w = tmp("rt");
        let wx = Weather { clear_weather_time: 5, rain_time: 600, thunder_time: 900, raining: true, thundering: false };
        wx.write(&w, true).unwrap();
        assert_eq!(Weather::read(&w).unwrap(), wx);
        let mut clocks = WorldClocks::default();
        clocks.set("minecraft:overworld", ClockState::new(6000));
        clocks.set("minecraft:the_end", ClockState { total_ticks: 5, partial_tick: 0.5, rate: 2.0, paused: true });
        clocks.write(&w, true).unwrap();
        let back = WorldClocks::read(&w).unwrap();
        assert_eq!(back, clocks);
        assert_eq!(back.overworld_ticks(), Some(6000));
        // default fields are omitted like the vanilla codec
        let nbt = clocks.to_nbt();
        assert_eq!(nbt.get_compound("minecraft:overworld").unwrap().len(), 1);
        let b = WorldBorderSettings { center_x: 10.0, size: 100.0, lerp_target: 100.0, ..Default::default() };
        b.write(&w, "minecraft:overworld", true).unwrap();
        assert_eq!(WorldBorderSettings::read(&w, "minecraft:overworld").unwrap(), b);
        let bad = WorldBorderSettings { center_x: 3.0e7, ..Default::default() };
        assert!(bad.write(&w, "minecraft:overworld", true).is_err());
        std::fs::remove_dir_all(w).unwrap();
    }
    #[test]
    fn clock_rate_must_be_positive() {
        let mut c = Compound::new();
        c.insert("total_ticks".into(), Tag::Long(1));
        c.insert("rate".into(), Tag::Float(0.0));
        assert!(ClockState::from_nbt(&c).is_err());
    }
}
