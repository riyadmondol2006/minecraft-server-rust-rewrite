# Storage review: `mc-anvil` + `mc-registry` at commit 5bce053

Reviewer: independent review agent (review-storage). Date: 2026-11-02.
Target: the code as committed in `5bce053` (`git archive 5bce053` → `run/review-storage/snap/`).
Nothing in `crates/mc-anvil` or `crates/mc-registry` was edited. The harness is in
`run/review-storage/harness/`, a standalone cargo workspace that depends on the snapshot crates.
Its scripts are in `run/review-storage/tools/` and its logs in `run/review-storage/logs/`.
Ground truth was the decompiled 26.3 sources, `reference/generated/`, and the official
`server.jar` (Java 25, ports 25655, one JVM at a time, all stopped).

## Verdict

**Update (storage fix, see "Re-verification after the storage fix" below):** every finding is
annotated. C1, C2, M1–M6 and m1, m2, m4–m8 are fixed with regression tests; m3 is partly fixed
(the remaining strictness is deliberate); the upgrade engine for older DataVersions (M2) is not
implemented, but older records are now returned raw and protected from being overwritten.
The original verdict below describes the reviewed commit.

**Not safe to use on real worlds yet.** The chunk codec and the region read/write path are good.
On every chunk the official server generated, they were exact, and vanilla reloaded the rewritten
worlds cleanly (numbers below). The surrounding storage layer has two critical defects and several
major ones that lose or strand user data in ordinary situations:

1. Player data is read from and written to `playerdata/`. 26.3 keeps it in `players/data/`, so
   every returning player looks brand new. **(critical)**
2. One crash during a save leaves a fixed-name temp file that makes every later save of that file
   (`level.dat`, a player file, an oversized chunk) fail forever. **(critical)**
3. One bad header entry, a truncated tail, or a 0-byte region file makes all 1,024 chunks of that
   region unreadable *and unwritable*. Vanilla drops only the bad entry. **(major)**
4. Any record whose DataVersion is not 5023 is refused, which covers most of a world that was ever
   opened in an older version. There is no flush/fsync on close, and registry loading refuses data
   packs that vanilla loads. **(major)**

## What was verified and passed (measured)

| Check | Result |
|---|---|
| Official-server worlds | 4 worlds: seed 8675309 normal (32×32 overworld chunks + village + 16×16 nether + 16×16 end + 12×12 outer end); seed 4242 `large_biomes`; seed 2024 `amplified`; seed 99 with `region-file-compression=lz4`. Statuses seen: `biomes`, `structure_starts`, `terrain`, `initialize_light`, `full`. 34 distinct biomes, 21 block-entity types, villages/POI/entities included. |
| Round-trip every record through committed mc-anvil (`roundtrip`) | **23,837 records, 23,345 typed `ChunkData` conversions, 0 errors.** 492,760 sections decoded by an independent decoder (my own SimpleBitStorage unpack + palette parse): **0 block, 0 biome, 0 light, 0 heightmap mismatches** against mcrs's typed chunk. Write → read-back identical for every record. `validate_world`: 0 issues. |
| Exact NBT tree diff, original vs rewritten | Only three categories, all semantically neutral: `block_entities` empty list typed `TAG_End`→`TAG_Compound` (≈8.8k chunks); `isLightOn:0b` added where vanilla omits a false value (6,358); palette `properties` key order (30,782 entries). 217/9,110 records byte-identical in the normal world. Unknown keys, structures, `PostProcessing`, ticks, light-only sections, entities and POI records were preserved. |
| (c) Official server restarted on every mcrs-rewritten world (deflate, LZ4, large biomes, amplified) | 7 runs (4 rewritten + 3 baselines): **no chunk errors, no "Recreating", no DFU warnings, no "wrong location"**. On the LZ4 world, vanilla loaded the force-loaded area from mcrs-written **LZ4** records and re-saved **1,161** of those chunks (their compression byte is now 2) with no errors, so the LZ4Block output is lz4-java compatible. mcrs decoded all 4,751 Java-written LZ4 records. |
| (d) Vanilla re-save baseline | Vanilla re-saving its own world changes 3,081/9,145 records (LastUpdate, ticking fluids/crops: 504 sections with different blocks). The vanilla re-save of the mcrs-rewritten world vs the vanilla re-save of the original differs by the same churn categories (566 sections with tick-driven block changes, 0 biome differences), with nothing attributable to mcrs. |
| Palette bit widths | In-process: **every block palette size 1..=4096** written by mcrs decodes correctly with the independent decoder, and every vanilla-style encoding (first-occurrence palette, `max(4, ceil_log2 n)` bits) is read correctly by mcrs. Biome palettes 1..=64 likewise. Official server: 14 torture chunks, 322 sections, **318 distinct palette sizes up to 4,096 states**, loaded, modified and re-saved by vanilla: **0 block / 0 biome differences**, no "Recoverable errors". |
| Oversized chunk (`.mcc`) | A 2.5 MB chunk written by mcrs as `c.6.3.mcc` was read by vanilla without error. Vanilla re-saved it inline and deleted the `.mcc`, as its own code does. |
| Kill -9 during writes | 60 rounds of SIGKILL at random points during continuous region writes (`killtest`): 0 corrupt or unreadable records. Copy-on-write ordering (data → header, old sectors freed only afterwards) holds at syscall granularity. |
| Fuzzing (`fuzz`) | 3,000 mutated copies of an 841-chunk region (1,435 s, peak RSS 37.5 MB) + 6,000 of a small region (11.8 s, peak RSS 26.6 MB): **0 panics**. Adversarial cases bounded: 1 GiB zlib bomb (rejected at 64 MiB, RSS 127 MB), 7×32 MiB LZ4 blocks, NBT list length 2³¹−1, 1 GiB sparse `.mcc`, 64 GiB sparse region file. |
| Session lock interop | Vanilla running → `SessionLock::acquire` refused (EAGAIN). mcrs holding → vanilla aborts with `DirectoryLock$LockException: ... already locked`. The OFD + flock design interoperates with Java's `FileChannel.tryLock` on Linux. |
| Registry order (wire capture) | Captured the official server's configuration phase with a throwaway client (`capture_registries.py`). **All 32 synchronized registries, 432 entries: order identical** to `DataRegistries::synced()`. **773 tags: identical contents and order.** `JarSource(server.jar)` and `DirSource(reference/generated)` give identical registries (load 0.36 s, 59 MB RSS). |
| Registry lists | `WORLD_REGISTRIES`, `DIMENSION_REGISTRIES` and `SYNCHRONIZED_REGISTRIES` match `RegistryDataLoader` 26.3 exactly. |

Throughput sample, normal world (sync=false, optimized dev build, warm cache): 9,110 records in
18.2 s total harness time; read+decompress 0.58 s, typed conversion 4.84 s, compress+write 2.39 s.
The rest is the harness's diffing. With `sync=true` each write costs two fsyncs (`sync_data` +
`sync_all`), the same count as vanilla's DSYNC data and header writes.

## Findings (most severe first)

### C1 — critical: player data path is wrong for 26.3 (`playerdata/` vs `players/data/`)
- **FIXED** in `mc-anvil/src/player.rs` (storage fix): `players/data/<uuid>.dat` (`PLAYER_DATA_DIR`), `PlayerData::load` = `PlayerDataStorage.load` (`.dat_old` fallback, `_corrupted_<date>.dat` copy of an unreadable file, both unreadable = error, never "new"), legacy-only `playerdata/<uuid>.dat` = `PlayerLoad::LegacyLayout` (vanilla does not read `playerdata/` at runtime; `PlayerStorageFileFix` moves it on upgrade), nothing is written to `playerdata/`. Evidence: `misc players` on `large-resave` before `FAILED: No such file or directory`, after `OK pos [114.5, 64.0, -1653.5]`; a player rewritten by `PlayerData::write` was loaded by the official server (see "Re-verification" below); `tests/review_regressions.rs::c1_*` fails on the reviewed code, passes now.
- Code: `mc-anvil/src/files.rs:150-163` (`uuid_path` → `world/playerdata/<uuid>.dat`).
- Vanilla: `LevelResource.PLAYER_DATA_DIR = "players/data"`, and
  `util/filefix/fixes/PlayerStorageFileFix` moves `playerdata` → `players/data` on upgrade.
- Evidence: a client joined the official server on `worlds/large-resave` (`vanilla.py join`).
  Vanilla wrote `players/data/f3cb0527-6887-3812-8a10-13ebfbcccad0.dat`.
  `misc players` → `mcrs PlayerData::read FAILED: No such file or directory`.
- Impact: every existing player loads as new (inventory, XP, position, ender chest, spawn).
  Progress made under mcrs goes into a directory vanilla never reads, so it is lost when the user
  switches back. Vanilla's `.dat_old` fallback and `_corrupted_` backup on load failure are also
  absent.
- Fix: use `players/data/`. On read, fall back to `<uuid>.dat_old` like
  `PlayerDataStorage.load`. Never treat "not found" as "new player" when a legacy `playerdata/`
  file exists. Add a test that reads a file the official server wrote.

### C2 — critical: a stale fixed-name temp file blocks all later saves of that file
- **FIXED** in `mc-anvil/src/atomic.rs`: every whole-file save (level.dat, players, saved data incl. `world_gen_settings.dat`/`game_rules.dat`, `.mcc`) uses a unique temp `<file>.<pid>-<counter>-<nanos>.mcrs-tmp` (`create_new`, retried on collision) in the same directory; the `_old` backup also goes through its own temp + rename. `remove_stale_temp_files` deletes temps of dead processes and the old fixed names; `SessionLock::acquire` runs it after locking. Evidence: `misc stale-tmp` before 3/3 `File exists (os error 17)` + external write refused, after 3/3 `Ok` + external write `Ok`; `c2_*` regression test.
- Code: `mc-anvil/src/files.rs:10-50`. The temp file is `<name>.mcrs-tmp`, opened with
  `create_new(true)`, and is not cleaned up if the process dies between create and rename.
- Evidence (`misc stale-tmp`): after a simulated crash leaves `level.dat.mcrs-tmp`, every later
  `LevelData::write` fails with `File exists (os error 17)` (3/3 attempts). The same happens for an
  oversized chunk (`c.1.1.mcc.mcrs-tmp`: the external write fails, and the old data stays).
  `PlayerData::write` and the working-tree `write_saved_data` (`world_gen_settings.dat`,
  `game_rules.dat`, ...) use the same path.
- Impact: a crash or power loss in the save window (exactly when this matters) makes that file
  permanently unsavable. A server that logs save errors and keeps running silently loses all
  later changes to `level.dat`, those players, or that chunk.
- Fix: use a unique temp name in the same directory (`<name>.<pid>.<random>.tmp`, `O_TMPFILE`, or
  the `tempfile` crate). Under the session lock, delete stale `*.mcrs-tmp` on world open.

### M1 — major: the whole region is refused for one bad header entry, a truncated tail or a short file
- **FIXED** in `mc-anvil/src/region.rs` (`RegionFile::open_mode` ported from `RegionFile.<init>`): missing header bytes read as zero (0-byte/4096/8191-byte files open, read and write), invalid entries (start < 2, 0 sectors, start past EOF) are dropped per entry and written back with the next header write, overlaps are kept with reference-counted sectors (never reallocated while referenced), pending padding is done on close. Unlike vanilla, a damaged record is `Error::Corrupt` instead of "missing", so it is never regenerated silently. Evidence (`misc truncate`, 841-chunk region): truncated by 1/2/8/64/603 sectors → vanilla model 840/839/835/784/312, mcrs before 840/0/0/0/0 (unwritable), **after 840/839/835/784/312, writable**. Fuzz "corrupt one header entry": see Re-verification. `m1_*` regression test and unit tests (`tolerant_open_like_vanilla`, `overlapping_entries_never_reused`).
- Code: `mc-anvil/src/region.rs:141-185` (`open_mode`: `invalid region length` for files < 8192
  bytes; `invalid/overlapping sector location` aborts the open).
- Vanilla `RegionFile.<init>` accepts a short or empty header (warns "truncated header"). It
  zeroes only the offending entry (start < 2, count 0, start×4096 > size) with a warning, and
  does not reject overlaps.
- Evidence:
  - `misc truncate` on a real 841-chunk region:

    | Truncated by | Vanilla would read | mcrs |
    |---|---|---|
    | 2 sectors | 839 | **refuses the whole region**; `RegionFile::open` (write mode) also fails |
    | 8 sectors | 835 | refuses |
    | 64 sectors | 784 | refuses |
    | 603 sectors | 312 | refuses |

  - Fuzz strategy "corrupt one header entry": 500/500 files refused outright.
  - Adversarial: 0-byte, 4096-byte, 8191-byte files, one entry with count 0, one entry pointing
    into the header, one past EOF: each refuses all chunks, including the good one.
- Impact: after a power loss (lost file-size update) or disk-full, 1,024 chunks become unreadable.
  Because `RegionStorage::write` reopens the same way, nothing in that region can be saved either.
  Vanilla creates a region file empty and writes the header only with the first chunk, so a crash
  in between leaves a 0-byte or short `.mca`. Vanilla opens such files silently.
- Fix: port the vanilla constructor semantics: treat missing header bytes as zero, drop invalid
  entries with a warning, and keep the first owner on overlap. Keep strict reporting in
  `validate_world` only. Treat a 0-byte existing file like a new one.

### M2 — major: only DataVersion 5023 is accepted, with no DFU (and the impact needs to be explicit)
- **FIXED** (storage layer) in `mc-anvil/src/lib.rs` + `chunk.rs`/`player.rs`/`files.rs`/`region.rs`: `version_status`/`Versioned<T>` and `ChunkData::load`, `PlayerData::load`, `LevelData::load` return records of other DataVersions raw (`NeedsUpgrade { data_version, raw }` / `Newer`) instead of refusing them; the strict APIs keep `Error::Version`. Overwrite protection: `RegionStorage` marks every chunk whose read failed or whose record is not 5023 and refuses `write` to it (`Error::Protected`; `write_replacing`/`clear` are the explicit overrides); `PlayerData::write` refuses to replace a readable player of another version. The upgrade engine (DataFixerUpper) itself is a separate task and **not implemented**. mc-server already fails such chunks loudly (`ChunkResult::Failed`, never regenerated).
- Code: `mc-anvil/src/lib.rs:29-35` `check_version`, applied to level.dat, player data, every chunk,
  entity and POI record (`chunk.rs:105`, `files.rs:85,167,171`, `validate.rs:345`).
- Vanilla upgrades lazily: chunks, entities, POI and players are only rewritten when loaded, so
  any world first opened in an older version keeps older-version records indefinitely.
- Impact: mcrs cannot open most real-world worlds. STATUS states the refusal honestly. The risk is
  a caller that treats `Error::Version`, or any read error, as "absent" and generates a new chunk
  or player, which would destroy user builds. There is no `forceUpgrade` path either.
- Fix: until DFU exists, make version errors fatal for the world at the server level, never
  per-chunk "regenerate". Document "26.3-native worlds only" prominently, and reject newer versions with a clear
  message.

### M3 — major: no flush or close fsync, so `sync=false` is never durable
- **FIXED** in `mc-anvil/src/region.rs`: `RegionFile::flush` (fsync, vanilla `flush`), `RegionFile::close` (pad to a full sector + fsync, vanilla `close`), `Drop` pads/fsyncs handles with unsynced writes and logs errors; `RegionStorage::flush_all` (`save-all flush`), `close_all` (shutdown); LRU eviction closes the handle like vanilla and propagates its error. Unit test `storage_protection_clear_flush`. Wiring `flush_all`/`close_all` into mc-server's `save-all flush`/shutdown is a cross-team request (Drop already fsyncs at shutdown).
- Code: `mc-anvil/src/region.rs:302-360`. `RegionStorage` has no `flush()`/`close()`; LRU eviction
  (`cache.files.remove`, line 335) and `Drop` close the `File` without `sync_all`.
- Vanilla: `RegionFile.close()` pads and `force(true)`s, and `RegionFileStorage.flush()` backs
  `save-all flush` and shutdown.
- Impact: with `sync=false` (the analogue of `sync-chunk-writes=false`), nothing is ever fsynced,
  not even on shutdown, and `save-all flush` cannot be implemented. With `sync=true` each write
  is durable, but there is still no way to flush at shutdown after a `sync=false` session.
- Fix: add `RegionFile::flush`, `RegionStorage::flush_all` and `close_all`, and fsync on eviction
  and drop (log errors in `Drop`).

### M4 — major (latent): external `.mcc` path uses unchecked caller coordinates
- **FIXED** in `mc-anvil/src/region.rs`: the region is parsed from the file name (`r.<x>.<z>.mca`) and `read`/`write`/`clear` refuse chunk coordinates outside it, so `.mcc` names are always absolute. Evidence: `misc mcc-collide` before `OVERWRITTEN with r.1.0's chunk`, after the local-coordinate write is refused and r.0.0's chunk is `intact`; `m4_external_chunks_do_not_collide` regression test.
- Code: `mc-anvil/src/region.rs:196-198` (`c.{x}.{z}.mcc` from the `x, z` arguments). The slot index
  uses `x & 31`, so region-local coordinates "work" for inline chunks.
- Evidence (`misc mcc-collide`): writing an oversized chunk to `r.1.0.mca` with local coordinates
  (3,3) **overwrote `r.0.0.mca`'s external chunk (3,3)** (`OVERWRITTEN with r.1.0's chunk`).
- Impact: any `RegionFile` user that passes local coordinates silently cross-corrupts oversized
  chunks of another region. `RegionStorage` and `validate_world` pass absolute coordinates, so the
  bug is latent today.
- Fix: parse the region coordinates from the file name at open. Reject `(x>>5, z>>5)` that do not
  match, or take local coordinates and derive the absolute ones.

### M5 — major: `JarSource` zip-bomb limits use the declared sizes
- **FIXED** in `mc-registry/src/archive.rs`: limits count the bytes actually inflated while streaming (256 MiB/entry, 768 MiB total), plus a 400:1 inflation-ratio cap past 1 MiB. Evidence (`misc zipbomb`, 815,556-byte zip, 4 × 200 MiB declared 0): before loaded, peak RSS 1,067,100 kB; after `Err(... inflates over 82214912 bytes from 203699 (zip bomb?))` in 0.1 s, peak RSS 91,716 kB. Unit tests `zip_bomb_with_lying_sizes_is_rejected`, `total_budget_counts_inflated_bytes`.
- Code: `mc-registry/src/archive.rs:48-63`. `total += f.size()` uses the central-directory size.
  The per-entry `take(MAX_ENTRY+1)` bounds each entry but not the total.
- Evidence (`misc zipbomb`): an **815,556-byte** data-pack zip whose 4 entries declare 0 bytes
  but inflate to 200 MiB each loaded successfully. **Peak RSS 1,063,756 kB**, which bypasses the
  768 MiB `MAX_TOTAL`. More entries (up to 200,000 allowed, up to 256 MiB each) are unbounded.
- Impact: a downloaded data pack in `world/datapacks` can OOM the server at startup.
- Fix: count the bytes actually read against `MAX_TOTAL`. Cap the compression ratio. Better:
  read lazily on demand instead of loading every `data/` entry into memory.

### M6 — major: data-pack loading refuses packs and tags that vanilla accepts
- **FIXED** in `mc-registry/src/pack.rs` (`parse_meta` ported from `Pack.readPackMetadata`, `PackFormat.IntermediaryFormat.validate`, `OverlayMetadataSection`), `repository.rs` (incompatible packs load like on the vanilla server) and `data.rs` (`TagLoader`: unreadable tag files skipped, tags with missing required references dropped, dependents fail likewise, `DependencySorter` order; `DataRegistries::warnings()`). Evidence (`misc packs2` on `regtest`): before `Err(pack does not support data format 121.0)`, `Err(invalid overlay directory)`, `Err(missing required tag entry ...)`; after all three load, `review_overlay` = overlay value, `review_bad` dropped, `review_good`/`review_oldfmt` present (what the official server sent). `m6_*` regression test.
- Code: `mc-registry/src/pack.rs:29-31` (format check is an error), `pack.rs:54-60` (overlay
  directory must be `[A-Za-z0-9_-]+`), `data.rs:200-203` (one missing required tag entry fails
  `DataRegistries::load`).
- Evidence: world `regtest` with 3 directory packs, run on the official server, which logged:
  - `Found new data pack file/oldfmt, loading it automatically` (pack with only
    `"pack_format":48`). Its tag `review_oldfmt` was sent to clients.
  - Pack `review` with overlay directory `ov.1` loaded, and the overlay's tag won.
  - `Couldn't load tag minecraft:review_bad as it is missing following references:
    minecraft:no_such_item`. Only that tag was dropped; `review_good` was sent.

  mcrs (`misc packs2`):
  - `["vanilla","file/oldfmt"]` → `Err(pack does not support data format 121.0)`.
  - `file/review` → `Err(invalid overlay directory)`.
  - `file/badtag` → `DataRegistries::load` `Err(missing required tag entry minecraft:no_such_item ...)`.
- Impact: real worlds with common (often outdated) data packs fail to start under mcrs.
- Fix: follow `PackRepository` and `TagLoader`. Load incompatible-format packs with a warning,
  accept `.` in overlay names (vanilla `DIR_VALIDATOR`), and log and skip only the broken tag.

### m1 — minor: registry order differs from vanilla for data-pack ids containing `-` or `.`
- **FIXED** in `mc-registry/src/data.rs` `ordered`: sort by `<path>.json`, then namespace. Evidence: regtest damage types after = `aaa:a-b, review:a-b, review:a.b, review:a, review:a/b, review:a0, review:a_b, review:ab` (the official server's wire order); `m1_*` regression test.
- Code: `mc-registry/src/data.rs:235-243` sorts by *entry id* (path, then namespace).
- Vanilla: `ResourceManagerRegistryLoadTask.load` sorts by the *file* identifier
  (`damage_type/<path>.json`), so the `.json` suffix takes part. `-` (0x2D) sorts before `.`
  (0x2E), and `a.b.json` sorts before `a.json`.
- Evidence (regtest, damage_type):
  - Vanilla wire order: `aaa:a-b, review:a-b, review:a.b, review:a, review:a/b, review:a0, review:a_b, review:ab`.
  - mcrs: `review:a, aaa:a-b, review:a-b, review:a.b, review:a/b, review:a0, review:a_b, review:ab`.

  Vanilla's own data has no such ids (checked all 8,369 files), so the vanilla-only comparison
  above matches.
- Impact: clients take ids from the server's packet, so the wire stays self-consistent. The ids and
  any registry-order-dependent behaviour (for example structure-set iteration in worldgen) diverge
  from vanilla for such packs. The README claim "vanilla Identifier ordering" is only true for
  vanilla data.
- Fix: sort by `(path + ".json", namespace)`, or keep the file identifiers as sort keys.

### m2 — minor: `tags_for_sync()` includes 5 registries vanilla never sends
- **FIXED**: `tags_for_sync()` is restricted to `networkSafeRegistries` (static + synchronized, non-empty); `all_tags()` keeps everything. The jar/dir differential now reports 15 tag registries, like the reviewer's wire capture (was 20).
- Evidence: the wire capture has 15 tag registries. mcrs also returns `minecraft:villager_trade`,
  `worldgen/feature`, `worldgen/flat_level_generator_preset`, `worldgen/structure` and
  `worldgen/world_preset`. The 773 tags vanilla does send are identical.
- Fix: filter to the static registries and `SYNCHRONIZED_REGISTRIES`, as
  `RegistrySynchronization.networkSafeRegistries` does. Not verified against a real client, but
  sending tags for unknown registries is outside vanilla's protocol.

### m3 — minor: chunk decoding is stricter than vanilla, with one silent data change
- **PARTLY FIXED** in `mc-anvil/src/chunk.rs`: absent section biomes (and absent sections) are `minecraft:plains` (evidence: `misc mkbad` + `nobiome` on a fresh copy of `bad-pre`: before `minecraft:badlands`, after `minecraft:plains`); a heightmap of the wrong length is ignored and dropped from the record (recomputed), like vanilla. **NOT FIXED (deliberate)**: unknown blocks, invalid property values and a missing `Status` still refuse the chunk, because vanilla's leniency there replaces data (air, default property, regeneration) and mcrs keeps the stored record intact instead.
- Evidence (`misc mkbad`, then the official server on world `bad`):

  | Input | mcrs | Vanilla |
  |---|---|---|
  | Unknown block | `Err(unknown block)` | "Recoverable errors when loading section ... -> using default" (air) |
  | `oak_stairs[facing=up]` | `Err(invalid block properties)` | silently uses the default for that property |
  | 3-long heightmap | `Err(invalid heightmap length)` | "Ignoring heightmap data ... expected: 37, got: 3" and recomputes |
  | Missing `Status` | `Err` | "missing level data, skipping" and **regenerates the chunk**, so mcrs is safer here |
  | **Section without `biomes`** | reads Ok and **writes `minecraft:badlands`** (biome id 0 in registry order, `chunk.rs:116-121`) | uses `minecraft:plains` (`misc nobiome`) |

- Fix: default missing biomes to `minecraft:plains`. Decide deliberately between strict and
  vanilla-lenient for unknown blocks and properties; if lenient, log and keep the raw palette
  entry so nothing is destroyed.

### m4 — minor: NBT limits are tighter than vanilla
- **FIXED**: depth 512 (`MAX_NBT_DEPTH`) for all storage reads; byte quotas are configurable (`Limits`, `RegionStorageOptions::limits`, `read_gzip_nbt_with`) and exceeding them is the distinct `Error::TooLarge`. `m4_deep_nbt_is_accepted` regression test (depth 300) and a depth-512 unit test on a 2 MiB thread stack.
- `lib.rs:36-51`: depth 128 and 64 MiB. Vanilla `NbtAccounter.unlimitedHeap()` allows depth 512
  and no byte quota for chunks and players.
- Evidence: a chunk whose NBT nests 200 levels deep (vanilla-valid, for example deep
  `custom_data`) → `NBT nesting deeper than 128`.
- Fix: depth 512. Keep a byte quota but make it configurable, and report "too large" distinctly so
  callers never regenerate.

### m5 — minor: no `level.dat_old` fallback
- **FIXED**: `LevelData::load` = vanilla `getUnfixedDataTagWithFallback` + `restoreLevelDataFromOld` (uses `level.dat_old`, moves the damaged file to `level.dat_corrupted_<date>`, restores `level.dat` by copy). `LevelData::read` stays strict and read-only (used by `validate_world`). Evidence (`misc level`): after `LevelData::load -> Backup { primary_error: "invalid gzip header", corrupted: Some(.../level.dat_corrupted_...) }` and for a missing file `Backup { ..., corrupted: None }`; unit test `level_dat_old_fallback`. mc-server must call `load` to benefit (cross-team request).
- `LevelData::read` with a corrupt `level.dat` and a good `level.dat_old` → `invalid gzip header`.
  With `level.dat` missing → `No such file`.
- Vanilla falls back to `level.dat_old`.
- The backup *write* side is fine and safer than vanilla: copy, then rename over, so `level.dat`
  always exists.

### m6 — minor: `JarSource` nested-jar heuristic hijacks data-pack zips
- **FIXED**: only an archive with `META-INF/versions.list` is treated as the bundler, and only the jar it names is used. Evidence (`misc nestedpack`): before `pack.mcmeta visible=false, tag = dirt` (nested jar), after `visible=true, tag = stone`; unit test.
- `archive.rs:20-37`: any zip with a `META-INF/versions/*.jar` entry is replaced by that jar.
- Evidence (`misc nestedpack`): the pack's `pack.mcmeta` became invisible and its tag content came
  from the nested jar.
- Fix: apply the bundler logic only to the server jar (for example, a constructor flag), or only
  when `META-INF/versions.list` exists.

### m7 — minor: `PackStack::from_world` pack selection differs from `MinecraftServer.configurePackRepository`
- **FIXED**: `PackStack::from_world` now runs `PackRepository::configure` (new world packs auto-enabled, ids in both lists loaded, missing ids skipped with a warning, `vanilla` forced). `m7_*` regression test.
- Vanilla auto-enables new packs found in `world/datapacks` that are in neither list (logged
  "Found new data pack file/x, loading it automatically"). It loads ids that are in both Enabled
  and Disabled, and forces `vanilla` when the selection is empty.
- mcrs does none of these (`pack.rs:74-108`).

### m8 — minor: other gaps
- **FIXED**: `RegionFile::clear`/`RegionStorage::clear` (vanilla `RegionFile.clear`); `RegionStorageOptions { compression, compression_level, cache_size }` (`Compression::from_property` maps `region-file-compression`); LZ4 tolerates a missing terminator and trailing bytes; a failed header write keeps old and new sectors reserved and rewrites the table later; `SessionLock::check()` (vanilla `checkLock`: lock file deleted/replaced). **Unchanged (documented)**: two handles on one file are not coordinated (callers serialize under `session.lock`, like vanilla); flock+OFD on NFS untested.
- No `clear`/delete of a chunk entry. Vanilla `RegionFile.clear` is used for empty entity and POI
  chunks.
- `RegionStorage::write` hard-codes zlib (`region.rs:357-358`) and ignores `region-file-compression`.
- The LZ4 decoder requires the terminator block and no trailing bytes. Vanilla's NBT reader stops
  at the end of the root, so it tolerates both (low impact).
- If the header write fails after the 4-byte location write succeeds, the in-memory `used` bitmap
  and the on-disk header diverge. A later allocation can then reuse sectors the disk header points
  at (theoretical; needs an I/O error).
- Two `RegionFile`/`RegionStorage` handles on one file have independent allocators and will
  overlap. This is documented as "caller must serialize"; vanilla relies on `session.lock` the
  same way.
- `SessionLock` never re-checks validity before saves (vanilla `checkLock`). On NFS, where flock is
  emulated with POSIX locks, the flock + OFD combination may conflict with itself (not tested).

## Working-tree observations (uncommitted, being written by another agent; not reviewed in depth)
- `src/files.rs` is unchanged, so C1 and C2 also exist in the working tree. The new
  `saved.rs::write_saved_data` uses `write_gzip_nbt`, so `world_gen_settings.dat` and
  `game_rules.dat` inherit the stale-temp failure (C2).
- **FIXED** (C2 path): saved data now uses the unique-temp `atomic_write`.
- **FIXED**: `WorldSettings::save` merges keys the typed model does not know back from the file it read (`merge_unknown_world_gen_keys`, unit test `world_gen_unknown_keys_survive_save`); vanilla files themselves round-trip exactly (`tests/vanilla_worlds.rs`).
- `WorldSettings::save` (`newworld.rs`) re-encodes `world_gen_settings.dat` from the typed model.
  `Generator::from_nbt` for `minecraft:noise` keeps only `biome_source` and `settings`, so any other
  generator-level keys would be dropped on save. Verify a byte or semantic round trip against
  official worlds before this writes to real worlds.
- **NOT FIXED (documented, by design)**: `create_new_world(.., overwrite: true)` and
  `WorldSettings::save` do not take `session.lock` themselves. Callers must hold it (README).

## Re-verification after the storage fix

Storage-fix engineer, 2026-11-02. The reviewer's harness was copied to `run/storage-fix/harness/`
and pointed at the fixed crates; the original harness was rebuilt unchanged against the reviewed
snapshot for the "before" column. Worlds were copied to `run/storage-fix/work/` before any
modification. Official server: Java 25, port 25645, one JVM at a time, all stopped. Logs:
`run/storage-fix/logs/`.

| Check | Before (reviewed code) | After |
|---|---|---|
| Regression tests written against the review-time API (`mc-anvil/tests/review_regressions.rs`, `mc-registry/tests/review_packs.rs`) | 0/10 pass | 10/10 pass |
| C1 `misc players` (vanilla-written `players/data` file) | `FAILED: No such file or directory` | `OK pos [114.5, 64.0, -1653.5]` |
| C1 official server reads a player written by `PlayerData::write` (marker position) | n/a | `logged in ... at (116.5, 64.0, -1651.5)` |
| C2 `misc stale-tmp` | level.dat 3/3 `File exists (os error 17)`, `.mcc` write refused | 3/3 `Ok`, `.mcc` write `Ok` |
| M1 `misc truncate` 841-chunk region, cut 1/2/8/64/603 sectors (vanilla model 840/839/835/784/312) | 840/0/0/0/0 readable, region unwritable after cut ≥ 2 | 840/839/835/784/312, writable |
| M1 fuzz, 1,200 mutations of a 119-chunk region | regions refused at open: s0 19/200, s1 (one header entry) 200/200, s3 199/200, s4 179/200, s5 200/200; 0 panics | 1,200/1,200 open; 0 panics; peak RSS 28.5 MB |
| M1 fuzz, 600 mutations of the 841-chunk region | (review: s1 500/500 refused) | 600/600 open, 0 panics, 457 s, peak RSS 38.8 MB |
| M1 adversarial: 0/4096/8191-byte files; overlap / past-EOF / count 0 / into-header entry next to a good chunk | all refused | all open; the good chunk reads; bad entries are `Error::Corrupt` |
| M4 `misc mcc-collide` | r.0.0's external chunk `OVERWRITTEN` | local-coordinate write refused, r.0.0 chunk `intact` |
| M5 `misc zipbomb` (815,556-byte zip, 4 × 200 MiB declared 0) | loaded, peak RSS 1,067,100 kB | `Err(... zip bomb?)` in 0.1 s, peak RSS 91,716 kB |
| M6 `misc packs2` on `regtest` | `oldfmt`, `review` (overlay `ov.1`), `badtag` all fail | all load; `review_bad` dropped, `review_good`/`review_oldfmt`/overlay tag present |
| M6/m1/m2 registry + tag dump of `regtest` vs the official server's wire capture | packs did not load | 32 registries / 440 entries in identical order, 776 tags identical, no extra tag registries |
| m2 vanilla jar vs wire capture | 5 extra tag registries | 0 extra; 432 entries / 773 tags identical |
| m3 `mkbad` + `nobiome` on a fresh copy of `bad-pre` | section biomes `minecraft:badlands` | `minecraft:plains` |
| m4 depth-200 chunk | `NBT nesting deeper than 128` | reads (limit 512) |
| m5 `misc level` (corrupt / missing `level.dat`, good `level.dat_old`) | `invalid gzip header` / `No such file` | `LevelData::load` → `Backup` (damaged file moved to `level.dat_corrupted_<date>`), `level.dat` restored |
| m6 `misc nestedpack` | `pack.mcmeta` invisible, tag from nested jar | `pack.mcmeta` visible, pack's own tag |
| Kill -9 during writes (`killtest`, 60 rounds) | 0 corrupt (review) | 0 corrupt, 0 writer errors, no leftover temps |
| Roundtrip of the 4 official worlds (normal deflate, LZ4, large biomes, amplified) | 23,837 records, 23,345 typed, 0 errors (review) | 23,837 records, 23,345 typed, 0 errors, 0 block/biome/light/heightmap mismatches, same 3 neutral diff categories, `validate_world` 0 issues |
| Official server restarted on the 4 rewritten worlds | no errors (review) | no WARN/ERROR lines besides offline mode, saved and stopped normally |
| `mc-anvil/tests/official_server.rs` (13 ignored tests: API-created worlds loaded by the official server) | 13/13 (previous agent) | 13/13 |
| Session lock: mcrs holds it, official server starts (`lockrev`) | `already locked` (review) | `DirectoryLock$LockException: ... already locked` |
| `validate_world` on a copy with the last record of a region cut | whole region refused | 9,109 chunks read, 1 issue: that chunk, `stream is truncated` |

Not re-run: the palette torture world (`torture`/`tcheck`; palette code unchanged) and the vanilla
re-save baselines.

## Reproduction
```
export PATH=$HOME/.cargo/bin:$PATH CARGO_TARGET_DIR=$HOME/.cache/mcrs-target/review-storage CARGO_BUILD_JOBS=4
git archive 5bce053 | tar -x -C run/review-storage/snap
cd run/review-storage/harness && cargo build --offline --bins
tools/gen_all.sh                     # official worlds (ports 25655)
roundtrip worlds/<w> worlds/<w>-mcrs zlib|lz4 ../../reference/generated
tools/run_all.sh                     # vanilla reload of rewritten worlds + baselines
worlddiff A B; torture; tcheck; fuzz; misc {stale-tmp,truncate,killtest,zipbomb,packs2,mcc-collide,mkbad,nobiome,players,...}
vanilla.py {capture,lockrev,join,cmds}; compare_registries.py
```
Logs: `run/review-storage/logs/` (`roundtrip-*.txt`, `run-*.log`, `fuzz*.txt`, `cmds-*.log`,
`vanilla-registries-*.json`, `mcrs-registries-*.json`, `capture*.out`, `phase2.out`).

## Prioritized fix list
1. C1 player directory (+ `.dat_old` fallback). 2. C2 unique temp names and stale-temp cleanup.
3. M1 vanilla-tolerant region open (0-byte and short files, per-entry invalidation).
4. M3 flush, close and eviction fsync. 5. M4 coordinate validation. 6. M5 actual-byte zip
accounting. 7. M2 server-level policy: version and read errors must never lead to regeneration.
8. M6 data-pack tolerance. 9. The minor items.
