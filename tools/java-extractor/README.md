# Vanilla 26.3 extraction and worldgen oracle

Development tooling only. Requires the user's `server.jar`, extracted
`reference/server-26.3.jar`, and Java 25 (`/usr/bin/java`, `/usr/bin/javac`).
`build.sh` extracts the bundled libraries into `run/extractor/libraries` and
compiles the original helper code with plain javac; no dependency downloads.
Production never runs Java. Reference JSON, jars, worlds, logs and dumps remain
under gitignored `reference/` or `run/extractor/`.

Run from any directory. Relative `--out` and `--datapack` paths resolve against
the repository root. Each invocation uses a new `run/extractor/session.*`
working directory. These directories are retained for debugging, including
vanilla logs and saved worlds. Worldgen binds **127.0.0.1:$MCRS_ORACLE_PORT**
(default 25620) during the run; concurrent runs need distinct ports. The server
stops before the command exits. `--out` must be empty or absent; chunks are staged
in `--out/.incomplete/` and moved into place only after the whole range succeeded.
Vanilla's 60 s tick watchdog is disabled (the export runs inside server init); a
hang guard of 15 min + 3 s per chunk (range plus margin) still applies.
Sampling, biome queries and extraction load packs without starting a server.
JSON results go to stdout; vanilla logs go to stderr. Failures exit nonzero.

```sh
tools/java-extractor/build.sh
tools/java-extractor/run.sh extract --out reference/extracted
python3 -I tools/datagen/gen_mc_data.py .
tools/java-extractor/run.sh worldgen --seed 12345 --dimension minecraft:overworld \
  --status terrain --x0 -4 --z0 -4 --x1 4 --z1 4 --out run/extractor/terrain
tools/java-extractor/run.sh worldgen --seed 12345 --dimension minecraft:overworld \
  --status full --x0 -4 --z0 -4 --x1 4 --z1 4 --out run/extractor/full
tools/java-extractor/run.sh sample --seed 12345 --dimension minecraft:overworld \
  --df finalDensity --points '0,64,0;-17,-32,99'
tools/java-extractor/run.sh sample --seed 12345 \
  --df minecraft:overworld/continents --points '0,0,0'
tools/java-extractor/run.sh biome --seed 'hello world' --dimension minecraft:the_nether \
  --quart-points '0,16,0;-1,8,-1'
tools/java-extractor/run.sh random --seed 'hello world' --x -4 --y 64 --z 4 --count 5
```

## Worldgen semantics

This version's actual vanilla statuses are `empty`, `structure_starts`,
`structure_references`, `biomes`, **`terrain`**, `features`, `initialize_light`,
`light`, `spawn`, `full`. See `ChunkStatus` and
`NoiseBasedChunkGenerator.buildTerrain`. There are no separate `noise`,
`surface`, or `carvers` statuses in 26.3. Those requested CLI values explicitly
fail as unimplemented; they are **not** aliases for terrain. Capturing those
intermediate phases would require instrumentation within the combined terrain
pipeline, which this helper does not implement.

The supported CLI statuses are `biomes`, `terrain`, `features`, `full`.
Generation uses a real DedicatedServer, WorldLoader, vanilla pack selection,
and ServerChunkCache.getChunk at the requested status. Dependencies, structures,
blending, carvers and decoration are scheduled by vanilla, in one JVM for the
entire inclusive range (maximum 4096 chunks). A snapshot with an unexpectedly
advanced persisted status fails instead of being mislabeled. Traversal is z then
x. Every run marks world data initialized, skipping spawn search (it decorates
chunks in scheduler order). No generator, structure, or dimension settings change.

**Decoration order matters.** Features of neighbouring chunks overlap, so FULL
blocks depend on the order in which the 3x3 neighbours were decorated; vanilla's
multithreaded scheduler makes that order vary. Two official-server runs of seed 12345
differ in 32 of 48 unticked FULL chunks (99.80% of blocks equal), and the original
oracle differed from itself in 47 of 81 chunks. The oracle therefore fixes the order:

- `features`: chunks are requested one at a time in z-then-x order; each snapshot is
  taken right after its own decoration, so it contains features written by chunks
  earlier in that order and none from later ones (deterministic, verified twice).
- `full`: first decorates every chunk of `[x0-1,x1+1] x [z0-1,z1+1]` one at a time in
  z-then-x order, then promotes the requested range to FULL (deterministic, verified
  three times). A Rust dumper must decorate the same extended range in the same order;
  results depend on the requested range.
- `full` snapshots are taken **before** `LevelChunk.postProcessGeneration` and before any
  tick. A real server applies post-processing (fluid ticks, neighbour-shape updates)
  when a chunk becomes block-ticking: 81 FULL chunks of seed 12345 still carried
  15,253 pending post-processing positions and 444 scheduled ticks. Saved worlds of
  ticking chunks are therefore not expected to match these dumps exactly.
- `biomes`/`terrain` are order-independent (terrain write radius is 0).

Heightmap sets match what vanilla saves (checked for `biomes`: none, `terrain`: all six
including `*_WG`, `full`: the four final ones); `features` dumps carry all six.

`--datapack DIR` copies one pack directory (containing `pack.mcmeta` and `data/`)
into the fresh world's datapacks directory before WorldLoader runs. The pack is
selected through vanilla's new-world configuration. It applies to worldgen,
biome and density queries; invalid packs fail through vanilla validation.
Dimensions use names such as `minecraft:overworld`, `minecraft:the_nether`,
`minecraft:the_end`. Seeds go through Main's DedicatedServerProperties and
WorldOptions parsing, including signed longs and Java String.hashCode fallback.
An empty seed has vanilla's random-seed behavior, so use an explicit seed for
repeatable experiments.

Density queries accept the Java NoiseRouter accessor names (`temperature`,
`vegetation`, `continents`, `erosion`, `depth`, `ridges`, `chunkSurfaceLevel`,
`finalDensity`) or a density-function registry identifier. Values come from
RandomState.sampleBlockValueUncached, using this version's compiled float
samplers, widened to JSON doubles. Biome coordinates are **quart** coordinates;
biome queries use an uncached vanilla resolver with the seeded climate sampler.
`random` returns signed Java longs from
`new XoroshiroRandomSource(seed).forkPositional().at(x,y,z).nextLong()`;
count is bounded to 100000. It does not implement legacy RNG helpers yet.

## Uncompressed named NBT format

Each file is `c.<chunkX>.<chunkZ>.nbt`, standard big-endian named NBT with an
empty root name and a compound root. No gzip/zlib wrapper, no Anvil palettes.

| Field | NBT type | Meaning |
| --- | --- | --- |
| DataVersion | Int | 5023 |
| Status | String | Actual namespaced persisted vanilla status |
| xPos, zPos | Int | Signed chunk coordinates |
| biome_names | List(String) | Chunk-local biome name palette, first encounter order |
| sections | List(Compound) | Every section, including empty ones, ascending Y |
| sections[].Y | Byte | Signed section Y (block Y divided by 16) |
| sections[].block_states | IntArray(4096) | Global Block.BLOCK_STATE_REGISTRY ids |
| sections[].biomes | IntArray(64) | Indexes into this file's biome_names |
| heightmaps | Compound | All heightmaps present in this chunk snapshot |
| heightmaps.TYPE | IntArray(256) | Absolute first free block Y above the highest matching block |

Blocks use `(localY*16+localZ)*16+localX`. Biomes use
`(quartY*4+quartZ)*4+quartX`, with coordinates local to each section. Heightmaps
use `localZ*16+localX`. Empty heightmap columns equal dimension minimum Y.
Heightmaps may be absent before terrain; do not assume every TYPE exists.
Biome palette IDs are local and must be resolved to names when comparing dumps.

## Extracted properties and Rust tables

`extract` calls Bootstrap then WorldLoader with the vanilla pack and applies
components and static registry tags before examining states/items. JSON arrays
for blocks, items and entities are in protocol-ID order. Entity attributes come
from DefaultAttributes. Item components use DataComponentMap.CODEC with loaded
registry ops, including food/tool rules. Other files include fluid, sound-event,
particle-type, mob-effect and enchantment names, plus codec-encoded biomes
(including full climate settings).

Block properties include hardness, resistance, movement factors, lighting,
solid/occlusion flags, tool/drop flags, block entity types, exact fluid states,
four kinds of shapes, map colors, instruments, push reaction, sound events and
predicates. Each shape is an array of six-coordinate AABBs in block units, plus
`<shape>_empty` and `<shape>_full` flags. Full/empty shapes are shared once in
Rust; getters return ordinary slices (full is one [0,0,0,1,1,1] box).
Offset classification uses the vanilla NONE/XZ/XYZ functions' origin displacement
(hasOffsetFunction and nonzero vertical offset); it is valid for these vanilla
functions, not a generic classifier for arbitrary modded offset callbacks.

**Context:** hardness, map color, collision/outline/support geometry, redstone
conduction and suffocation are sampled against EmptyBlockGetter at BlockPos.ZERO
with the default empty collision context. Neighbours and entities can change these results; these tables do not
implement runtime context-sensitive geometry or predicates. Position is handled for
offset blocks: vanilla moves collision/outline/support by `getOffset(pos)`, so the
tables store the **unmoved base shape** plus per-kind `*_offset` flags (some offset
blocks, e.g. short grass, keep an unmoved outline) and the block's max horizontal and
vertical offsets. The extractor verifies base + `getOffset(q)` reproduces vanilla's
shape bit-exactly at 32 probe positions and fails otherwise. Rust: `BlockState::offset`
ports the XZ/XYZ functions and `Mth.getSeed`; use `collision_shapes_at(x, y, z)` etc.
for the shape at a position.
Occlusion/lighting flags are vanilla's cached state properties. `light_block`
uses the actual 26.3 `getLightDampening()` accessor.

mc-data preserves existing APIs and adds `BlockState::physical()`, hardness,
light emission, random ticks, replaceability, four base-shape getters, three
position-aware `*_shapes_at` getters, `offset()`, and `fluid()`.
`has_fluid()` now uses the exact extracted fluid state. `Item` exposes stack and
durability limits, block mapping, rarity and codec component JSON through its
properties. `EntityKind` exposes dimensions and default attributes/properties.
Sound data and biome data remain in extracted JSON rather than typed Rust tables.
Food/tool rules are available as component JSON, not specialized Rust rule types.

## Comparing Rust output

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$HOME/.cache/mcrs-target/extractor" CARGO_BUILD_JOBS=4
cargo run -p mc-worldgen-diff -- run/extractor/full path/to/rust-dumps
tools/difftest.sh /absolute/path/to/rust-dumper --seed 12345 --status full \
  --x0 -4 --z0 -4 --x1 4 --z1 4
cargo test -p mc-data
cargo test -p mc-worldgen-diff --all-features
cargo clippy -p mc-data -p mc-worldgen-diff --all-features --no-deps -- -D warnings
```

The comparator reads two dump directories, checks chunk and section sets,
coordinates, versions, statuses, biome palette bounds and array lengths, and
prints per-section rates, first differing absolute block/quart positions,
heightmap differences and aggregate rates. Exit 0 means exact match, 1 means
content/metadata differences, 2 means invalid input or incompatible chunk,
section or heightmap sets. Input is bounded to 4096 files, 16 MiB per file and
32 MiB accounted NBT allocations per file. It rejects trailing NBT bytes.

`difftest.sh` supplies identical worldgen options to Java and an externally
provided Rust executable; the latter must accept `worldgen ... --out DIR` and
write this format. No Rust vanilla noise implementation is fabricated here.
The optional `rust-generator` feature exposes
`mc_worldgen_diff::dump_generated(&dyn ChunkGenerator, positions, biome_names, out)`
for the current Rust trait. Biome names must be in the generator's registry-ID
order. The adapter is tested with the existing FlatGenerator, which is not a
noise-generation parity claim. Generation metadata uses the generator's actual
status; the adapter preserves whatever heightmap set it produces.
