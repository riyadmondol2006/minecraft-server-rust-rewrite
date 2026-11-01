//! DFU type references (`References`) and type templates (`DSL`).

use std::sync::Arc;

/// vanilla: net.minecraft.util.datafix.fixes.References
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TypeRef {
    Level,
    LightweightLevel,
    Player,
    Chunk,
    Hotbar,
    Options,
    Structure,
    Stats,
    SavedDataCommandStorage,
    SavedDataCustomBossEvents,
    SavedDataEnderDragonFight,
    SavedDataGameRules,
    SavedDataTickets,
    SavedDataMapData,
    SavedDataMapIndex,
    SavedDataRaids,
    SavedDataRandomSequences,
    SavedDataScheduledEvents,
    SavedDataScoreboard,
    SavedDataStopwatches,
    SavedDataStructureFeatureIndices,
    SavedDataWanderingTrader,
    SavedDataWeather,
    SavedDataWorldBorder,
    SavedDataWorldClocks,
    SavedDataWorldGenSettings,
    Advancements,
    PoiChunk,
    EntityChunk,
    DebugProfile,
    BlockEntity,
    ItemStack,
    BlockState,
    FlatBlockState,
    DataComponents,
    VillagerTrade,
    Particle,
    TextComponent,
    EntityEquipment,
    EntityName,
    EntityTree,
    Entity,
    BlockName,
    ItemName,
    GameEventName,
    UntaggedSpawner,
    StructureFeature,
    Objective,
    Team,
    Recipe,
    Biome,
    MultiNoiseBiomeSourceParameterList,
    WorldGenSettings,
}

pub const ALL_TYPES: usize = TypeRef::WorldGenSettings as usize + 1;

impl TypeRef {
    pub fn index(self) -> usize {
        self as usize
    }
    /// The `References` type name.
    pub fn name(self) -> &'static str {
        use TypeRef::*;
        match self {
            Level => "level",
            LightweightLevel => "lightweight_level",
            Player => "player",
            Chunk => "chunk",
            Hotbar => "hotbar",
            Options => "options",
            Structure => "structure",
            Stats => "stats",
            SavedDataCommandStorage => "saved_data/command_storage",
            SavedDataCustomBossEvents => "saved_data/custom_boss_events",
            SavedDataEnderDragonFight => "saved_data/ender_dragon_fight",
            SavedDataGameRules => "saved_data/game_rules",
            SavedDataTickets => "saved_data/tickets",
            SavedDataMapData => "saved_data/map_data",
            SavedDataMapIndex => "saved_data/idcounts",
            SavedDataRaids => "saved_data/raids",
            SavedDataRandomSequences => "saved_data/random_sequences",
            SavedDataScheduledEvents => "saved_data/scheduled_events",
            SavedDataScoreboard => "saved_data/scoreboard",
            SavedDataStopwatches => "saved_data/stopwatches",
            SavedDataStructureFeatureIndices => "saved_data/structure_feature_indices",
            SavedDataWanderingTrader => "saved_data/wandering_trader",
            SavedDataWeather => "saved_data/weather",
            SavedDataWorldBorder => "saved_data/world_border",
            SavedDataWorldClocks => "saved_data/world_clocks",
            SavedDataWorldGenSettings => "saved_data/world_gen_settings",
            Advancements => "advancements",
            PoiChunk => "poi_chunk",
            EntityChunk => "entity_chunk",
            DebugProfile => "debug_profile",
            BlockEntity => "block_entity",
            ItemStack => "item_stack",
            BlockState => "block_state",
            FlatBlockState => "flat_block_state",
            DataComponents => "data_components",
            VillagerTrade => "villager_trade",
            Particle => "particle",
            TextComponent => "text_component",
            EntityEquipment => "entity_equipment",
            EntityName => "entity_name",
            EntityTree => "entity_tree",
            Entity => "entity",
            BlockName => "block_name",
            ItemName => "item_name",
            GameEventName => "game_event_name",
            UntaggedSpawner => "untagged_spawner",
            StructureFeature => "structure_feature",
            Objective => "objective",
            Team => "team",
            Recipe => "recipe",
            Biome => "biome",
            MultiNoiseBiomeSourceParameterList => "multi_noise_biome_source_parameter_list",
            WorldGenSettings => "world_gen_settings",
        }
    }
}

/// Read hooks (`DSL.hook`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookKind {
    /// V705.ADD_NAMES (ids for BlockEntityTag/EntityTag from the item id); write = identity.
    AddNames,
    /// V3818_5.UNPACK_PLAIN_ID (a plain string item becomes {id, count: 1}); write = identity.
    UnpackPlainId,
    /// V1451_6 UNPACK_OBJECTIVE_ID / REPACK_OBJECTIVE_ID.
    Objective,
}

/// Which tagged-choice map a [`T::Choice`] uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceMap {
    Entities,
    BlockEntities,
}

/// A type template (subset of DSL used by the vanilla schemas).
#[derive(Clone, Debug)]
pub enum T {
    /// `DSL.remainder()`
    Remainder,
    /// `constType(namespacedString())` (decode: string, `ensureNamespaced`)
    NsString,
    /// `constType(string())`
    Str,
    /// `constType(intType())`
    Int,
    /// `References.X.in(schema)`
    Ref(TypeRef),
    /// `DSL.field(name, T)` (required)
    Field(&'static str, Arc<T>),
    /// `DSL.optional(DSL.field(name, T))`
    Opt(&'static str, Arc<T>),
    /// `DSL.and(...)`: every part views the same value
    And(Vec<T>),
    /// `DSL.list(T)`
    List(Arc<T>),
    /// `DSL.compoundList(K, V)`
    CompoundList(Arc<T>, Arc<T>),
    /// `DSL.or(A, B)`
    Or(Arc<T>, Arc<T>),
    /// `DSL.taggedChoiceLazy("id", namespacedString(), entityTypes | blockEntityTypes)`
    Choice(ChoiceMap),
    /// `DSL.taggedChoice(key, string(), map)` with an inline map (key not namespaced)
    StrChoice(&'static str, Arc<Vec<(&'static str, T)>>),
    /// `DSL.hook(T, read, write)`
    Hook(Arc<T>, HookKind),
}

// --------------------------------------------------------------------- builders
pub fn r(t: TypeRef) -> T {
    T::Ref(t)
}
pub fn list(t: T) -> T {
    T::List(Arc::new(t))
}
pub fn or(a: T, b: T) -> T {
    T::Or(Arc::new(a), Arc::new(b))
}
pub fn field(name: &'static str, t: T) -> T {
    T::Field(name, Arc::new(t))
}
pub fn opt(name: &'static str, t: T) -> T {
    T::Opt(name, Arc::new(t))
}
pub fn compound_list(k: T, v: T) -> T {
    T::CompoundList(Arc::new(k), Arc::new(v))
}
pub fn hook(t: T, h: HookKind) -> T {
    T::Hook(Arc::new(t), h)
}
/// `DSL.optionalFields(n1, t1, ...)` = optional fields + remainder.
pub fn ofields(pairs: Vec<(&'static str, T)>) -> T {
    let mut parts: Vec<T> = pairs.into_iter().map(|(n, t)| opt(n, t)).collect();
    parts.push(T::Remainder);
    T::And(parts)
}
/// `DSL.optionalFields(n1, t1, ..., rest)` without remainder.
pub fn ofields_rest(pairs: Vec<(&'static str, T)>, rest: T) -> T {
    let mut parts: Vec<T> = pairs.into_iter().map(|(n, t)| opt(n, t)).collect();
    parts.push(rest);
    T::And(parts)
}
/// `DSL.fields(n1, t1, ...)` = required fields + remainder.
pub fn fields(pairs: Vec<(&'static str, T)>) -> T {
    let mut parts: Vec<T> = pairs.into_iter().map(|(n, t)| field(n, t)).collect();
    parts.push(T::Remainder);
    T::And(parts)
}
pub fn and(parts: Vec<T>) -> T {
    T::And(parts)
}

#[macro_export]
macro_rules! of {
    ($($n:expr => $t:expr),* $(,)?) => { $crate::types::ofields(vec![$(($n, $t)),*]) };
}
