# mc-worldgen

Vanilla-exact world generation for Minecraft Java Edition **26.3** (data pack 121.0): biomes,
noise terrain (with aquifers), the material system (surface rules incl. ore veins), carvers and
features (`applyBiomeDecoration`: every placement modifier and every feature type in the vanilla
data except the two template-based ones) for every noise-based dimension. Output is bit-identical
to the official server for the same seed — see [Verification](#verification). Structures are
being added by the structure module (`src/structure`, see the seam below); lighting is not part
of this crate.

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
  merges noise + surface + carvers into one step; only structure terrain adaptation — the
  Beardifier, owned by the structure module — is missing). `generate` returns a chunk with status
  `Terrain`.
* Features: `decorate([&mut ProtoChunk; 9])` runs vanilla `applyBiomeDecoration` for the centre
  of a 3x3 neighbourhood of `Terrain` chunks (`WorldGenRegion` semantics, writes land in all
  nine). `decorate_area(&mut HashMap<(x, z), ProtoChunk>, (x0, z0, x1, z1), threads)` decorates a
  whole box with the deterministic parallel schedule described under [Scheduling](#scheduling).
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
| `generator` | `NoiseBasedChunkGenerator` / `ChunkGenerator.doCreateBiomes`, `applyBiomeDecoration` entry points |
| `carver` | `WorldCarver` / `CaveWorldCarver` / `NetherWorldCarver` / `CanyonWorldCarver`, `CarvingMask`, `applyCarvingMask` (17x17 sources, large-feature seeds, aquifer substance, grass/mycelium top material) |
| `region`, `hooks`, `bbox` | `WorldGenRegion` (3x3 access, write radius 1, block-entity placeholders, post-processing marks, scheduled ticks, region random), the structure seam traits, `BoundingBox` |
| `feature::{mod, sorter, placement}` | `FeatureSorter`, `ChunkGenerator.applyBiomeDecoration` (decoration / feature seeds, biome filter by `PlacedFeature` equality), every `PlacementModifier` |
| `feature::{predicate, provider, rule_test}` | `BlockPredicate`, `BlockStateProvider` (incl. noise providers, rule based), `RuleTest` |
| `feature::{kinds, other_kinds, f_*}`, `feature::tree`, `feature::f_sculk` | every configured feature type of the data pack (ores, disks, lakes, springs, patches, multiface, dripstone/sulfur speleothems, geodes, corals, icebergs, ice spikes, huge mushrooms/fungi, basalt columns, deltas, sculk patches, End spikes/islands/gateways/chorus, fallen trees, trees with all trunk/foliage/root placers and decorators) |
| `feature::{survive, shape, fire, blocks, block_classes}` | `BlockBehaviour.canSurvive`, `BlockState.updateShape` (dispatched over each block's Java class chain), `StructureTemplate.updateShapeAtEdge`, fire odds, block tags/shapes |
| `feature::jcoll` | `java.util.HashSet<BlockPos>` iteration order, including red-black tree bins |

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
* Features iterate `HashSet<BlockPos>` in many places (trees, vegetation patches, fallen logs,
  leaf distance buckets); `feature::jcoll::JavaPosSet` reproduces JDK 25 `HashMap` order exactly,
  including the red-black "tree bins" that form when 9 positions share a bucket in a 64+ table
  (root moved to the bin front, inserts linked after their tree parent, split/untreeify on
  resize, iterator removal without root move). Verified against `java.util.HashSet` output
  (`oracle/HashSetRef.java`, unit test `matches_java_hashset_reference`).
* Trees end with `updateLeaves` (hash-ordered distance buckets, a leaf can be re-assigned a larger
  distance like in vanilla) and `updateShapeAtEdge`, which calls `BlockState.updateShape` on both
  sides of every face of the tree's voxel shape in `DiscreteVoxelShape.forAllFaces` order; the
  ported behaviours schedule the same block/fluid ticks and consume the region random where
  vanilla does (`GrowingPlantBody`, live coral). Overrides that are not ported are logged once as
  `unimplemented: updateShape <Class>` and leave the state unchanged.
* During decoration no light is computed: blocks see sky light 15 in dimensions with sky light
  and 0 elsewhere, block light 0 (decides e.g. mushroom survival).
* Terrain marks the same post-processing positions as vanilla (aquifer fluids with
  `shouldScheduleFluidUpdate`, fluids placed by surface rules and carvers).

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

6. **Carvers** (`tests/chunk_diff.rs::terrain_with_carvers_matches_vanilla_exactly`): noise +
   surface + carvers + final heightmaps vs `oracle.sh campaign carvers` dumps (vanilla
   `generateCarvers` via reflection) and the terrain dumps of the real-server pipeline:
   **959/959 campaign chunks 100.00000 % exact** (83.4 M blocks, 1.30 M biomes, 1.47 M heightmap
   values; overworld, nether, end; seeds 12345, -4172144997902289642, 987654321). Together with
   the terrain dumps of both feature campaigns: overworld 1428, nether 233, end 294 chunks — all
   exact (174.9 M blocks).
7. **Features** (`tests/features_diff.rs`, `examples/features_diff.rs`): real-server pipeline
   (`oracle/WgPipeline.java`: a `DedicatedServer` with `generate-structures=false`, spawn search
   skipped, terrain dumped, then region ± 1 decorated one chunk at a time in z-then-x order —
   reproducible, unlike vanilla's scheduler) vs the Rust pipeline in the same order. Compared per
   chunk: block states, all six heightmaps, biomes, block entities (id, loot table + seed,
   spawner mob, bees with their hive ticks, gateway exit), entities (id, position, yaw),
   scheduled block and fluid ticks, post-processing marks. Measured on 1784 chunks (seed 12345:
   49 overworld regions covering every overworld biome incl. deep dark, pale garden, mangrove,
   sulfur caves, 5 nether biomes, 6 End regions incl. the main island; seed 987654321: 48 more
   regions): **1781 chunks fully exact** (overworld 1389/1392, nether 160/160, end 232/232);
   162.5 M blocks 99.99994 % (92 differ), heightmaps, biomes, block entities (518), entities,
   ticks and post-processing 100 % except 22 fluid ticks.
   All differences are in the 3 chunks touched by a vanilla **fossil**, which needs structure
   templates (see "Not implemented"); the test reports such chunks as known gaps and fails on
   anything else.

Reproduce (Java 25, `server.jar` and `reference/server-26.3.jar` required):

```sh
crates/mc-worldgen/oracle/oracle.sh campaign          # dumps every region of oracle/campaign.txt
crates/mc-worldgen/oracle/oracle.sh chunks minecraft:overworld 12345 -4 -4 3 3 run/worldgen/dumps/x surface
cargo run -p mc-worldgen --release --example diff -- --dim minecraft:overworld --seed 12345 \
    --mode surface --java run/worldgen/dumps/x       # modes: biomes | noise | surface | generate
cargo test -p mc-worldgen --release                   # includes all dumps that exist
# carvers / features (real server, ports via WG_PORT, outputs under run/worldgen-features):
WG_RUN=run/worldgen-features crates/mc-worldgen/oracle/oracle.sh campaign carvers
WG_RUN=run/worldgen-features crates/mc-worldgen/oracle/oracle.sh pipeline 12345 \
    $PWD/run/worldgen-features/dumps/pipeline $PWD/run/worldgen-features/specs/features_12345_rest.txt
cargo run -p mc-worldgen --release --example features_diff -- run/worldgen-features/dumps/pipeline/*
```

A pipeline spec lists `dimension x0 z0 x1 z1 name` per line; regions of one dimension must be at
least 5 chunks apart (their decoration margins would interact; `WgPipeline` rejects such specs).
`MCRS_WG_TRACE="x,y,z;..."` logs every decoration write to those positions with the placed
feature responsible (debug aid).

Dumps use the NBT layout of `tools/java-extractor/README.md` (status `mcrs:noise_surface`).
`run/worldgen/cargo.sh` builds the crate in a private mirror workspace if another agent's
half-written crate breaks the shared workspace.

## Structures ⇄ features seam

Agreed integration point between the structure agent (owns `src/structure/**`: structure sets,
starts, references, pieces, `StructureTemplate` + processors, `Beardifier` / terrain adaptation)
and the carvers & features agent (owns everything else: `generator.rs`, the stage pipeline,
`density/`, carvers, features, placement, `WorldGenRegion`). Vanilla reference:
`ChunkPyramid.GENERATION_PYRAMID`, `ChunkStatusTasks`, `ChunkGenerator.applyBiomeDecoration`.

The generator never depends on `crate::structure` directly; it calls the object-safe trait
`crate::hooks::StructureHooks` (defined by the features agent, implemented by the structure
module) that the server installs with `NoiseChunkGenerator::with_structure_hooks(Arc<dyn
StructureHooks>)`. **No hooks installed = vanilla `generate-structures=false`** (no starts, empty
Beardifier, `structureManager.shouldGenerateStructures() == false` in decoration). This is the
configuration all carver/feature differential tests run in until the structure module lands.

| Status (vanilla order) | Who | Call |
|---|---|---|
| `structure_starts` | structure | `StructureHooks::create_starts(chunk)` — vanilla `createStructures`; data kept by the structure module (per chunk, thread-safe). |
| `structure_references` | structure | `StructureHooks::create_references(chunk)` — vanilla `createReferences` (8-chunk radius). |
| `biomes` | features agent | `NoiseChunkGenerator::fill_biomes` |
| `terrain` | features agent | noise → surface → carvers. Noise asks `StructureHooks::beardifier(chunk_pos) -> Option<Arc<dyn ContextSampler>>`; the density engine's `minecraft:beardifier` node evaluates it (point + volume path, `crate::density::ContextSampler`); `None` = `Beardifier.EMPTY`. |
| `features` | features agent | `applyBiomeDecoration` (below). |

Decoration (vanilla `applyBiomeDecoration`): `random = WorldgenRandom(Xoroshiro)`,
`decoration_seed = random.set_decoration_seed(world_seed, minBlockX, minBlockZ)`; for every step
`s in 0..max(11, feature_steps)`: **first structures, then features of that step**. Structures:
for each `index` in `0..hooks.step_structure_count(s)` (vanilla `structuresByStep`: structure
registry order, grouped by `GenerationStep.Decoration` ordinal) the generator calls
`random.set_feature_seed(decoration_seed, index, s)` and then
`hooks.place_structure(s, index, &mut region, &mut random, writable_area)`, which must place every
start of that structure referenced by the centre chunk (`startsForStructure(sectionPos, structure)`
→ `start.placeInChunk(region, …, random, writable_area, centre)`). `writable_area` = centre chunk
x/z, `minY + 1 ..= maxY` (vanilla `getWritableArea`). Then features of step `s` (FeatureSorter
global indices, `set_feature_seed(decoration_seed, global_index, s)`).

`region` is `crate::region::WorldGenRegion` (vanilla `WorldGenRegion`, 3x3 chunks, write radius
1): `block(x,y,z)`, `set_block(x,y,z,state,flags)`, `height(Heightmap, x, z)`, `biome(x,y,z)`,
`ensure_can_write`, block-entity NBT and post-processing marks; writes outside the 3x3 are refused
like vanilla. Shared helpers the structure module may reuse instead of duplicating:
`crate::feature::rule_test::RuleTest` (vanilla `RuleTest`, needed by `RuleProcessor`),
`crate::bbox::BoundingBox`, `crate::random::WorldgenRandom`.

Templates: the `fossil` and `template` features need `StructureTemplate` + processors, which
belong to the structure module (`structure::template`). Requested (STATUS.md cross-team): an
additive hook `place_template_feature(region, feature_json, origin, random) -> bool`; until it
exists those two feature types log `unimplemented`, place nothing, and are counted in
`RegionStats::unimplemented_attempts`. Conversely the features side exports
`feature::shape::{update_shape, update_shape_at_edge}` (vanilla `BlockState.updateShape` over the
Java class chain, `StructureTemplate.updateShapeAtEdge`) and `feature::jcoll::JavaPosSet`
(`HashSet<BlockPos>` order) for reuse in template placement.

Wiring status: `generate_proto` calls `create_starts` / `create_references` for the chunk,
`fill_noise` installs `StructureHooks::beardifier(pos)` into the noise chunk's sampler context
(density node `minecraft:beardifier`), and decoration calls `place_structure` per step before the
features of that step.

### Structure side (appended by the structure agent)

- **Hooks implementation**: `structure::integration::StructureManager` implements
  `StructureHooks`. Install: `let sg = StructureGenerator::new(StructureRegistry::load(src)?,
  NoiseChunkGenerator::new(..)?)?; let ng = NoiseChunkGenerator::new(..)?.with_structure_hooks(
  Arc::new(StructureManager::new(sg)))`. The structure generator owns its own
  `NoiseChunkGenerator` (base heights, biome checks), separate from the one the hooks are installed
  in (an `Arc` cycle otherwise). Starts and references are memoized per chunk inside the manager
  (`starts_at`, `references_at`; vanilla keeps them in the chunk); `chunk_structures_nbt(pos)`
  returns vanilla's chunk `structures` compound (`starts` + `References`) for storage,
  `load_chunk_structures(pos, &compound)` restores it after a restart (`nbt::start_from_nbt`;
  monuments regenerate their rooms like vanilla), `forget(pos)` drops a saved chunk's data.
- **Shared-file edits** (minimal, all for the beardifier hook): `src/lib.rs` (`pub mod structure`),
  `Cargo.toml` (`mc-nbt`, `flate2`), `src/density/context.rs` (`SamplerContext.beardifier:
  Option<Arc<dyn ContextSampler>>`; `ContextSampler` is a re-export of `crate::hooks::ContextSampler`
  so hook results plug in directly), `src/density/mod.rs` (re-export), `src/density/sampler.rs`
  (`ContextBound(Beardifier)` evaluates the sampler on the point and volume paths, fallback
  otherwise).
- **Region adapter**: `structure::integration::RegionLevel` implements the structure module's
  `StructureLevel` over `WorldGenRegion`. Block entities are edited as NBT and written back after a
  start is placed: `LootTable`, `LootTableSeed`, `SpawnData.entity.id` map to `proto::BlockEntity`
  fields; every other template key (signs, banners, vault/trial-spawner config, pot sherds, …) goes
  to `BlockEntity.extra` as `(key, mc_nbt::to_snbt(value))` — chunk serialization must parse those
  back with `mc_nbt::parse_snbt`. Entities become `GenEntity` (id, `Pos`, other keys as SNBT in
  `extra`). `FeaturePoolElement`s place the named placed feature through `feature::PlacedFeature`.
- **Shape updates** (templates without a known shape): `structure::shape` implements
  `updateShape` for `StairBlock`, `FenceBlock`, `IronBarsBlock` (bars + panes), `WallBlock` and
  `ChestBlock`; every other class is delegated to `feature::shape::update_shape`.
- Requested template placement for the `fossil`/`template` features is not provided yet
  (STATUS.md cross-team requests).

## Structures

`src/structure/` (vanilla `net.minecraft.world.level.levelgen.structure.**`):

| File | Vanilla |
|---|---|
| `mod.rs`, `data.rs`, `climate.rs` | `Structure`, `StructureSet`, placements, `GenerationContext`, `StructureCheck`-free biome checks with one cached climate context per chunk |
| `placement.rs` | `RandomSpreadStructurePlacement` (salt, spacing, separation, linear/triangular spread, frequency reductions, exclusion zones, locate offset), `ConcentricRingsStructurePlacement` (biome-directed rings on a background thread), `DimensionOriginStructurePlacement` |
| `start.rs` | `createStructures` (weighted set selection), `createReferences`, references in `LongOpenHashSet` order |
| `jigsaw.rs` | `JigsawPlacement` (pools, aliases, priorities, max distance, dimension padding, liquid settings), all pool element types |
| `template.rs`, `processor.rs`, `place.rs` | `StructureTemplate` (palettes, `placeInWorld` incl. waterlogging, block entities with loot seeds, entities, `updateShapeAtEdge`, data markers, jigsaw `final_state`), every 26.3 processor and rule test |
| `structures/*.rs` | every hand-written structure: stronghold, fortress, monument, mansion, mineshafts, desert/jungle temples, swamp hut, igloo, shipwrecks, ocean ruins, ruined portals, buried treasure, end city, nether fossils (dried ghast) — layouts, NBT and `postProcess` |
| `beardifier.rs` | `Beardifier` (rigid pieces, junctions, kernel, bury/beard/encapsulate) |
| `nbt.rs` | `StructureStart.createTag` and every piece's save data |
| `locate.rs` | `findNearestMapStructure` (`/locate structure`) |
| `integration.rs`, `shape.rs` | hooks + region adapter (above) |

Verification (all against the official 26.3 jar; oracles in `oracle/`, regression tests fail when
their reference dumps are missing, skip only without Mojang data):

| What | How | Result |
|---|---|---|
| Starts (every piece: type, box, orientation, gen depth, all NBT fields) | `struct_oracle.sh campaign` (vanilla `createStructures`), `tests/structure_starts.rs` | 3 seeds × 3 dimensions × 256×256 chunks: **7,110 / 7,110 starts, 191,057 / 191,057 pieces exact**; 384 stronghold ring positions exact; every vanilla start survives load → save unchanged |
| Terrain next to structures (Beardifier) | `struct_oracle.sh terrain_campaign` (vanilla `Beardifier.forStructuresInChunk` + noise + surface), `tests/structure_terrain.rs` | 7 regions (villages, ancient city, trial chambers, trail ruins, outpost, camp): **578 chunks, 56.8 M blocks, 100 % exact** |
| Placed structures, end to end through `decorate` | `struct_place.py` (real server, structures-only data pack, frozen ticks), `tests/structure_place.rs` | 28 structures, 2 seeds, 3 dimensions: **48,267,264 blocks, 190 differ (99.99961 %)**; block entities incl. loot table + seed **554 / 558**. 714 more differences are vanilla's FULL-status post-processing (shape updates and fluid ticks at post-processing marks, bubble columns), not part of the features step, and are counted separately |
| `/locate structure` | `struct_locate.py` (real server), `tests/structure_locate.rs` | **100 / 100** answers equal (30 overworld structures from 3 origins, nether, end) |
| Block-state rotate/mirror + shape predicates | `struct_oracle.sh blocks`, `tests/structure_blocks.rs` | all 35,723 states exact |

Remaining placement differences: 179 blocks + 4 sculk sensors of one ancient city come from the
`sculk_patch` placed feature of a feature pool element (features stage implementation or
neighbour order); 10 blocks in one mineshaft corridor that crosses a stronghold (random-sequence
divergence, not yet explained); 1 hay block where a desert village street overlaps a desert pyramid
(decoration order dependent in vanilla).

Performance (shared 16-core box): starts for 256×256 overworld chunks 11.5 s on one thread (vanilla
oracle 14.3 s), 5 s on 8 threads; nether 1.3 s (vanilla 3.1 s). Beardifier construction 0.02–0.03
ms/chunk. Placement (all structure steps of a chunk) ≈ 1.2 ms/chunk in the end-to-end harness.

## Scheduling

* `terrain` (noise + surface + carvers) of a chunk depends only on the chunk itself (and its
  own biome lookups), so chunks are generated fully in parallel.
* `features` of chunk C reads and writes the 3x3 neighbourhood of C, which must be at `terrain`
  or later (vanilla `ChunkPyramid`: FEATURES needs TERRAIN at radius 1, block-state write
  radius 1). Two decorations whose neighbourhoods overlap (Chebyshev distance <= 2) must not
  run concurrently, and their **order changes the result** (vanilla itself is not deterministic
  here: two official runs of one seed agree on only ~99.8 % of blocks).
* mcrs's deterministic order is **z-then-x**: chunk (x, z) is decorated after every chunk
  (x', z') with z' < z, or z' == z and x' < x, that it conflicts with. `decorate_area` executes
  this order in parallel waves `t = 3z + x` (chunks of one wave are >= 3 apart; every conflicting
  predecessor is in an earlier wave), and its output is verified identical to the sequential
  order (`examples/features_bench.rs` hashes blocks, ticks, post-processing and block entities
  of both runs). A server that generates on demand must apply the same rule to the chunks it
  decorates: never decorate a chunk while an overlapping one is in progress, and prefer the
  z-then-x order when several are ready.

## Performance

`cargo run -p mc-worldgen --release --example bench -- minecraft:overworld 256 <threads>`
(full `generate`: neighbour biomes + noise + surface), 16-core shared machine:

| | 1 thread | 8 threads |
|---|---|---|
| overworld | 98 chunks/s | 555 chunks/s |

Full generation to `features` status (terrain + carvers + decoration),
`cargo run -p mc-worldgen --release --example features_bench -- --size 24 --threads 8` on the
same machine (shared with other jobs, load ~14 on 16 cores during the run):

| | terrain (8 threads) | decoration 1 thread | decoration 8 threads | end-to-end, 8 threads |
|---|---|---|---|---|
| overworld (576 chunks) | 313 chunks/s | 240 chunks/s | 407 chunks/s | **161 chunks/s** |
| nether (256) | 689 chunks/s | 1018 chunks/s | 4263 chunks/s | 483 chunks/s |
| end (256) | 3073 chunks/s | 2243 chunks/s | 13867 chunks/s | 2066 chunks/s |

For comparison, the vanilla server in the pipeline oracle spent 20–35 ms per overworld chunk on
decoration (4.2 ms in mcrs single-threaded). Decoration parallelism is limited by the wave
structure (about a third of a row per wave).

Per overworld chunk: noise 7.7 ms (final density volume 4.5 ms, aquifer 1.5 ms), surface
4.8 ms, biomes 0.36 ms. Vanilla in the same single-threaded oracle (JIT warm): noise 8.4 ms,
noise+surface 17.4 ms. `examples/profile_stages.rs` and `examples/profile_noise.rs` break this
down. The compiled graph is an enum arena with pooled buffers (no per-sample allocation).

## Not implemented

* Feature types `minecraft:fossil` and `minecraft:template` (desert well, sulfur spring, fossils):
  they need `StructureTemplate` loading/placement with processors, owned by the structure module.
  They log `unimplemented` and place nothing; decoration counts such placements
  (`RegionStats::unimplemented_attempts`). In the campaign this affects 3 of 1784 chunks.
* `minecraft:bonus_chest` (only used by the spawn bonus chest, not by biome decoration).
* `BlockState.updateShape` overrides of blocks that never touch trees in natural generation
  without structures (signs, rails, stairs, walls, fences, doors, ...): logged once if reached.
* `HugeFungusFeature` with `planted = true` (bone meal growth; `destroyBlock` drops) is logged.
* Equal-hash tie-breaks inside Java tree bins use `System.identityHashCode` in vanilla (not
  reproducible); counted in `JavaPosSet::tie_breaks`, none observed.
* Transcendental `Math.sin/cos/pow/log` in a few features (fancy oak branches, icebergs,
  dripstone heights) use Rust's libm; Java may differ by an ulp (no mismatch observed).
* Structures (the beardifier hook is wired as `ContextBound(Beardifier)` with vanilla's empty
  fallback until the structure module provides it), old-chunk blending (`Blender` is always empty — correct for new
worlds), `BelowZeroRetrogen`, the `checkerboard` biome source, spawn-point search
(`NoiseSpawnFinder`), the `pow`/`log` functions are implemented but use Rust's libm where Java
may differ by an ulp before narrowing to float (unused by vanilla data).
