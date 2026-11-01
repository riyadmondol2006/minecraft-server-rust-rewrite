# mc-datafix

Upgrades records written by older Minecraft Java Edition servers to **DataVersion 5023 (26.3)**.
The output is what the vanilla DataFixerUpper (`net.minecraft.util.datafix.DataFixers`, DFU 10.0.21)
produces for the same input. It covers chunks, entity chunks, POI chunks, player data, `level.dat`,
saved data, structure templates, stats and advancements.

**Supported input: DataVersion ≥ 2852** (late 1.18 development versions onward; 1.18 release =
2860, 1.18.2 = 2975). Older records are refused with `Error::Unsupported`. They are never returned half-upgraded.

## API

```rust
use mc_datafix::{upgrade, upgrade_json, data_version, DataKind, ChunkContext, SavedData};

// region/<r.x.z.mca> chunk: the dimension + generator type are the vanilla datafixing context
let from = data_version(&chunk).ok_or("no DataVersion")?;
let chunk = upgrade(DataKind::Chunk(ChunkContext::new("minecraft:overworld", Some("minecraft:noise"))), chunk, from)?;

let entities = upgrade(DataKind::Entities, entities, from)?;      // entities/*.mca
let poi      = upgrade(DataKind::Poi, poi, from)?;                // poi/*.mca
let player   = upgrade(DataKind::Player, player, from)?;          // players/data/<uuid>.dat
let data     = upgrade(DataKind::Level, level_dat_data, from)?;   // the `Data` compound of level.dat
let raids    = upgrade(DataKind::SavedData(SavedData::Raids), raids, from)?;
let stats    = upgrade_json(DataKind::Stats, &stats_json_text)?;  // stats/<uuid>.json -> text::Json
```

| item | meaning |
|---|---|
| `upgrade(kind, Compound, from) -> Result<Compound>` | Upgrades one record to 5023. Sets `DataVersion` to 5023 if the input had one (always for `Level`). |
| `upgrade_to(kind, nbt, from, to)` | Upgrades to an intermediate version (vanilla `DataFixer.update` with a target). Used for differential tests. |
| `upgrade_value(&kind, &mut Value, from)` | In-place variant. On error the value is partially modified and must be discarded. |
| `upgrade_json(kind, &str) -> Result<text::Json>` | Stats/advancements JSON, fixed like vanilla `JsonOps`. Version is the file's `DataVersion` (vanilla default 1343, which is refused). |
| `DataKind` | `Chunk(ChunkContext)`, `Entities`, `Poi`, `Player`, `Level`, `SavedData(SavedData)`, `StructureTemplate`, `Stats`, `Advancements`, `Raw(TypeRef)` (any DFU type reference, e.g. `TypeRef::ItemStack`). |
| `SavedData::from_path(ns, path)` / `from_legacy_file_name(stem)` | Maps a saved-data file to its vanilla `DataFixTypes`. Handles the 26.x layout `data/<ns>/<path>.dat` (incl. `maps/…`) and the pre-26.1 `data/<name>.dat`. |
| `Error` | `Unsupported{from,min}` (< 2852), `Newer{from,current}` (> 5023), `Decode` (the root does not match the source schema), `Fix{fix,key,msg}`, `Msg`. |

Contract for callers (the storage/server layer):
- Records already at 5023 are returned unchanged.
- On `Err`, keep the original bytes on disk and never write a partial result.
- Write the upgraded record back only after `upgrade` succeeded.
- Saved data: pass the whole file root. `DataVersion` is removed before fixing (as vanilla's
  `DataFixTypes.wrapCodec` does) and set to 5023 afterwards.

## What is ported

- **Every vanilla fixer registered after 2852** in `DataFixers.addFixers`: 186 fixes at 143
  version keys, from 2967 (`StructureSettingsFlattenFix`) to 5016 (`UnfilledBuriedTreasureMapFix`).
  `tests/schedule.rs` checks the registered schedule against the vanilla list. Deliberately not
  ported:
  - client-only fixes: `Options*`, `DebugProfile*`, `EmptyItemInHotbarFix`;
  - `WorldGenSettingsDisallowOldCustomWorldsFix` (key 2852, never applies to supported input);
  - the FileFixerUpper file fixes (see *Not implemented*).
- **Schemas** V1460 → V5000 as type trees (`src/schema.rs`): every entity, block entity, item
  stack, data component, text component, particle, villager trade and equipment type that a fix
  can reach.
- **The DFU type-driven traversal semantics** (`src/engine.rs`):
  - one decode with the fix's input schema;
  - bottom-up rewriting of recursive types, top-down for the rest;
  - `optional` fields that fail to decode fall back to "absent", so one unknown entity id
    leaves its whole list untyped, exactly like vanilla;
  - an unknown tagged-choice id is a decode failure;
  - `Or(block entity, remainder)` for chunk block entities;
  - the remainder keeps stale copies of typed fields;
  - namespacing of `NamespacedString` values on read;
  - the vanilla read hooks: V704/V705 `ADD_NAMES`, V3818_5, V1451_6.
- **Vanilla quirks**, reproduced on purpose because vanilla output contains them:
  - `EquipmentFormatFix` leaves stale `ArmorItems`/`HandItems`/`body_armor_item`/`saddle` behind;
  - `AreaEffectCloudCustomParticleFix` keeps the stale `Particle`;
  - `BoatSplitFix` keeps `Type`;
  - `AddFieldFix` (4424) nests the locator bar icon;
  - `BlendingDataFix` adds `blending_data` to every overworld chunk with a non-skipped status;
  - Gson lenient/strict JSON, `GsonHelper.toStableString` key order, Java
    `Float/Double.toString`, `JsonOps → NbtOps` number narrowing;
  - Java `HashMap`/`HashSet` iteration order where a fix depends on it.
- **Chunk datafixing context**: `__context` (`dimension`, `generator`) is injected and removed
  like `SimpleRegionStorage.upgradeChunkTag`.

## Coverage and measured results

The verification worlds were generated with the official servers (sha1-verified from Mojang's
manifest). Each one is small: a fixed seed, 3 dimensions with forceloaded areas, every container
type filled with enchanted, named, dyed, written, potion and firework items, signs and hanging signs,
banners, skulls, decorated pots, a spawner, a beehive with a bee, a lectern, a jukebox, furnaces,
campfires and the newer blocks of each version (crafter, trial spawner, vault, ...). It also has
about 60 entity types: mobs with equipment and passengers, villagers and zombie villagers, wolves,
cats, horses, llamas, paintings, item frames, armor stands, displays, boats, chest boats,
minecarts, area effect clouds, projectiles and so on, each where its version has it. Finally a real
player (bot) with inventory, ender chest and stats, plus scoreboard, bossbar, command storage,
raids and world border.

**A — official DFU per record** (`tools/oracle_all.sh`): every record goes through vanilla 26.3
`DataFixers.getDataFixer().update(...)` (in-process, `oracle/DatafixOracle.java`) and through
mc-datafix. Results are compared with exact NBT equality (compound key order ignored; floats
compared bitwise; `DataVersion` removed on both sides because vanilla callers set it, not the
fixer). JSON records are compared with exact JSON equality. Numbers below are exact matches /
records.

| world (DataVersion) | region chunks | entity chunks | POI chunks | player | level.dat | saved data | stats | advancements |
|---|---|---|---|---|---|---|---|---|
| 1.18.2 (2975)  | 3993/3993 | 69/69 | 14/14 | 1/1 | 1/1 | 8/8 | 1/1 | 1/1 |
| 1.19.4 (3337)  | 3993/3993 | 79/79 | 13/13 | 1/1 | 1/1 | 8/8 | 1/1 | 1/1 |
| 1.20.1 (3465)  | 3993/3993 | 79/79 | 12/12 | 1/1 | 1/1 | 9/9 | 1/1 | 1/1 |
| 1.20.6 (3839)  | 3634/3634 | 59/59 | 11/11 | 1/1 | 1/1 | 9/9 | 1/1 | 1/1 |
| 1.21.1 (3955)  | 3634/3634 | 59/59 | 11/11 | 1/1 | 1/1 | 9/9 | 1/1 | 1/1 |
| 1.21.4 (4189)  | 3634/3634 | 58/58 | 6/6   | 1/1 | 1/1 | 9/9 | 1/1 | 1/1 |
| 1.21.11 (4671) | 3599/3599 | 95/95 | 7/7   | 1/1 | 1/1 | 9/9 | 1/1 | 1/1 |
| 26.2 (4903)    | 3634/3634 | 86/86 | 8/8   | 1/1 | 1/1 | 20/20 | 1/1 | 1/1 |

The saved data covered: command storage, raids (3 dimensions), scoreboard, chunk tickets
(3 dimensions), random sequences (1.20+). For 26.2 also custom boss events, ender dragon fight,
game rules, scheduled events, stopwatches, weather, world border (3), world clocks and world gen
settings.

**B — official `--forceUpgrade`, end to end** (`tools/upgrade_all.sh`, test
`differential.rs`). A copy of each world is upgraded by `java -jar server.jar --forceUpgrade` (26.3)
and compared record by record with mc-datafix applied to the original:

| world | region + entity + POI records exact | not rewritten by vanilla (excluded) |
|---|---|---|
| 1.18.2 | 4074/4074 | 2 |
| 1.19.4 | 4084/4084 | 1 |
| 1.20.1 | 4083/4083 | 1 |
| 1.20.6 | 3703/3703 | 1 |
| 1.21.1 | 3702/3702 | 2 |
| 1.21.4 | 3698/3698 | 0 |
| 1.21.11 | 3699/3699 | 2 |
| 26.2 | 3728/3728 | 0 |

"Not rewritten" means that vanilla left the record at its old DataVersion. This is a vanilla race:
`RegionStorageUpgrader.upgrade` closes the storage without joining the last write, and
`IOWorker.close` sets `shutdownRequested` before the queued store runs. As a result the last chunk
of a storage is sometimes dropped (always an entity chunk here). Those records are covered by A,
where they match.

**C — committed regression fixtures** (`tests/fixtures/`), generated by the official DFU (no
Mojang jar needed to run them):
- 38 NBT records: item stacks at 2975/3337/3465/3839/4189, entity chunks (incl. an unknown
  modded entity), chunks at 2975/3465/3700/3955, POI, player, level, raids, tickets,
  scoreboard, map data and a structure template;
- 4 JSON records: stats with item/block renames and namespacing; advancements with the
  cat-variant criteria, lodestone move and stonecutter renames.

**Coverage by version range and kind**

| from DataVersion | chunks / entities / POI | player / level / saved data / structures | stats / advancements |
|---|---|---|---|
| 2852 – 5023 (1.18 → 26.3) | complete, verified (A, B, C) | complete, verified (A, C); structure templates only via fixtures (C) | complete, verified (A, C) |
| 1451 – 2851 (1.13 – 1.17.x) | **not supported**: `Error::Unsupported` | same | same |
| < 1451 (pre-1.13 / pre-flattening) | **not supported**: `Error::Unsupported` | same | same |

## Not implemented / known limitations

- **Pre-1.18 data (DataVersion < 2852)** is refused. Porting it would mean V99–V2851 schemas and
  ~400 fixers, including the 1.13 flattening and the 1.18 chunk height/biome rewrite.
- **File fixes** (`FileFixerUpper`) are not record upgrades and are not part of this crate:
  - 4772: `DimensionStorageFileFix`, `PlayerStorageFileFix`, `LevelDatToSavedDataFileFix`,
    `ResourcePackLocationFileFix`, `RemoveObsoleteFilesFileFix`;
  - 4773: `GeneratedStructuresRenameFileFix`;
  - 4899: `ReenableSpectatorsGenerateChunksInHardcoreWorldsFileFix`.

  They move files from the pre-26.1 world layout to the 26.x one (`dimensions/…`,
  `players/…`, saved data split out of `level.dat`). The record fixes for these versions *are*
  implemented (e.g. `LevelDatToSavedDataPreparationFix`). The storage/server layer has to move
  the files.
- **Chunk-level migrations outside DFU** belong to world generation / the chunk loader:
  `UpgradeData`, below-zero retrogen (`below_zero_retrogen`), terrain blending
  (`blending_data`). mc-datafix produces exactly the fields vanilla's loader reads
  (`blending_data`, `below_zero_retrogen`, `UpgradeData`, `Status`), so the loader can act on
  them.
- **Undecodable root**: vanilla logs the error and returns the input unchanged. mc-datafix
  returns `Error::Decode`, so the caller can keep the original. Fields that fail to decode
  inside a record behave as in vanilla (they stay untyped).
- **Decodability is evaluated per fix with that fix's input schema.** DFU decodes once with the
  source schema. The two differ only for ids that are unknown at the source version but
  registered by a later schema (e.g. a modded or future entity id appearing in old data). No
  record in the verification worlds hits this.
- `Raw(TypeRef)` with a *recursive* root type (e.g. `Raw(TypeRef::Entity)`) does not reproduce
  the stale-field quirks that DFU produces at the root of such a type. Chunks, entity chunks and
  player data (the real roots) are exact.
- A JSON `null` inside a text component is dropped. Vanilla converts it to an NBT `EndTag`, which
  cannot be written to disk anyway.
- `upgrade_json` returns advancement `done` values as JSON booleans, which is the vanilla
  `AdvancementProgress` format. A file with a numeric `done` is normalised.
- Throughput: about 1.5 ms per record in a release build, including decompression and comparison
  (`diffworld regions` on the 1.18.2 world: 4076 records in 6.4 s, single thread).

## Reproducing the verification

Requirements: Java 21 (old servers, `$JAVA21`) and Java 25 (`/usr/bin/java`, 26.x), the
official `server.jar` (26.3) at the repository root, and `reference/server-26.3.jar` (oracle
classpath). Everything is written under `run/datafix/` (gitignored; override with `$DATAFIX_RUN`).
Servers use ports 25791–25798.

```sh
export PATH=$HOME/.cargo/bin:$PATH CARGO_TARGET_DIR=$HOME/.cache/mcrs-target/datafix
cargo build -p mc-datafix --examples --release
crates/mc-datafix/tools/fetch_jars.sh    # official jars, sha1-verified (~400 MB)
crates/mc-datafix/tools/gen_all.sh       # one small world per version (~150 MB total)
crates/mc-datafix/tools/upgrade_all.sh   # copies upgraded by the official 26.3 --forceUpgrade
crates/mc-datafix/tools/oracle_all.sh    # A: per-record comparison with the official DFU
cargo test -p mc-datafix --release --test differential -- --ignored --nocapture   # B
cargo test -p mc-datafix                 # C + unit tests + fix schedule
```

Development tools (examples):
- `diffworld regions <orig> <upgraded>`: comparison B with diff patterns.
- `diffworld oracle-regions | jobs | oracle`: comparison A.
- `diffworld dump <region> x z`: print a single chunk.
- `probe <work> REF <from> <snbt>`: one record through both implementations.
- `probe <work> --fixtures in out`: regenerates `tests/fixtures/expected.txt`.

`DATAFIX_TO=<v>` limits both implementations to an intermediate version, which is useful for
bisecting a mismatch to one fix.

Set `DATAFIX_VERSIONS="1.20.1 …"` to restrict the tool scripts to a subset of versions.

The ignored `differential` test reads `run/datafix/worlds/<version>/world` and
`run/datafix/upgraded/<version>/world` (about 300 MB for all 8 versions; kept on the development
machine). It skips versions that are missing and fails if none are present. Regenerate them with
`fetch_jars.sh`, `gen_all.sh` and `upgrade_all.sh`. The jars and the oracle's extracted classpath
are deleted after use and recreated on demand.
