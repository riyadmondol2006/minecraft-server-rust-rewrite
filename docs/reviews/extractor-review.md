# Review: Java extractor, worldgen oracle, mc-data tables, mc-worldgen-diff (commit 29b61e8)

Reviewer: independent review agent, 2026-11-02. Scope: `tools/java-extractor/*`, the extractor part
of `tools/datagen/gen_mc_data.py`, `crates/mc-data` (generated properties and `properties.rs`),
`crates/mc-worldgen-diff`, `tools/difftest.sh`, `tools/extract-data.sh`.

Throwaway tools (gitignored, local only) are in `run/review-extractor/scripts/` (independent
Python NBT/Anvil reader and comparators, official-server driver, mutation suite),
`run/review-extractor/javacheck/` (Java property dumper against the jar) and
`run/review-extractor/rustcheck/` (mc-data accessor dumper). Seed 12345 throughout, overworld.

## Verdict

- **Extracted tables (blocks, items, entities): trustworthy** after fix M2. All 35,723 states ×
  32 fields, 1,658 items and 161 entities match the jar bit-for-bit. The one systematic error
  was position-dependent shapes of offset blocks, now fixed and verified at 151,000
  (state, position) pairs.
- **Oracle `biomes` and `terrain`: trustworthy.** They match chunks saved by the plain official
  server exactly wherever vanilla's own save isn't contaminated by neighbours' features.
- **Oracle `features` / `full`: trustworthy only as "vanilla under a documented decoration
  order".** Before fix C1, `full` wasn't even reproducible from run to run. Vanilla itself is
  nondeterministic at chunk borders (two official-server runs: 99.80% of blocks equal), so
  "100% identical to vanilla" isn't a well-defined target for these statuses. The fixed oracle
  defines one canonical order that a Rust implementation can replicate. `full` is the
  pre-post-processing, pre-tick snapshot (M3), not what a server saves for ticking chunks.
- **mc-worldgen-diff: trustworthy.** All 28 mutation cases behave as documented, and input
  handling is bounded with no panics.

## Measured numbers

Official server: `java -jar server.jar nogui` in `run/review-extractor/vanilla-normal`, port 25631,
`forceload add -64 -64 79 79` (chunks −4..4) and `forceload add 1920 -640 1999 -561` (chunks
120..124 × −40..−36), wait 120 s, `save-all flush`, `stop`. A second world, `vanilla-frozen`
(port 25632), ran `tick freeze` first. Ring = Chebyshev chunk distance from the forced
rectangle. In vanilla, ring 0 is entity-ticking, ring 1 is block-ticking (both post-processed
and ticked), ring 2 is FULL but neither post-processed nor ticked, ring 3 is
`initialize_light`, ring 4 is `terrain`, ring 5 is `biomes`.

| Comparison (region A unless noted) | ring | blocks equal | biomes | heightmaps |
|---|---|---|---|---|
| original oracle `full` vs vanilla | 0 (81 ch) | 99.676878% | 100% | 99.453848% |
| | 1 (40) | 99.549230% | 100% | 96.872559% |
| | **2 (48)** | **99.471219%** (4,693,641/4,718,592) | 100% | 93.756104% |
| original oracle `full` vs vanilla, region B | 0 / 1 / 2 | 99.981323% / 99.960200% / 99.972630% | 100% | 100% |
| fixed oracle `full` vs vanilla | 0 / 1 / 2 | 99.656960% / 99.464595% / 99.392001% | 100% | 98.88 / 95.23 / 91.62% |
| **vanilla vs vanilla** (normal vs frozen) | 0 / 1 / **2** | 99.909942% / 99.817988% / **99.802865%** (32/48 chunks differ) | — | — |
| | 3 / 4 / 5 / 6 | 99.755496% / 99.968815% / 100% / 100% | — | — |
| oracle `terrain` vs vanilla terrain-status chunks | 4 (64) | 99.436649% overall; **0 / 2,050,560** differences ≥12 blocks from decorated chunks | 100% | far columns 32,040/32,040 |
| oracle `biomes` vs vanilla biomes-status chunks | 5 (72) | 100% | 100% | (none present) |
| original oracle `full` vs itself (two runs, chunks −4..4) | — | 99.771595%, 47/81 chunks differ | 100% | 82,139/82,944 |
| fixed oracle `full` vs itself (three runs) | — | 100%, 81/81 identical | 100% | 100% |
| oracle `features` vs itself (two runs, −3..3) | — | 100%, 49/49 | 100% | 100% |

Distance profile of terrain-status differences (blocks from the nearest decorated chunk:
differences/total): 1: 12,721/370,176 · 4: 3,657/379,392 · 8: 233/391,680 · 10: 12/397,824 ·
11+: 0. That is feature spill from ring-3 neighbours, which vanilla writes into terrain-status
proto-chunks (FEATURES write radius 1). Vanilla-vs-vanilla shows the same effect (ring 4:
99.9688%). The top FULL differences are lush-cave moss/clay patches, cave vines and dark-oak
canopies: border features whose outcome depends on decoration order. In region B the top
ring-0 differences are ticking effects (`water → bubble_column` 258, `air → lava/water`).

Heightmaps: every oracle dump is self-consistent (WORLD_SURFACE recomputed from its blocks:
43,264/43,264 full columns, 92,416/92,416 terrain columns), and so is vanilla (43,264/43,264).
All 4,803 heightmap columns that differ between oracle and vanilla also have differing blocks.
There's no heightmap off-by-one; absolute values = saved raw + min Y. Heightmap key sets equal
vanilla's saved sets: none at biomes, all six (incl. `*_WG`) at terrain, four at full. Vanilla
also saves six at initialize_light, and oracle features dumps carry six; I didn't compare a
vanilla features-status save directly.

Other checks that passed:
- **Index orders** in the README match `Oracle.java`. Blocks `(y*16+z)*16+x`, biomes
  `(y*4+z)*4+x`, heightmaps `z*16+x`, sections in ascending Y, status namespaced
  (`minecraft:full`, from `ChunkStatus.getName()` = registry key). Confirmed independently: my
  reader decodes vanilla region files with vanilla's layout and matches 100% where expected,
  and my schema writer re-encodes a dump byte-for-byte.
- **Seed parsing.** `--seed '  Héllo wörld ✓ 🎲 '` → oracle world seed 1858232874 = Java
  `String.hashCode` of the trimmed string = official server `/seed` → `Seed: [1858232874]`. The
  oracle goes through `DedicatedServerProperties` → `WorldOptions.parseSeed`.
- **Data packs are applied to worldgen.** A pack overriding `noise_settings/overworld`
  `default_block` turned 9,253 stone into diamond_block in chunk 0,0; every other block count
  was identical. A malformed pack failed through vanilla's codec errors.
- **No Mojang code committed.** The commit adds original helper Java (API calls only) and
  generated Rust tables; jars, JSON and decompiled code stay under gitignored
  `reference/`/`run/`.

## Findings

### C1 — critical — `full` dumps were not reproducible (decoration order) — **fixed**
Evidence: two runs of `run.sh worldgen --seed 12345 --status full` over chunks −4..4 (the
original agent's `run/extractor/full` and mine): `compare_dumps.py` → `chunks 81 (differing 47);
blocks 99.771595%`, with differences concentrated at chunk edges (distance 0: 4,135 … 7: 271).
Cause: a FULL request makes vanilla decorate its 3×3 neighbours concurrently in scheduler order
(`ChunkPyramid`: LIGHT needs INITIALIZE_LIGHT at radius 1, FEATURES has write radius 1), and
features overlap across borders. Spawn search, which ran for `full` only, decorated more chunks
in scheduler order. A yardstick that changes between runs makes every later "match rate"
meaningless.
Fix (`Oracle.java`): all statuses skip spawn search. For `full`, the range plus a one-chunk
margin is decorated one chunk at a time in z-then-x order (each `getChunk(FEATURES)` blocks,
and the status is asserted) before promotion to FULL. Three runs are now identical (81/81
chunks, 100% blocks, biomes and heightmaps). `features` was already deterministic (49/49) and
is now documented: it includes writes from chunks earlier in the order and none from later
ones. README documents both orders and that results depend on the requested range.

### M1 — major — exports over 60 s were killed by vanilla's watchdog, leaving partial dumps — **fixed**
Evidence: `worldgen --status terrain --x0 -9 --z0 -9 --x1 9 --z1 9` (361 chunks) →
`[Server Watchdog/ERROR]: A single server tick took 60.00 seconds … Considering it to be
crashed`, exit 1, with 116 of 361 `c.*.nbt` left in `--out`. `biomes` left 209. The export
runs inside `initServer` on the server thread, so `max-tick-time` (60 s) applies. Before this
fix the documented "maximum 4096 chunks" wasn't reachable.
Fix: `max-tick-time=-1` in the oracle's properties. `--out` must be empty or absent; files are
written to `--out/.incomplete/` and moved into place only when the whole range succeeds. The
fixed 15-minute hang guard (too short for 4,096 FULL chunks at about 0.5 s/chunk) now scales
to 15 min + 3 s per chunk. After the fix, 361 terrain chunks took 239 s and 361 biomes
chunks 152 s, both exit 0.

### M2 — major — offset blocks' shapes were valid only at the origin — **fixed**
Evidence: the Java checker evaluated shapes at (1234, 70, −5678) as well as at the origin. 110
states differed, including the **collision** shapes of bamboo (12), pointed_dripstone (20) and
sulfur_spike (20). Vanilla moves collision/outline/support by `getOffset(pos)`
(`BlockBehaviour.Properties.offsetType`, `Mth.getSeed`). The table stored the shape already
moved by the origin offset and exported neither the base shape nor the max offsets, so no
consumer could compute the correct shape at another position. `crates/mc-server/src/game/mod.rs:1090`
(`player_intersects_block`) uses `collision_shapes()` as position-independent.
Fix: the extractor stores the unmoved base shape. It first verifies that base + `getOffset(q)`
reproduces vanilla bit-exactly at 32 probe positions (and throws otherwise). It adds per-kind
`collision_offset`/`outline_offset`/`support_offset` flags, because 41 offset states (e.g.
short_grass, small_dripleaf) keep an unmoved outline, plus `max_horizontal_offset` and
`max_vertical_offset`. mc-data adds `BlockState::offset(x, y, z)` (a port of the XZ/XYZ
functions with Java int-wrapping `getSeed`, float division and double clamp) and
`collision_shapes_at`, `outline_shapes_at`, `support_shapes_at`.
Verification: Java vs Rust over 151 offset states × 1,000 positions (including `Integer.MAX/MIN`
and ±30,000,000): mismatches in offset/collision/outline/support = `[0, 0, 0, 0]`. A first
attempt that moved every offset state's outline produced 41,000 outline mismatches, which is
what led to the per-kind flags. The full origin table comparison is still 0 mismatches. A
regression test `properties::tests::offset_shapes_follow_position` uses jar-recorded bit
patterns. Cross-team request filed for mc-server to use the `*_at` accessors.

### M3 — major — `full` is the pre-post-processing, pre-tick snapshot (undocumented) — **documented, not changed**
Evidence: vanilla runs `LevelChunk.postProcessGeneration` only in `ChunkMap.prepareTickingChunk`,
i.e. when a chunk becomes block-ticking. The oracle's `getChunk(FULL)` ticket (level 33) never
reaches that. The oracle's own saved world for chunks −4..4 holds 15,253 pending
post-processing positions, 101 fluid ticks and 343 block ticks across 81 FULL chunks. A server
world's ticking chunks have these applied (fluid flow, neighbour-shape updates such as fence
connections), so they can't match these dumps exactly. The README said only "before normal
server ticks". It now states this explicitly. Recommendation: add a separate oracle mode that
promotes the range to block-ticking in a fixed order and dumps after post-processing (no
ticks), and have the server team test post-processing against it.

### M4 — major (interpretation) — "identical to vanilla" for features/full needs a fixed order — **documented**
Vanilla vs vanilla gives 99.80% at ring 2. The fixed oracle vs a real server world (99.39% at
ring 2) is in the same range as the original oracle (99.47%), because any fixed order differs
from a real server's scheduling. World-level parity claims must therefore be "matches the
oracle under the documented order", never "matches a world produced by a server". Rust
dumpers driven by `difftest.sh` get identical range options, so they can and must replicate
the order. `difftest.sh` with a stand-in dumper that re-runs the oracle now reports 100% and
exit 0 for `full`; with the original oracle it would usually have failed (two original runs
differed in 47/81 chunks).

### m1 — minor — hard-coded port 25620 — **fixed**
Every run bound 127.0.0.1:25620, so concurrent runs failed and agents outside that range
(e.g. this review, 25630–25639) couldn't comply with the port plan. Now `MCRS_ORACLE_PORT`
(default 25620) is read by `run.sh`. It's an environment variable rather than a CLI flag so
`difftest.sh` still passes identical options to Java and Rust. Two oracles ran concurrently on
25635/25636, and an invalid value is refused.

### m2 — minor — script robustness — **fixed**
- `build.sh` ran `python3 -` without `-I`, so modules in the current directory could shadow
  stdlib imports. Now `-I`.
- `extract-data.sh` broke for a relative jar argument, because the data generator runs after
  `cd "$TMP"`. Now `realpath`. This line predates 29b61e8.
- `difftest.sh` overwrote the caller's `CARGO_TARGET_DIR`/`CARGO_BUILD_JOBS`. Now these are
  defaults only.
- Every script ran correctly from this repo path, which contains spaces (`build.sh`, `run.sh`,
  `difftest.sh` end-to-end).

### m3 — minor — generator emitted JSON escapes as Rust string literals — **fixed (extractor section)**
`rust_str = json.dumps` produces `é`, `\b` and `\f`, which aren't valid Rust escapes. This
is latent: there's no non-ASCII or control character in the current data (checked). The
extractor section now uses `rust_lit`, which emits `\u{..}`. The coordinator's other sections
still use `rust_str`.

### m4 — minor — no-op `spawn-chunk-radius` property — **removed**
26.3 has no such server property (no spawn chunks; spawn search is in `MinecraftServer.setInitialSpawn`).

### m5 — minor — panics on out-of-range ids in mc-data accessors — **not fixed (API owner: coordinator)**
`BlockState(pub u16)`, `Item(pub u16)` and `EntityKind(pub u16)` can hold any value, and
`physical()`/`properties()` index the tables, so they panic for an invalid id; `Item::name()`
uses `expect`. `Item::from_id`/`EntityKind::from_id` validate. Callers must validate untrusted
ids before constructing these types.

### m6 — minor — FlatGenerator emits all 6 heightmaps at FULL — **not ours (worldgen)**
Vanilla FULL chunks carry 4. The comparator rejects mismatched heightmap sets with exit 2, so a
Rust FULL dump made with `dump_generated` from such a generator can't be compared with oracle
FULL dumps until the generator emits vanilla's set.

### info
- `run/extractor/session.*` directories, including worlds, are kept forever (documented).
  `build.sh` never refreshes already extracted libraries if `server.jar` changes. There are no
  library basename collisions today (39 jars).
- mc-worldgen-diff mutation suite (`scripts/mutate.py`, base: 81 fixed `full` dumps), 28/28 as
  specified:
  - Exit 1 with the correct absolute position: block (3,69,7), last block (15,319,15), biome
    quart (3,−7,2), heightmap (1,1), Status, DataVersion.
  - Exit 0: biome-palette reorder, unused palette name, section order swapped, section Y as Int.
  - Exit 2: missing/extra heightmap, missing/duplicate section, xPos mismatch, short array,
    negative or out-of-range biome index, missing/extra chunk, trailing bytes, truncated/empty
    file, declared IntArray length 2³¹−1 (quota error, no allocation), 100,000-deep nesting
    (depth error), gzip-wrapped file.

  mc-nbt bounds every declared length by an accounted quota and the remaining input before
  allocating.
- Regression tests added:
  - `mc-worldgen-diff` `block_status_and_heightmap_mutations_detected`.
  - The adapter test now pins section Y, block index order and absolute heightmaps (grass top
    → −60).
  - mc-data `offset_shapes_follow_position`.

  `cargo test -p mc-data -p mc-worldgen-diff --all-features`: 11 pass.
  `cargo clippy -p mc-data -p mc-worldgen-diff --all-features --all-targets --no-deps -- -D warnings`:
  clean. `cargo check --workspace --all-targets`: ok.
- Regeneration: `run.sh extract` then `gen_mc_data.py`. Only `generated/properties.rs` changed
  (other generated files are byte-identical by md5). Items, entities, biomes and the name lists
  are identical to the previous extraction. The previous `reference/extracted` is kept in
  `run/review-extractor/extracted-before-fix/`.
- All JVMs started by this review were stopped (oracle runs exit by themselves; the official
  servers were stopped with `stop`); no listeners remain on 25620–25639.
