//! Vanilla DataFixerUpper upgrades of older Minecraft Java Edition records to DataVersion 5023
//! (26.3), ported from `net.minecraft.util.datafix` (DataFixers, schemas, fixes).
//!
//! ```no_run
//! # use mc_datafix::{upgrade, DataKind, ChunkContext};
//! # let nbt = mc_nbt::Compound::new();
//! let upgraded = upgrade(DataKind::Chunk(ChunkContext::overworld()), nbt, 3465)?;
//! # Ok::<(), mc_datafix::Error>(())
//! ```
//!
//! Records older than [`MIN_SUPPORTED_VERSION`] are refused with [`Error::Unsupported`]; the
//! input is never returned half-upgraded. See the crate README for coverage and verification.

mod data;
pub mod engine;
pub mod fixes;
pub mod hooks;
pub mod ident;
pub mod schema;
pub mod text;
pub mod types;
pub mod value;

pub use types::TypeRef;
pub use value::{Map, Value};

use mc_nbt::Compound;

/// DataVersion of 26.3.
pub const CURRENT_VERSION: i32 = 5023;
/// Oldest DataVersion this crate upgrades (every vanilla fix after it is implemented).
pub const MIN_SUPPORTED_VERSION: i32 = 2852;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported DataVersion {from}: mc-datafix upgrades records from {min} (1.18) onwards")]
    Unsupported { from: i32, min: i32 },
    #[error("DataVersion {from} is newer than this server ({current})")]
    Newer { from: i32, current: i32 },
    #[error("record does not decode like vanilla DFU expects: {0}")]
    Decode(String),
    #[error("fix {fix} ({key}): {msg}")]
    Fix { fix: &'static str, key: u32, msg: String },
    #[error("{0}")]
    Msg(String),
}

impl Error {
    pub fn msg(m: impl Into<String>) -> Error {
        Error::Msg(m.into())
    }
    pub(crate) fn in_fix(self, fix: &'static str, key: u32) -> Error {
        match self {
            Error::Msg(msg) => Error::Fix { fix, key, msg },
            other => other,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Chunk datafixing context (vanilla `ChunkMap.getChunkDataFixContextTag`): the dimension id and
/// the chunk generator type (`minecraft:noise`, `minecraft:flat`, `minecraft:debug`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkContext {
    pub dimension: String,
    pub generator: Option<String>,
}

impl ChunkContext {
    pub fn new(dimension: &str, generator: Option<&str>) -> Self {
        ChunkContext { dimension: dimension.to_owned(), generator: generator.map(str::to_owned) }
    }
    pub fn overworld() -> Self {
        Self::new("minecraft:overworld", Some("minecraft:noise"))
    }
}

/// Context available to fixes (vanilla injects `__context` into chunk tags).
#[derive(Clone, Debug, Default)]
pub struct UpgradeContext {
    pub chunk: Option<ChunkContext>,
}

/// Saved data files (`world/data/*.dat`), by vanilla `DataFixTypes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedData {
    CommandStorage,
    CustomBossEvents,
    EnderDragonFight,
    GameRules,
    /// `chunks.dat` (forced chunks) / 26.x `tickets.dat`
    Tickets,
    MapData,
    /// `idcounts.dat`
    MapIndex,
    Raids,
    RandomSequences,
    ScheduledEvents,
    Scoreboard,
    Stopwatches,
    StructureFeatureIndices,
    WanderingTrader,
    Weather,
    WorldBorder,
    WorldClocks,
    WorldGenSettings,
}

impl SavedData {
    pub fn type_ref(self) -> TypeRef {
        use SavedData::*;
        match self {
            CommandStorage => TypeRef::SavedDataCommandStorage,
            CustomBossEvents => TypeRef::SavedDataCustomBossEvents,
            EnderDragonFight => TypeRef::SavedDataEnderDragonFight,
            GameRules => TypeRef::SavedDataGameRules,
            Tickets => TypeRef::SavedDataTickets,
            MapData => TypeRef::SavedDataMapData,
            MapIndex => TypeRef::SavedDataMapIndex,
            Raids => TypeRef::SavedDataRaids,
            RandomSequences => TypeRef::SavedDataRandomSequences,
            ScheduledEvents => TypeRef::SavedDataScheduledEvents,
            Scoreboard => TypeRef::SavedDataScoreboard,
            Stopwatches => TypeRef::SavedDataStopwatches,
            StructureFeatureIndices => TypeRef::SavedDataStructureFeatureIndices,
            WanderingTrader => TypeRef::SavedDataWanderingTrader,
            Weather => TypeRef::SavedDataWeather,
            WorldBorder => TypeRef::SavedDataWorldBorder,
            WorldClocks => TypeRef::SavedDataWorldClocks,
            WorldGenSettings => TypeRef::SavedDataWorldGenSettings,
        }
    }
    /// The saved-data type of a 26.x `data/<namespace>/<path>.dat` file (path without `.dat`).
    pub fn from_path(namespace: &str, path: &str) -> Option<SavedData> {
        if path == "command_storage" {
            return Some(SavedData::CommandStorage);
        }
        if namespace != "minecraft" {
            return None;
        }
        Some(match path {
            "custom_boss_events" => SavedData::CustomBossEvents,
            "ender_dragon_fight" => SavedData::EnderDragonFight,
            "game_rules" => SavedData::GameRules,
            "chunk_tickets" => SavedData::Tickets,
            "maps/last_id" => SavedData::MapIndex,
            p if p.starts_with("maps/") => SavedData::MapData,
            "raids" | "raids_end" => SavedData::Raids,
            "random_sequences" => SavedData::RandomSequences,
            "scheduled_events" => SavedData::ScheduledEvents,
            "scoreboard" => SavedData::Scoreboard,
            "stopwatches" => SavedData::Stopwatches,
            "wandering_trader" => SavedData::WanderingTrader,
            "weather" => SavedData::Weather,
            "world_border" => SavedData::WorldBorder,
            "world_clocks" => SavedData::WorldClocks,
            "world_gen_settings" => SavedData::WorldGenSettings,
            _ => return None,
        })
    }
    /// The saved-data type of a pre-26.x `data/<name>.dat` file name (without `.dat`).
    pub fn from_legacy_file_name(name: &str) -> Option<SavedData> {
        Some(match name {
            "raids" | "raids_end" => SavedData::Raids,
            "scoreboard" => SavedData::Scoreboard,
            "idcounts" => SavedData::MapIndex,
            "chunks" => SavedData::Tickets,
            "random_sequences" => SavedData::RandomSequences,
            n if n.starts_with("map_") => SavedData::MapData,
            n if n.starts_with("command_storage_") => SavedData::CommandStorage,
            _ => return None,
        })
    }
}

/// The kind of record being upgraded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataKind {
    /// A region chunk (`region/*.mca`), with its dimension context.
    Chunk(ChunkContext),
    /// An entity chunk (`entities/*.mca`).
    Entities,
    /// A POI chunk (`poi/*.mca`).
    Poi,
    /// A player file (`playerdata/<uuid>.dat`, `players/data/<uuid>.dat`).
    Player,
    /// The `Data` compound of `level.dat`.
    Level,
    /// A saved-data file (whole file NBT: `{data: {...}, DataVersion}`).
    SavedData(SavedData),
    /// A structure template (`.nbt`).
    StructureTemplate,
    /// `stats/<uuid>.json` content as NBT-like value.
    Stats,
    /// `advancements/<uuid>.json` content as NBT-like value.
    Advancements,
    /// Any `References` type, for tools and tests.
    Raw(TypeRef),
}

impl DataKind {
    pub fn type_ref(&self) -> TypeRef {
        match self {
            DataKind::Chunk(_) => TypeRef::Chunk,
            DataKind::Entities => TypeRef::EntityChunk,
            DataKind::Poi => TypeRef::PoiChunk,
            DataKind::Player => TypeRef::Player,
            DataKind::Level => TypeRef::Level,
            DataKind::SavedData(s) => s.type_ref(),
            DataKind::StructureTemplate => TypeRef::Structure,
            DataKind::Stats => TypeRef::Stats,
            DataKind::Advancements => TypeRef::Advancements,
            DataKind::Raw(t) => *t,
        }
    }
}

/// Upgrade `nbt` (a record of `kind` written at `from_version`) to [`CURRENT_VERSION`], producing
/// what vanilla 26.3 produces. `DataVersion` at the root is set to 5023 when the input had one
/// (for [`DataKind::Level`], `DataVersion` inside the `Data` compound).
pub fn upgrade(kind: DataKind, nbt: Compound, from_version: i32) -> Result<Compound> {
    upgrade_to(kind, nbt, from_version, CURRENT_VERSION)
}

/// [`upgrade`] to an intermediate DataVersion `to_version` (vanilla `DataFixer.update` with a
/// target version); used for differential testing of partial fix ranges.
pub fn upgrade_to(kind: DataKind, nbt: Compound, from_version: i32, to_version: i32) -> Result<Compound> {
    let mut v = Value::Compound(Value::from_compound(nbt));
    upgrade_value_to(&kind, &mut v, from_version, to_version)?;
    match v {
        Value::Compound(m) => Ok(Value::to_compound(&m)),
        _ => Err(Error::msg("upgraded record is not a compound")),
    }
}

/// [`upgrade`] on a [`Value`] in place. On error `v` may be partially modified; callers must
/// discard it (the public [`upgrade`] consumes its input).
pub fn upgrade_value(kind: &DataKind, v: &mut Value, from_version: i32) -> Result<()> {
    upgrade_value_to(kind, v, from_version, CURRENT_VERSION)
}

fn upgrade_value_to(kind: &DataKind, v: &mut Value, from_version: i32, to_version: i32) -> Result<()> {
    if from_version > CURRENT_VERSION {
        return Err(Error::Newer { from: from_version, current: CURRENT_VERSION });
    }
    if from_version < MIN_SUPPORTED_VERSION {
        return Err(Error::Unsupported { from: from_version, min: MIN_SUPPORTED_VERSION });
    }
    let ctx = UpgradeContext {
        chunk: match kind {
            DataKind::Chunk(c) => Some(c.clone()),
            _ => None,
        },
    };
    let had_version = v.has("DataVersion");
    // vanilla callers that use DataFixTypes.wrapCodec (saved data) fix the record without it
    let saved_version = if matches!(kind, DataKind::SavedData(_)) { v.remove("DataVersion") } else { None };
    if let (DataKind::Chunk(c), Value::Compound(m)) = (kind, &mut *v) {
        // vanilla SimpleRegionStorage.injectDatafixingContext
        let mut ctx_tag = Map::new();
        ctx_tag.insert("dimension".into(), Value::str(c.dimension.clone()));
        if let Some(g) = &c.generator {
            ctx_tag.insert("generator".into(), Value::str(g.clone()));
        }
        m.insert("__context".into(), Value::Compound(ctx_tag));
    }
    let to_version = to_version.min(CURRENT_VERSION);
    engine::run(fixes::all(), kind.type_ref(), v, from_version, to_version, &ctx)?;
    if matches!(kind, DataKind::Chunk(_)) {
        v.remove("__context");
    }
    match kind {
        DataKind::Level => v.set("DataVersion", Value::Int(to_version)),
        _ if had_version || saved_version.is_some() => v.set("DataVersion", Value::Int(to_version)),
        _ => {}
    }
    Ok(())
}

/// DataVersion vanilla assumes for stats/advancements files without one.
pub const JSON_DEFAULT_VERSION: i32 = 1343;

/// Upgrade a player stats file (`stats/<uuid>.json`) or advancements file
/// (`advancements/<uuid>.json`), which vanilla parses with `StrictJsonParser` and fixes with
/// `JsonOps` (vanilla: ServerStatsCounter.parse, PlayerAdvancements via DataFixTypes.wrapCodec).
/// The version is the file's `DataVersion` (default 1343, i.e. refused as unsupported). Returns
/// the fixed JSON tree with `DataVersion` set to 5023. Only [`DataKind::Stats`] and
/// [`DataKind::Advancements`] are accepted.
pub fn upgrade_json(kind: DataKind, json: &str) -> Result<text::Json> {
    use text::Json;
    let advancements = match kind {
        DataKind::Advancements => true,
        DataKind::Stats => false,
        _ => return Err(Error::msg("upgrade_json: only stats and advancements are JSON records")),
    };
    let root = text::parse_strict(json).map_err(Error::Decode)?;
    if !matches!(root, Json::Object(_)) {
        return Err(Error::Decode("JSON root is not an object".into()));
    }
    let from = json_data_version(&root);
    let mut v = text::json_to_value(&root).unwrap_or_else(|| Value::Compound(Map::new()));
    // stats keep DataVersion in the fixed data; wrapCodec (advancements) removes it first
    v.remove("DataVersion");
    upgrade_value(&kind, &mut v, from)?;
    let mut out = text::value_to_json(&v);
    if let Json::Object(entries) = &mut out {
        if advancements {
            // `done` is the only boolean of the advancements format (AdvancementProgress)
            for (_, e) in entries.iter_mut() {
                if let Json::Object(fields) = e {
                    for (k, f) in fields.iter_mut() {
                        if k == "done"
                            && let Json::Number(n) = f
                        {
                            *f = Json::Bool(n != "0");
                        }
                    }
                }
            }
        }
        entries.retain(|(k, _)| k != "DataVersion");
        entries.push(("DataVersion".into(), Json::Number(CURRENT_VERSION.to_string())));
    }
    Ok(out)
}

/// `DataVersion` of a stats/advancements JSON root as vanilla reads it (`JsonOps.getNumberValue`
/// then `intValue`), [`JSON_DEFAULT_VERSION`] when absent or not a number.
pub fn json_data_version(root: &text::Json) -> i32 {
    match root.get("DataVersion") {
        Some(text::Json::Number(n)) => match n.parse::<i64>() {
            Ok(l) => l as i32,
            Err(_) => n.parse::<f64>().ok().filter(|d| d.is_finite()).map(|d| d.trunc() as i64 as i32).unwrap_or(JSON_DEFAULT_VERSION),
        },
        Some(text::Json::Bool(b)) => *b as i32,
        _ => JSON_DEFAULT_VERSION,
    }
}

/// The DataVersion of a record (`DataVersion` at the root), if present and numeric.
pub fn data_version(nbt: &Compound) -> Option<i32> {
    nbt.get("DataVersion")?.as_i32()
}
