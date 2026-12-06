# mcrs-accel (Fabric, Minecraft Java Edition 26.3)

A server-side Fabric mod that runs the vanilla **`terrain` chunk status** (noise fill with
aquifers, surface rules incl. ore veins, carvers — vanilla 26.3 merges the three into one step)
in native Rust code from this repository (`crates/mc-worldgen`, via `crates/mc-jni`), producing
**bit-identical** chunks, and falls back to the untouched vanilla Java code whenever it cannot
guarantee that. Works on dedicated servers and on the integrated (singleplayer) server; a pure
client does nothing.

> Status: phase 1 (terrain only). Exact on every comparison run so far; on a plain Fabric server
> it cuts chunk-generation CPU by ~23 % (+12 % chunks/s); with C2ME it is at parity. Numbers below.

## What is accelerated

`NoiseBasedChunkGenerator.buildTerrain` is wrapped (`@WrapMethod`, never `@Overwrite`). For each
chunk the mod

1. checks the chunk qualifies (plain `ProtoChunk`, not upgrading/blending an old chunk, no
   below-zero retrogen, heights equal the level, still empty),
2. gathers what Java already stored: the biomes of the 3x3 neighbourhood (vanilla's surface
   reads them through the `WorldGenRegion`), the carver biome of each of the 17x17 source chunks
   through vanilla's own memo (`ChunkAccess.carverBiome`), and the Beardifier built by vanilla's
   `Beardifier.forStructuresInChunk` (rigid pieces, terrain adjustment, jigsaw junctions — in
   vanilla order, so the float sum order is identical),
3. runs noise + surface + carvers natively on one shared noise chunk (vanilla shares one
   `NoiseChunk` between the three; surface and carvers read its caches, so they cannot be split),
4. writes back everything vanilla's terrain step writes: block sections (packed natively in the
   vanilla palette/bit layout and unpacked by `PalettedContainer.unpack`), `WORLD_SURFACE_WG` and
   `OCEAN_FLOOR_WG`, and the post-processing marks (aquifer/surface/carver fluids). Final
   heightmaps are primed by vanilla afterwards, as usual.

Nothing else changes: structure starts, biomes, features, lighting, saving stay vanilla Java.

### Worldgen data comes from the running server

At level load the mod encodes the server's *effective* worldgen registries back to data-pack JSON
with the vanilla codecs (noise settings, density functions, noises, material rules/conditions,
carvers, block/biome/carver tags, biome climate + carver lists; floats written exactly), and the
biome source's runtime parameter list losslessly as quantized longs. So data packs and mods that
change worldgen using vanilla types (e.g. Terralith) are generated natively too. Block states are
mapped by canonical text keys (`ns:block[k=v,...]`), never by raw id (mods shift raw ids).

Before a dimension is accelerated, a self-check compares native vs Java at fixed pseudo-random
points: 256 biome-source lookups and 64 samples of each noise-router function (bit-for-bit).
Then the first `verifyChunksPerDimension` (default 8) chunks, and every `sampleEveryChunks`th
(default 256) after them, are generated **both ways** (vanilla on a scratch copy, through the real
`buildTerrain` so other mods' changes are included) and compared block for block, heightmap for
heightmap, mark for mark; any difference disables the dimension and the chunk gets the vanilla
result.

## Fallbacks (one log line each, generation continues in vanilla Java)

| Situation | Effect |
|---|---|
| No native library for this OS/arch in the jar, or ABI mismatch | mod disabled |
| `enabled`/`terrain` false in `config/mcrs-accel.json` | mod / terrain disabled |
| The `buildTerrain` hook did not apply (mixin conflict) | terrain disabled |
| Conflicting mod (`noisium`, `faster-random`) | terrain disabled |
| Another mod has mixins in classes the native path replaces (noise, density functions, aquifer, Beardifier, surface rules, carvers, climate/biome sources, heightmaps, RNG) and is not known to keep vanilla parity (Lithium, C2ME, Moonrise, FerriteCore, ModernFix, Fabric API) nor listed in `trustedMods` | terrain disabled, the mods and classes are named |
| Dimension generator is not the vanilla `NoiseBasedChunkGenerator`, biome source is not multi-noise/the-end/fixed, a modded density-function/surface-rule/carver type, registry entry that cannot be encoded | that dimension uses vanilla |
| Self-check or chunk verification differs from Java | that dimension uses vanilla |
| Chunk is upgrading / blending with old chunks / not empty / a block state has no counterpart | that chunk uses vanilla |
| Native error or panic (caught, turned into a Java exception) | that chunk uses vanilla; after `maxNativeErrors` the dimension is disabled |

Thread safety: vanilla and C2ME run `buildTerrain` on many threads; the native generator is
immutable and shared, per-chunk state is local, results are deterministic.

## Configuration (`config/mcrs-accel.json`)

```json
{
  "enabled": true,
  "terrain": true,
  "verifyChunksPerDimension": 8,
  "sampleEveryChunks": 256,
  "disableOnMismatch": true,
  "terrainExecutor": "auto",
  "maxNativeErrors": 16,
  "statsLogMinutes": 5,
  "trustedMods": []
}
```

`terrainExecutor`: `async` runs the native terrain task on vanilla's background executor (like
vanilla's own task), `inline` on the thread requesting the chunk (never the server thread), `auto`
(default) = `inline` when C2ME's chunk system is present (C2ME runs vanilla's terrain task inline
too), else `async`. `verifyChunksPerDimension: -1` verifies every chunk (diagnostics; costs a second vanilla run per
chunk). `sampleEveryChunks` keeps verifying every Nth chunk after the first ones (0 = off); the
vanilla reference of a verified chunk runs on the same thread right after the native one (an
optional `@WrapOperation` runs vanilla's terrain task inline only while verifying), which gives a
like-for-like timing. `/mcrs-accel` (op level 2) prints per dimension what is active, chunks
generated natively, ms/chunk, fallbacks with reasons, verified chunks, the same-thread vanilla vs
native time and the estimated thread time saved; the same summary is logged every
`statsLogMinutes` while chunks generate and at shutdown.

## Install

Put `mcrs-accel-<version>+mc26.3.jar` and Fabric API into `mods/` (Fabric Loader ≥ 0.20, Java 25).
The native library is extracted on first start to `.mcrs-accel/natives/<platform>-<sha256>/`
in the game directory.

## Building

```sh
./build-natives.sh                 # cargo build --release -p mc-jni; copies the library to natives/<os>-<arch>/
./gradlew build                    # -> build/libs/mcrs-accel-<version>+mc26.3.jar (packs natives/)
```

Other platforms: build `libmcrs_native` for each target and drop it into `natives/<platform>/`
before `./gradlew build` (the jar packs whatever is there; platforms without a library disable
the mod at runtime). Platform names: `linux-x86_64`, `linux-aarch64`, `windows-x86_64`,
`macos-x86_64`, `macos-aarch64`. In CI: one job per target running
`./build-natives.sh <rust-target-triple>` (e.g. `aarch64-unknown-linux-gnu` with a cross linker,
`x86_64-pc-windows-msvc` on a Windows runner, `aarch64-apple-darwin`/`x86_64-apple-darwin` on a
macOS runner), upload `natives/`, then a final job downloads all of them and runs `./gradlew build`.
`-Dmcrs.accel.nativeLibrary=/path/to/lib` overrides the bundled library (testing).

## Results

Full numbers, method and logs: section "Fabric mod (mcrs-accel)" in `docs/STATUS.md`
(scripts `run/fabric/gen.sh`, `campaign.sh`, `nofeat.sh`, `compat2.sh`).

* **Exactness, in process** (every chunk generated natively and by vanilla, compared): 18,980 /
  18,980 chunks identical — seeds 12345 and 987654321, overworld/nether/end; a vanilla-types
  worldgen datapack; Lithium + C2ME + FerriteCore + Fabric API; Terralith.
* **Exactness, region files**: with a datapack that removes all placed features (structures off),
  ON vs OFF worlds have 0 differing blocks/heightmaps/post-processing lists in 729 full chunks ×
  3 dimensions × 2 seeds (two vanilla runs are identical too). Full worlds differ only by
  vanilla's own decoration-order noise (same magnitude as two vanilla runs).
* **Speed** (Ryzen 7 5800H 8C/16T, shared machine, Chunky 2601 chunks, median of 3): plain Fabric
  77.6 → 86.7 chunks/s (+11.8 %), 68.8 → 52.7 CPU-ms per chunk (−23.5 %); with Lithium + C2ME +
  FerriteCore: parity (C2ME's own worldgen optimizations already cover this step).
* **Compatibility**: Lithium, C2ME (all modules), FerriteCore, Fabric API: accelerated, verified
  exact. Terralith needs Lithostitched, whose mixins (Beardifier, bandlands/material rules,
  multi-noise source) the native path does not model: terrain acceleration is disabled by
  default with a log line naming them; with `"trustedMods": ["lithostitched"]` Terralith terrain
  was verified identical (2 × 961 chunks) — trust it only after checking your own modpack.

## What remains

* Speed: native terrain is ~1.5× faster than vanilla per chunk on the same thread, which gives the
  numbers above; a bigger win needs SIMD/algorithmic work in `mc-worldgen` (aquifer search,
  surface-rule interpreter, noise interpolation) that keeps results bit-identical.
* Lighting (`mc-light`) as phase 2, then features; native libraries for the other platforms
  (CI); integrated-server testing; a NeoForge port.
