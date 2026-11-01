# Implementation status

Honest, per-area status. Each agent updates only its own section. Legend:
✅ done & verified · 🟡 partial · ❌ not started · 🔬 verified against vanilla (differential)

## Foundation (coordinator)
- ✅ Workspace, data extraction script (`tools/extract-data.sh`), generated `mc-data` tables
  (1286 blocks, 35 723 states — every state round-trips name⇄id; 95 static registries; packet ids).
- ✅ `mc-nbt`: binary file/network NBT, modified UTF-8, depth/size limits, SNBT core grammar.
- ✅ `mc-world`: positions (vanilla packing), paletted containers (vanilla bit strategies, network
  and disk encoding), sections (incl. 26.3 fluid count), chunks, heightmaps, light nibbles.
- ✅ `mc_world::ChunkStatus` matches 26.3 (`terrain` replaces noise/surface/carvers). `has_fluid` now uses the exact extracted table (extractor).

## Protocol & server core
❌ not started

## World generation
❌ not started

## Storage & registries
- ✅ `mc-registry`: retained ResourceSource/DirSource API, additive resource stacks,
  bounded direct ZIP/bundler `JarSource` without JVM, enabled/disabled `PackStack`,
  metadata/format ranges, overlays and resource filters. Feature-flag activation and
  built-in experimental packs return explicit errors. Rust regex supports a subset
  of Java filter syntax. Directory reads prevent traversal and symlink escapes.
- 🔬 `DataRegistries::load` loads the actual 26.3 WORLD_REGISTRIES + dimensions
  (52 registries, 1,995 entries). JarSource(server.jar) and DirSource(reference/generated)
  produced identical JSON registries and tags for 20 registries. IDs use vanilla
  Identifier path-then-namespace ordering; tests include multiple namespaces.
  Static/dynamic tag IDs support replace, nested/optional entries and deduplication.
- 🟡 Known pack minecraft:core/26.3; synced() provides 32 registries in vanilla order
  with absent NBT for acknowledged, unmodified vanilla known-pack resources ONLY.
  Registry-specific network NBT codecs remain unimplemented: synced_with_data()
  explicitly errors. Custom sync data/client-without-known-pack support and full
  vanilla JSON codec/cross-reference validation are missing; no client test claimed.
- ✅ `mc-anvil`: sector/header validation, first-fit copy-on-write region writes,
  timestamps, external .mcc, gzip/zlib/none/Java LZ4Block, XXHash checksums; custom 127
  explicitly refused like vanilla. 256-handle mutex-protected LRU per RegionStorage;
  blocking API for dedicated I/O threads. Data-before-header fsync option and atomic
  temp/rename gzip NBT saves with level.dat_old. Not a journal/torn-header recovery
  system; whole-world saves are not transactional. Caller must serialize paths.
- 🔬 LZ4 interoperability checked both directions with the bundled lz4-java 1.10.1:
  Java decoded Rust output; Rust decoded a Java-produced LZ4Block region fixture.
- 🟡 ChunkData bridges blocks, biomes, light, heightmaps, supported status, positions,
  times, block entities and ticks. Full raw compound retains structures, postprocessing,
  carving masks, extra sections and unmodeled keys; normalized palettes use actual
  26.3 compact strings / {id, properties} with mixed-list NbtOps wrappers. Palette
  entry-internal unknown keys are not retained. mc-world lacks minecraft:terrain;
  typed conversion explicitly refuses it (cross-team request below).
- ✅ LevelData raw root/Data and pack accessors; PlayerData raw NBT with position,
  dimension, inventory and gamemode accessors; session.lock OS/Java POSIX record
  lock interoperability design. Entity wrappers and POI payloads supported raw.
  validate_world returns level/version/header/NBT issues and counts using read-only
  handles. Older/newer DataVersions are refused (5023 only); no DFU upgrades.
- 🟡 26.3 world_gen_settings, game_rules, weather, clocks etc. are separate files in
  world/data/minecraft/*.dat. Raw gzip read/write supports them; full typed codecs,
  settings creation/defaults and validation beyond structural NBT remain incomplete.
- 🔬 Created run/storage/vanilla with official server, seed 12345, offline loopback
  port 25640; force-loaded all three dimensions, saved/stopped. Differential harness
  rewrote every record: 2,285 across 16 files, 2,172 mc-world terrain conversions,
  107 unsupported terrain-status records retained raw, 6 raw entity records. Block
  and biome arrays match; non-palette NBT is semantically equal after documented
  normalization. level.dat round-tripped and backed up. Validation reports no issues.
  Vanilla restarted this rewritten world, saved/stopped, with no error/corruption
  messages. No POI files were generated: real POI differential coverage is missing.
- 🔬 Sample throughput evidence (optimized dev, warm-cache, includes NBT/compression):
  11,682,090 raw bytes; reads 2.329 s, writes+fsync 35.389 s, entire harness 43.719 s.
  This is a recorded workload, not an isolated/release performance benchmark.
- ✅ Seven tests pass including local-asset jar differential, malformed palette/version,
  chunk unknown fields, level backup/lock, codecs/external chunks, tags and overlays.
  Both crates have no own clippy warnings; dependency mc-nbt has two pre-existing
  chunks_exact_to_as_chunks lints. Crate READMEs document APIs and limits. Evidence:
  run/storage/{roundtrip,reload,final-tests,final-clippy,lz4-read}.log. All storage JVMs stopped.

## Java extractor & worldgen oracle
- ✅ `tools/java-extractor/{build,run}.sh`: plain javac / bundled libraries, Java 25,
  isolated `run/extractor/session.*` working directories; no production Java dependency.
  WorldLoader loads vanilla components/tags/dynamic registries before extraction.
- 🔬 Extracted 35,723 block states, 1,658 items (codec components including food/tool
  rules), 161 entity kinds (DefaultAttributes), four shape kinds, exact fluid states,
  sound events, biome codec/climate data, and registry names. Output is gitignored
  `reference/extracted/*.json`. Context-sensitive block properties use an empty world
  at origin; they are samples, not runtime neighbour/entity-dependent evaluators.
- ✅ Additive mc-data properties/accessors and exact `BlockState::has_fluid`; existing
  BlockState/Block/registries/packets APIs preserved. Generated source: 10,391,546 bytes,
  35,723 u16 state indexes, 13,482 deduplicated property records, 949 shared AABB shapes.
  Item component JSON and entity default attributes are included. Sound/biome data
  remain extracted JSON; food/tool rule-specific Rust structs are not implemented.
- 🔬 Real DedicatedServer chunk pipeline oracle: `worldgen --seed --dimension --status
  biomes|terrain|features|full --x0 --z0 --x1 --z1 --out`, optional `--datapack`.
  One JVM per inclusive range; uncompressed named NBT `c.X.Z.nbt` contains global state
  ids, chunk-local biome-name palette, sections, absolute first-free-Y heightmaps.
  Full format, commands and position-dependent property caveats are documented in
  `tools/java-extractor/README.md`. Full runs use normal spawn initialization;
  lower statuses skip spawn search and reject unexpectedly advanced snapshots.
- 🔬 Ran seed 12345 overworld chunks -4..4 (81 each) at biomes, terrain and full;
  End chunk 0,0 at features. Vanilla pack overlay verified with custom `oracle:constant`
  density function returning 0.25 at two positions. Router-field density samples,
  text-seed Nether biome queries, and Xoroshiro positional random nextLong ran successfully.
- ✅ `mc-worldgen-diff` compares dump directories, resolving biome palettes by name,
  reporting section/chunk/global rates and first differences. Bounds NBT input; checks
  metadata, file/section/heightmap sets and palette indexes. Optional `rust-generator`
  feature bridges the existing ChunkGenerator trait; exercised with FlatGenerator.
  `tools/difftest.sh` runs Java and a supplied Rust dump executable with identical options.
- 🔬 Comparator read all 81 full dumps in a self-comparison; an injected one-block
  mutation was located at (0,-64,0) and returned exit 1. Unit tests cover palette
  reordering, invalid palette indexes, mismatches and the Rust generator dump adapter.
  `cargo test -p mc-data -p mc-worldgen-diff --all-features`: 9 tests pass;
  `cargo clippy -p mc-data -p mc-worldgen-diff --all-features --no-deps -- -D warnings`
  clean. Strict clippy without --no-deps encounters pre-existing mc-nbt
  `chunks_exact_to_as_chunks` warnings; no other team's code was changed.
- 🟡 26.3 has a combined TERRAIN stage, not NOISE/SURFACE/CARVERS statuses. Requests
  for those three fail explicitly; intra-terrain instrumentation remains unimplemented.
  The current Rust worldgen only exposes superflat, so vanilla noise parity and a complete
  oracle-vs-Rust pipeline run remain pending its dump executable. No such parity is claimed.
  Legacy RNG helpers and specialized food/tool-rule Rust types remain unimplemented.
  Worldgen temporarily binds loopback port 25620; run invocations sequentially. All
  verification JVMs have stopped. End-to-end `extract-data.sh` report regeneration was
  not repeated; its appended extractor and datagen steps were run directly.

## Dashboard
❌ not started

## Benchmarks
❌ not started

## Cross-team requests
(append-only: `- [from area → to area] request`)
- [storage → coordinator/mc-world] 26.3 ChunkStatus.java has TERRAIN (`minecraft:terrain`) after BIOMES; Noise/Surface/Carvers are absent. Please add Terrain to mc_world::ChunkStatus and update its order/name/parser. Storage explicitly refuses terrain conversion until that stable API is corrected.

- [extractor → coordinator] Foundation's has_fluid heuristic note is now stale: mc-data uses exact extracted fluid states. Please update your section.
- [extractor → worldgen/coordinator] Vanilla 26.3 ChunkStatus has TERRAIN (no separate NOISE/SURFACE/CARVERS). Oracle supports terrain and fails those old status requests. mc-world's status enum still uses the old sequence; please reconcile in your area. Dump format and Rust adapter are documented in tools/java-extractor/README.md.

## Known issues
