# mc-worldgen

Vanilla-exact world generation for Minecraft Java Edition **26.3** (data pack 121.0): biomes,
noise terrain (with aquifers) and the material system (surface rules incl. ore veins) for every
noise-based dimension. Output is bit-identical to the official server for the same seed — see
[Verification](#verification). Carvers, features, structures and lighting are not part of this
crate yet.

## Public API

```rust
use mc_registry::DirSource;
use mc_worldgen::{ChunkGenerator, NoiseChunkGenerator};

let src = DirSource::new("reference/generated");          // any mc_registry::ResourceSource
let gen = NoiseChunkGenerator::new(&src, "minecraft:overworld", seed, |biome| registry_id(biome))?;
let chunk = gen.generate(mc_world::ChunkPos::new(0, 0));   // biomes + noise + surface
```

* `NoiseChunkGenerator::new(source, dimension, seed, biome_ids)` reads the `minecraft:normal`
  world preset (`with_preset` for others), the dimension type, noise settings, density
  functions, noises, material rules/conditions, biome climate settings and block tags through
  `ResourceSource`, so data packs that override worldgen JSON are honoured. `biome_ids` maps a
  biome resource name to the id written into chunks (the synchronized registry id).
* The generator is `Send + Sync`; per-chunk state is local, so call `generate` from many threads.
* `implemented_stages()` = `[Empty, Biomes]`; `partial_stages()` reports `Terrain` (vanilla 26.3
  merges noise + surface + carvers into one step; carvers and structure terrain adaptation are
  missing). `generate` returns a chunk with status `Terrain`.
* Stage-level API (what the differential tests use): `new_proto`, `fill_biomes`, `chunk_biomes`
  (memoized), `fill_noise` → `NoiseChunk`, `build_surface(chunk, noise_chunk, region)`,
  `generate_proto`, `ProtoChunk::to_chunk`.
* Debug/inspection: `sample_router(field, x, y, z)`, `sample_density(source, name, x, y, z)`
  (any registry density function, uncached), `biome_at_quart(qx, qy, qz)` (uncached resolver),
  `base_height(x, z, Hm)` (= vanilla `getBaseHeight`), `climate::ParameterList`, the noise and
  random types (`random`, `noise`) and `state::NoiseState` (compiled router).

## Architecture

26.3 replaced the classic density-function evaluator with a new engine (float noise, a
rewrite/compile step, volume sampling with buffers, per-task cache cells). This crate ports that
engine verbatim:

| Module | Vanilla source |
|---|---|
| `random`, `hash` | `LegacyRandomSource`, `XoroshiroRandomSource`/`Xoroshiro128PlusPlus`, positional factories, `RandomSupport` (MD5 `seedFromHashOf`), SHA-256 for `BiomeManager.obfuscateSeed` |
| `mth`, `interval`, `volume` | `Mth`, Java `Math` semantics (`min/max` NaN/±0, `round`, `floorDiv`, `DoubleStream.sum` Kahan), `Interval`, `DensityVolume` |
| `noise` | `PerlinNoise`, `SmearedPerlinNoise`, `SimplexNoise`, `NoiseStack`, `NormalNoise` (incl. legacy nether init), `BlendedNoise` fbm |
| `density::parse` | `DensityFunction.CODEC` and every function codec, `NormalNoise.Parameters` |
| `density::compile` | `DensityFunctionCompiler` (reference inlining, cache dedupe by input equality, `SliceUniformAxes`), every `compileSampler`, `range()`, `domainAxes()` |
| `density::sampler` | every `DensitySampler` (`sampleValue` **and** `sampleVolume`), as an arena of enum nodes |
| `density::context` | `SamplerContext` cache cells + buffer pool |
| `settings`, `state` | `NoiseGeneratorSettings`, world preset/dimension lookup, `RandomState` |
| `climate`, `biome` | `Climate` (R-tree with per-thread last result), `MultiNoiseBiomeSource` (incl. `OverworldBiomeBuilder` and nether presets), `TheEndBiomeSource`, `FixedBiomeSource`, `Biome` temperature |
| `aquifer`, `terrain`, `proto` | `Aquifer.NoiseBasedAquifer`, `NoiseChunk`, `doFill`, `getBaseHeight`, `Heightmap.update`, `ProtoChunk.setBlockState` |
| `material` | `MaterialRules`, all rules/conditions, `MaterialRuleContext`, `MaterialSystem.buildSurface` (eroded badlands, frozen ocean icebergs, clay bands), `BiomeManager` zoom |
| `generator` | `NoiseBasedChunkGenerator` / `ChunkGenerator.doCreateBiomes` |

Exactness notes (each verified against vanilla, see below):

* Point and volume sampling are **not** always bit-identical in vanilla (e.g. noise frequency is
  associated differently; `InterpolatedFunction` interpolates incrementally in the volume path
  but with `lerp3` per point). Cache cells may answer point queries from a volume buffer, so the
  engine reproduces vanilla's exact call sequence, evaluation order and short-circuits.
* `NormalNoise` uses `DoubleStream.sum()` (compensated summation) — naive summation is 1 ulp off.
* The biome R-tree search is seeded with the previous result of the same thread (vanilla
  `ThreadLocal`), which decides exact ties; the per-chunk search order matches vanilla.
* Surface building updates the worldgen heightmaps live and reads neighbour chunks' stored
  biomes (computed with the volume path), exactly like vanilla's `WorldGenRegion`.
* JADX mis-decompiles some pattern matching and loops in 26.3; the port was cross-checked against
  bytecode (`javap`) and a Vineflower decompilation where it mattered.

## Verification

1. **Java test vectors** (`tests/java_vectors.rs`, data from `oracle/oracle.sh vectors`): RNG
   sequences, MD5/SHA seeds, positional randoms, Perlin/Smeared/Simplex/NormalNoise point and
   volume samples, legacy nether noise — bit-for-bit.
2. **Density functions** (`tests/density_diff.rs`, `oracle.sh density <dim> 12345 ...`): every
   router and aquifer function in all three dimensions, uncached, at 8 points and 4 volumes
   (incl. stepped volumes) — bit-for-bit.
3. **Biome parameter lists** (`tests/climate.rs`, data from `oracle.sh paramlist >
   run/worldgen/paramlist.txt`): overworld (7594 entries) and nether presets equal vanilla entry
   by entry; R-tree agrees with brute force.
4. **`getBaseHeight`** (`tests/api.rs`): 900 random columns, both WG heightmaps — exact.
5. **Chunks** (`tests/chunk_diff.rs`, `examples/diff.rs`): block states, biomes and
   `WORLD_SURFACE_WG`/`OCEAN_FLOOR_WG` heightmaps after noise (+ surface) vs dumps from the
   oracle, which runs vanilla `doCreateBiomes`, `doFill` and `buildSurface` via reflection on
   `ProtoChunk`s in one thread (no carvers/structures; `Beardifier.EMPTY`, empty blender).
   Measured: **1215 chunks noise+surface, 100.00000 % exact** (overworld 692 chunks / 68.0 M
   blocks, nether 217, end 306; seeds 12345, -4172144997902289642, 987654321; regions at the
   origin, at eroded badlands, frozen/deep frozen oceans, ice spikes, mangroves, peaks, wooded
   badlands, outer End islands and far coordinates up to x=-320 000) plus 64 noise-only chunks.
   The public `generate()` path (with the biome cache) is exact on the 959 campaign chunks.

Reproduce (Java 25, `server.jar` and `reference/server-26.3.jar` required):

```sh
crates/mc-worldgen/oracle/oracle.sh campaign          # dumps every region of oracle/campaign.txt
crates/mc-worldgen/oracle/oracle.sh chunks minecraft:overworld 12345 -4 -4 3 3 run/worldgen/dumps/x surface
cargo run -p mc-worldgen --release --example diff -- --dim minecraft:overworld --seed 12345 \
    --mode surface --java run/worldgen/dumps/x       # modes: biomes | noise | surface | generate
cargo test -p mc-worldgen --release                   # includes all dumps that exist
```

Dumps use the NBT layout of `tools/java-extractor/README.md` (status `mcrs:noise_surface`).
`run/worldgen/cargo.sh` builds the crate in a private mirror workspace if another agent's
half-written crate breaks the shared workspace.

## Performance

`cargo run -p mc-worldgen --release --example bench -- minecraft:overworld 256 <threads>`
(full `generate`: neighbour biomes + noise + surface), 16-core shared machine:

| | 1 thread | 8 threads |
|---|---|---|
| overworld | 98 chunks/s | 555 chunks/s |

Per overworld chunk: noise 7.7 ms (final density volume 4.5 ms, aquifer 1.5 ms), surface
4.8 ms, biomes 0.36 ms. Vanilla in the same single-threaded oracle (JIT warm): noise 8.4 ms,
noise+surface 17.4 ms. `examples/profile_stages.rs` and `examples/profile_noise.rs` break this
down. The compiled graph is an enum arena with pooled buffers (no per-sample allocation).

## Not implemented

Carvers, features, structures (the beardifier hook is wired as `ContextBound(Beardifier)` with
vanilla's empty fallback), old-chunk blending (`Blender` is always empty — correct for new
worlds), `BelowZeroRetrogen`, the `checkerboard` biome source, spawn-point search
(`NoiseSpawnFinder`), the `pow`/`log` functions are implemented but use Rust's libm where Java
may differ by an ulp before narrowing to float (unused by vanilla data).
