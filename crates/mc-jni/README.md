# mc-jni (`libmcrs_native`)

The native half of the `mcrs-accel` Fabric mod (`fabric-mod/`): a `cdylib` exposing
`mc-worldgen`'s vanilla-exact terrain and biome steps (and, opt-in, the features step and
`mc-light`'s light propagation) to the official Java server through JNI
(`jni = 0.21.1`). Java class: `mcrs.accel.NativeBridge` (all methods `static native`).

| Method | Purpose |
|---|---|
| `abiVersion()`, `version()` | ABI check (`ABI_VERSION`, bump on any signature/wire change) and build string |
| `blockStateKeys()` | canonical key (`ns:block[k=v,...]`, properties sorted) of every vanilla 26.3 state, by mcrs id — the Java side maps them to its own `BlockState`s (mods shift raw ids) |
| `createGenerator(dim, seed, blob, levelStemJson, biomeNames, paletteBits, flags)` | builds a `NoiseChunkGenerator::from_dimension` from the server's exported worldgen JSON (`MemSource` blob) and returns a handle; `flags` bit 0 also loads the biomes' placed features (needed by `decorate`) |
| `biomeNames(handle)` | the generator's biome indices (used by the wire format) |
| `buildTerrain(handle, int[])` → `long[]` | vanilla `buildTerrain` (doFill + buildSurface + generateCarvers on one noise chunk) for one chunk |
| `buildBiomes(handle, chunkX, chunkZ)` → `int[]` | vanilla `doCreateBiomes` (climate volume + R-tree): the biome index of every quart, `(qy*4+qz)*4+qx`; `null` when the chunk's first lookup is an R-tree tie (see below) |
| `decorate(handle, long[])` → `long[]` | vanilla `applyBiomeDecoration` on a snapshot of the 3x3 neighbourhood, returned as an ordered write log (format below) |
| `sampleBiomes`, `sampleRouter` | uncached biome / noise-router samples for the mod's start-up self-check |
| `freeGenerator(handle)` | drop a generator (builds in flight keep their `Arc`) |

Lighting (`src/light.rs`, Java class `mcrs.accel.light.NativeLight`, over `crates/mc-accel-light`;
used only with `"light": true`):

| Method | Purpose |
|---|---|
| `nativeCreate(minY, height, hasSky, props, faces, occludes, faceCount, bedrock, air)` | one light engine per dimension; the block-state light table (computed by the server) is shared between identical calls |
| `nativeRun(handle, long[] records, length)` → `long[]` | one light batch: mirror updates + propagation of both layers; returns written layers and affected sections (format: `crates/mc-accel-light/src/protocol.rs`) |
| `nativeStats(handle)`, `nativeDestroy(handle)` | counters / free |

ABI version 4 (`ABI_VERSION`; the jar refuses other versions). Every entry point runs under `catch_unwind`; errors and panics become a pending
`java.lang.RuntimeException`, never an unwind across FFI. Inputs are bounded (blob ≤ 512 MiB,
entry ≤ 64 MiB, path ≤ 1 KiB, Beardifier pieces/junctions ≤ 65,536, int[] lengths checked).

## Wire format (`src/terrain.rs`)

Input `int[]`: `INPUT_MAGIC, chunkX, chunkZ, flags, quartsPerChunk`, then the stored biomes of
the 3x3 neighbourhood (z-major, `height/4*16` generator biome indices each), the carver biome
of the 17x17 source chunks (`(dx+8)*17 + (dz+8)`), and the Beardifier (`0`, or `1, affected box,
n, n × (box, adjustment, groundLevelDelta), m, m × (sourceX, sourceGroundY, sourceZ)` in vanilla's
list order).

Output `long[]`: `OUTPUT_MAGIC, sections`, per section `p, palette[p] (mcrs state ids, first
occurrence order), bits, storage longs` in vanilla's `SimpleBitStorage` layout for the bit count
the Java side passed for `p` (or `RAW_SECTION` + 1024 longs of 4 ids when the stored config would
be the global palette), then `WORLD_SURFACE_WG[256]`, `OCEAN_FLOOR_WG[256]` (first available y)
and the post-processing marks (`section << 16 | packed xyz`, vanilla order).

## Biomes (`buildBiomes`)

Vanilla's `fillBiomesFromNoise` looks quarts up section by section in x, y, z order on one thread,
each R-tree search seeded with that thread's previous result (`RTree.lastResult`); only ties
between equally distant leaves depend on the seed. The native side requires the chunk's first
lookup to have a unique nearest leaf (then every seed yields it) and replays the rest of the chain
with vanilla's seeds (`BiomeSource::fill_chunk_seeded`); otherwise it returns `null` and the mod
runs vanilla (about 1 chunk in 2,000 in the overworld). It keeps no thread state of its own.

## Features (`decorate`, opt-in)

Input `long[]`: `"MCF1", chunkX, chunkZ, flags`, then for each chunk of the 3x3 neighbourhood
(z-major): heightmap mask (vanilla `Heightmap.Types` ordinals) + 128 longs (two `int`s) per present
map, `final` (status `terrain` or later), per section `0` (air) or `p, palette[p], bits, n,
storage[n]` (vanilla `SimpleBitStorage` layout) or `RAW_SECTION` + 1024 longs, the biome indices
(4 per long), block-entity positions (`BlockPos.asLong`), scheduled block ticks (`pos, default state
of the block`) and fluid ticks (`pos, code`: water, lava, flowing water, flowing lava).

Output `long[]`: `"MCG1", status, detail`; with status 0: `n` ops of 3 longs (`kind << 32 | flags`,
`pos`, `state | block | fluid code`; kinds block write, block tick, fluid tick) in vanilla call
order, then the block entities features made real (`pos, kind, data`: realized only, loot table +
seed, spawner mob, bee occupants' ticks). Status codes: far read/write, unported behaviour
(feature type or `updateShape`), entities placed, other block-entity data, no features loaded.
The Java side replays the ops through vanilla's `WorldGenRegion` (POIs, block-entity placeholders,
post-processing, heightmaps and ticks then come from vanilla's own code).

## Tests

`cargo test -p mc-jni` (needs `reference/generated`): the wire-format path equals
`NoiseChunkGenerator::generate_proto` (itself verified against vanilla) for overworld, nether and
end chunks with the generator built from a resource blob and a quantized biome parameter list;
`buildBiomes` equals `chunk_biomes` in all three dimensions; `decorate` through the wire format
yields exactly `apply_biome_decoration`'s write log and block entities on the same chunks
(`tests/features.rs`, 6 overworld neighbourhoods, 12,618 ops) and is deterministic;
Beardifier inputs reach the noise; truncated/hostile inputs are errors, not panics; state keys are
unique and round-trip. `cargo run --release -p mc-jni --example bench_terrain -- <dim> <seed>
<half-size> <threads>` times the stages.
