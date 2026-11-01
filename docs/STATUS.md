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
Crate `mc-worldgen` (details, reproduction steps and numbers in `crates/mc-worldgen/README.md`).
- 🔬 RNGs (legacy LCG, Xoroshiro128++, positional factories, MD5/SHA-256 seeding) and all float
  noises (Perlin, smeared Perlin, simplex, NoiseStack, NormalNoise incl. legacy nether, blended
  fbm), point and volume paths — bit-exact vs Java test vectors (`tests/java_vectors.rs`).
- 🔬 26.3 density-function engine: JSON via `ResourceSource` (data-pack overridable), vanilla
  optimizer (reference inlining, cache dedupe, slice-uniform-axes), compiler and every sampler
  with exact `sampleValue`/`sampleVolume` + cache-cell semantics. All router + aquifer functions of
  overworld/nether/end bit-exact vs vanilla uncached sampling (`tests/density_diff.rs`).
- 🔬 Biomes: multi-noise (ported `OverworldBiomeBuilder`, 7594 entries identical to vanilla;
  nether preset; direct lists), End, fixed; R-tree incl. per-thread tie-breaking; chunk fill via
  the volume path; `BiomeManager` zoom.
- 🔬 Noise stage (aquifers, `doFill`, WG heightmaps), material system/surface (all 26.3 rules and
  conditions, ore veins, eroded badlands, icebergs, clay bands), `getBaseHeight`.
- 🔬 Differential test vs vanilla (own reflection oracle `crates/mc-worldgen/oracle/`, runs vanilla
  `doCreateBiomes`/`doFill`/`buildSurface`): **1215 chunks noise+surface, 100.00000 % exact**
  blocks + biomes + heightmaps (overworld 692 chunks/68.0 M blocks, nether 217, end 306; 3 seeds;
  rare-biome regions, outer End islands, |x| up to 320 000) + 64 noise-only chunks; the public
  `generate()` path is exact on the 959 campaign chunks (`tests/chunk_diff.rs`, `examples/diff.rs`).
- ✅ `NoiseChunkGenerator` implements `ChunkGenerator` (`Send + Sync`); `implemented_stages` =
  Empty, Biomes; `partial_stages` = Terrain (no carvers). Throughput (full generate, overworld):
  98 chunks/s on 1 thread, 555 chunks/s on 8 threads; vanilla oracle noise+surface 17.4 ms/chunk
  vs 12.5 ms in Rust (single thread).
- ❌ Carvers, features, structures (beardifier hook present, empty), lighting, old-chunk blending,
  `BelowZeroRetrogen`, checkerboard biome source, spawn search (`NoiseSpawnFinder`).
- Known: `pow`/`log` density functions (unused by vanilla data) call Rust libm; Java's intrinsics
  may differ by 1 ulp before the float narrowing.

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
  entry-internal unknown keys are not retained. `minecraft:terrain` proto-chunks now
  convert (mc-world enum fixed by coordinator).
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
  rewrote every record: 2,285 across 16 files, 2,279 typed chunk conversions (incl.
  terrain-status proto-chunks, re-verified by coordinator after the enum fix and
  reloaded cleanly by the official server), 6 raw entity records. Block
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
  (Review fix: offset blocks' shapes were stored moved by the origin offset, wrong at
  almost every other position — e.g. bamboo/pointed dripstone/sulfur spike collision.
  Now unmoved base shapes + per-kind offset flags + max offsets; `BlockState::offset`
  and `*_shapes_at` match vanilla bit-exactly for 151 offset states x 1000 positions.)
- ✅ Additive mc-data properties/accessors and exact `BlockState::has_fluid`; existing
  BlockState/Block/registries/packets APIs preserved. Generated source (after review fix):
  12,089,651 bytes, 35,723 u16 state indexes, 13,482 property records, 941 shared shapes.
  Item component JSON and entity default attributes are included. Sound/biome data
  remain extracted JSON; food/tool rule-specific Rust structs are not implemented.
- 🔬 Real DedicatedServer chunk pipeline oracle: `worldgen --seed --dimension --status
  biomes|terrain|features|full --x0 --z0 --x1 --z1 --out`, optional `--datapack`.
  One JVM per inclusive range; uncompressed named NBT `c.X.Z.nbt` contains global state
  ids, chunk-local biome-name palette, sections, absolute first-free-Y heightmaps.
  Full format, commands and position-dependent property caveats are documented in
  `tools/java-extractor/README.md`. All statuses skip spawn search and reject
  unexpectedly advanced snapshots. (Review: `full` was NOT reproducible — two runs
  differed in 47/81 chunks because vanilla decorates neighbours in scheduler order;
  now a fixed z-then-x decoration order over the range plus a 1-chunk margin, three runs
  identical. `full` dumps are pre-postProcessGeneration and pre-tick. Exports longer
  than 60 s were killed by the vanilla watchdog and left partial dumps; fixed.)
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
  `cargo test -p mc-data -p mc-worldgen-diff --all-features`: 11 tests pass (after review);
  `cargo clippy -p mc-data -p mc-worldgen-diff --all-features --no-deps -- -D warnings`
  clean. Strict clippy without --no-deps encounters pre-existing mc-nbt
  `chunks_exact_to_as_chunks` warnings; no other team's code was changed.
- 🟡 26.3 has a combined TERRAIN stage, not NOISE/SURFACE/CARVERS statuses. Requests
  for those three fail explicitly; intra-terrain instrumentation remains unimplemented.
  The current Rust worldgen only exposes superflat, so vanilla noise parity and a complete
  oracle-vs-Rust pipeline run remain pending its dump executable. No such parity is claimed.
  Legacy RNG helpers and specialized food/tool-rule Rust types remain unimplemented.
  Worldgen binds loopback `$MCRS_ORACLE_PORT` (default 25620); parallel runs need
  distinct ports. All verification JVMs have stopped. End-to-end `extract-data.sh` report regeneration was
  not repeated; its appended extractor and datagen steps were run directly.
- 🔬 Independent review (docs/reviews/extractor-review.md): oracle vs official server,
  seed 12345, same chunks: biomes 100% (all 386 compared chunks); terrain-status blocks 0 differences
  in 2,050,560 blocks ≥12 blocks from decorated chunks (nearer blocks carry neighbours'
  features in vanilla too); unticked FULL chunks 99.47% blocks (region B 99.97%), versus
  99.80% between two official-server runs — FULL equality with "vanilla" is only defined
  for a fixed decoration order. Tables vs jar: all 35,723 states x 32 fields, 1,658 items
  and 161 entities bit-exact. Comparator: 28/28 mutation cases behave as specified.

## Skins
🟡 `crates/mc-skins` (new, independent of mc-server; API + integration contract in `crates/mc-skins/README.md`).
Implemented: `SkinsConfig` (`[skins]` TOML + JSON, all SkinRestorer options with the mod's defaults, `validate()`
→ field errors, `sanitized()`, secret redaction); `SkinStore` (per-UUID JSON, Gson-compatible bytes incl. `\u003d`
escaping, `version` handling, atomic temp+fsync+rename writes, bounded cache, corrupt/oversized/newer files logged and
treated as absent); providers `mojang` (name lookup with legacy fallback + session profile `unsigned=false`),
`web` (SSRF-safe download → MineSkin v2 queue/poll/skin), `ely.by` (disabled by default), `collection` (PNG/URL sources +
pre-signed directory), `empty`, all with TTL single-flight caches; pure login decision tree (`on_login`), `plan_apply`,
`plan_reset`, `refresh_context`; `/skin` parser + permission checks; `SkinService` facade (login timeout, live
`reload`, disable/enable helpers, PNG upload signing).
Verified: 123 unit tests (`cargo test -p mc-skins`; clippy `--all-targets` clean) — config defaults/validation/TOML+JSON
round trips, golden storage samples derived from the mod's Gson record layout, every branch of the login tree with a mock
provider, SSRF guard (IPv4/IPv6/mapped/NAT64/6to4, URL forms, redirects to metadata/loopback/file:, loops, size and PNG
checks, resolver), MineSkin client against a local mock of the v2 API (queue flow, 429/Retry-After, errors, Bearer header,
multipart), command grammar/permissions. Live: `cargo test -p mc-skins --test network -- --ignored` fetched **Notch** from
Mojang: signed `textures` property, 512-byte base64 signature, skin URL on `textures.minecraft.net` (passes).
Not verified: **MineSkin generation against the real service** (nothing was uploaded; with no key the API accepts
the request past authentication — a malformed `POST /v2/queue` got 400 with anonymous limits 10/min, 60/h, but a real
anonymous skin generation was not tried; an API key is expected by the docs). Storage files were not diffed against
files written by a real SkinRestorer install (format derived from the decompiled code). Not integrated yet: mc-server hooks,
`/skin`, refresh packets, `mcrs:skins/*` RPC, panel page (see Cross-team request below).
Missing / deviations: custom, authlib-injector and SkinShuffle providers of the mod; `proxy_url_upload` (mcrs always
downloads and uploads the bytes itself); persisted Mojang name→UUID cache file; with `request.proxy` set DNS pinning of
downloads is impossible (host pre-checked only); the mod's login deviation: when auto-fetch overrides existing textures
mc-skins records them as `originalValue` (the mod loses them); corrupt skin files are treated as absent (the mod yields an `empty` skin).

## Dashboard
🟡 Backend + UI feature-complete for the task scope; 🔬 verified end-to-end against the official
26.3 server. Docs: docs/panel.md, docs/panel-api.md, docs/bench-results-schema.md, docs/mcrs-toml.md.
- ✅ Auth: setup token (no default passwords), argon2id, lockout + per-IP throttle, TOTP 2FA with
  replay protection + recovery codes, mandatory-2FA policy, HttpOnly/SameSite=Strict sessions, CSRF
  token + Origin checks (also on WebSocket), API tokens (read-only option), RBAC owner/admin/operator/
  viewer with per-instance grants, audit log (secrets redacted). HTTPS via rustls (self-signed rcgen
  cert or user PEM), strict CSP/security headers. Verified: unit tests + tests/api.rs (10 HTTP tests).
- ✅ Supervisor: start / graceful stop (management `server/stop` → console `stop` → SIGTERM → SIGKILL
  on the process group) / restart / kill, crash detection + auto-restart with backoff, auto-start,
  panel shutdown stops servers gracefully, nice/affinity, memory/CPU limits via `systemd-run --user
  --scope` when available (detected; honest error otherwise). 🔬 kill -9 → crash alert → restart.
- ✅ Management protocol client (JSON-RPC 2.0/WebSocket, bearer secret, notifications as `[param]`,
  replies to server-initiated requests); readiness from `minecraft:server/status` (the port opens
  before the world is loaded). 🔬 players, allowlist, operators, bans, IP bans, gamerules,
  serversettings/*/set, system_message, server/stop against the real server.
- ✅ Console (ring buffer, rotated persistent capture, commands), log search incl. .log.gz,
  crash reports, pattern diagnostics.
- ✅ Metrics: /proc process + host sampling, mcrs:metrics, Java TPS/MSPT from vanilla `tick query`
  (🔬 parsed from the real server), SQLite tiers 5 s/6 h, 1 min/8 d, 15 min/400 d, uPlot charts.
- ✅ Worlds: create (vanilla parseSeed incl. Unicode digits, presets, generator JSON), activate, clone,
  rename, delete (+backup), streamed zip export, safe import (zip/tar.gz/tar.zst; zip-slip/link/bomb
  protection), validation (level.dat DataVersion 5023, region headers, deep `mc_anvil::validate_world`),
  dimension reset, data packs (live `/datapack` or level.dat), border/spawn commands. 🔬 export →
  import round trip, deep validation of a real 26.3 world (529 chunks, 0 issues).
- ✅ Backups: tar.zst, save-off/save-all flush/save-on (🔬), SHA-256 + read-back verification,
  retention, download, restore with verification and pre-restore copy (🔬), cron schedules.
- ✅ Settings: all 68 server.properties keys (schema test equals the real server's file), comment/
  order-preserving writer, validation, diff preview, live apply (🔬); 59 game rules live/offline
  (game_rules.dat, 🔬 honoured by the real server); mcrs.toml editor; instance config; profile
  export/import with diff.
- ✅ Players: online/kick, lists live or via JSON files while stopped (offline UUIDs, usercache,
  Mojang lookup), session history. Scheduler (restart/start/stop/backup/command/message/pregen),
  alerts + Discord/generic webhooks, file manager (traversal/symlink-proof), users UI, audit viewer,
  benchmarks page (schema-validated, honest empty state).
- ✅ Frontend: React 19 + TS + Vite, embedded via build.rs (binary builds without web/dist and serves
  an explanatory page), dark/light/auto themes, responsive, keyboard/ARIA basics. Checked with
  Playwright (login, live console + command, settings diff/save, themes, mobile).
- Tests: `cargo test -p mc-panel` (44 unit + 10 HTTP integration), `cargo test -p mc-panel --test
  e2e_java -- --ignored` (real server.jar, ports 25664/25665). clippy clean.
- 🟡 Not verified yet (needs mcrs with the extensions): mcrs:metrics display, mcrs:pregen/* UI,
  Rust-instance start (`binary`/`engine_args` contract unknown — defaults to running `mcrs` with no
  args in the instance dir). The UI labels these as unsupported/unconfirmed until the server answers.
- 🟡 Network rates are host-wide (no per-process accounting on Linux); per-server network only for mcrs.
  Java TPS needs the console probe (adds `tick query` lines to the server's own latest.log; set
  tps_probe_secs = 0 to disable). Java TPS while the server is paused (empty) reflects the last ticks.
- 🟡 World border/spawn only via commands on a running server (no offline level.dat editing).
  Player-management GUI (docs/panel-players.md) and the Skins page (docs/skins.md) are scheduled
  follow-ups — ❌ not started. No automated browser test suite checked in (Playwright run was manual).
- Known: a running server writes server.properties itself after live changes (vanilla behaviour), so
  comments added by hand may be lost when keys are changed live.

## Benchmarks
❌ not started

## Cross-team requests
(append-only: `- [from area → to area] request`)
- [coordinator → server, panel] Built-in skin restoring (docs/skins.md): integrate `mc-skins` into mc-server (login hook, /skin, refresh sequence, `mcrs:skins/*` RPC) and add the panel "Skins" page with on/off switch. Scheduled as a follow-up once the current server and panel tasks finish.
- [coordinator → server, panel] Player management GUI (docs/panel-players.md): panel players table/detail/actions (teleport, heal, feed, game mode, give/clear, effects, xp, spawnpoint, kill, message, kick/ban/op/allowlist) for Java (console commands) and mcrs (`mcrs:players/*` RPC, to be added to mc-server). Scheduled with the skins follow-up.
- [coordinator → server] Storage review (docs/reviews/storage-review.md): a chunk/level read error or unsupported DataVersion must NEVER cause the server to regenerate and overwrite that chunk/world; fail loudly and keep the original data. Player data lives in `players/data/` in 26.3 (not `playerdata/`).
- [storage → coordinator/mc-world] 26.3 ChunkStatus.java has TERRAIN (`minecraft:terrain`) after BIOMES; Noise/Surface/Carvers are absent. Please add Terrain to mc_world::ChunkStatus and update its order/name/parser. **Resolved** (coordinator, commit after 29b61e8).

- [extractor → coordinator] Foundation's has_fluid heuristic note is now stale: mc-data uses exact extracted fluid states. Please update your section.
- [extractor → worldgen/coordinator] Vanilla 26.3 ChunkStatus has TERRAIN (no separate NOISE/SURFACE/CARVERS). Oracle supports terrain and fails those old status requests. **Resolved**: mc-world enum updated. Dump format and Rust adapter are documented in tools/java-extractor/README.md.

- [skins → server] Hook `mc_skins::SkinService` as described in `crates/mc-skins/README.md` (login/join/disconnect, `/skin`, refresh sequence, `mcrs:skins/*`, `enabled=false` handling). [skins → panel] Skins page: use `skins/config` (API key comes back as `********`; post it back unchanged to keep it) and `SkinDetails.textures.skin_url` for the head preview.

- [worldgen → coordinator] Added a default method `ChunkGenerator::partial_stages()` (additive, empty by default) so generators can report partially implemented steps; `NoiseChunkGenerator` reports `Terrain` there (vanilla terrain = noise+surface+carvers, carvers missing) and returns chunks with status `Terrain`.
- [worldgen → server] Use `mc_worldgen::NoiseChunkGenerator::new(&source, "minecraft:overworld"|"minecraft:the_nether"|"minecraft:the_end", seed, |biome_name| Some(registry_id))`; `generate(pos)` is thread-safe and memoizes per-chunk biomes internally (bounded). `base_height(x, z, Hm)` = vanilla `getBaseHeight` (spawn/structures). Structures/carvers/features are not generated yet.

- [panel → server] mcrs needs, for the panel: (1) vanilla-compatible console (stdin commands, `Done (…)! For help` line, `save-off`/`save-all flush`/`save-on` replies "Automatic saving is now disabled" / "Saved the game" / "Automatic saving is now enabled", `stop`); (2) the vanilla Management Protocol incl. `minecraft:server/status` → `{started}` and `server/started` notification; (3) `mcrs:metrics` and `mcrs:pregen/*` exactly as in the panel task (shapes in docs/panel.md); (4) read `mcrs.toml` with the keys in docs/mcrs-toml.md (or tell the panel agent which names you chose); (5) document the `mcrs` command line (the panel runs `<binary> <engine_args…> <server_args…>` in the instance dir).
- [panel → storage] FYI: `Long.parseLong` accepts Unicode decimal digits (Character.digit), e.g. "١٢" parses as 12; mc-anvil `seed::java_parse_long` is ASCII-only. The panel's `world::java_parse_long` handles BMP Nd digits if you want to compare.
- [extractor review → server] `player_intersects_block` (crates/mc-server/src/game/mod.rs:1090) uses `collision_shapes()`, which is the unmoved base shape; bamboo, pointed dripstone and sulfur spike collide at `BlockState::collision_shapes_at(x, y, z)` (vanilla getOffset). Please switch collision/outline consumers to the `*_at` accessors.
- [extractor review → worldgen] FlatGenerator writes all six heightmaps on FULL chunks; vanilla keeps only the four final ones (WORLD_SURFACE, OCEAN_FLOOR, MOTION_BLOCKING, MOTION_BLOCKING_NO_LEAVES) after FEATURES. The diff tool refuses mismatched heightmap sets.
- [extractor review → coordinator] mc-data accessors index tables directly; constructing `BlockState(id)`/`Item`/`EntityKind` from untrusted ids must go through `from_id` (validated). Decoders must never build them with the tuple constructor.

## Known issues
- [review-storage, critical] mc-anvil `PlayerData` reads/writes `playerdata/<uuid>.dat`, but 26.3 uses `players/data/<uuid>.dat`, so every existing player loads as new. See docs/reviews/storage-review.md C1.
- [review-storage, critical] mc-anvil `atomic_write` uses a fixed temp name with `create_new`. A crash leaves `*.mcrs-tmp`, and every later save of that file (level.dat, player .dat, .mcc) then fails with EEXIST. See docs/reviews/storage-review.md C2.
