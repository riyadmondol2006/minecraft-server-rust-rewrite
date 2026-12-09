# mc-worldgen

Vanilla-exact world generation for Minecraft Java Edition **26.3** (data pack 121.0): biomes,
noise terrain (with aquifers), the material system (surface rules incl. ore veins), carvers,
structures (starts, references, Beardifier, placement) and features (`applyBiomeDecoration`: every
placement modifier and every feature type of the vanilla data, incl. the template-based `fossil`
and `template` and the spawn `bonus_chest`) for every noise-based dimension; the world spawn
search, exploration-map locate with reference recording, and flat worlds (terrain). Output is
bit-identical to the official server for the same seed under a fixed decoration order — see
[Verification](#verification). Lighting is not part of this crate (`mc-light`).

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
* `implemented_stages()` = `[Empty, Biomes, Terrain]` (vanilla 26.3 merges noise + surface +
  carvers into `terrain`; the Beardifier comes from the installed structure hooks);
  `partial_stages()` reports `StructureStarts` (needs the hooks) and `Features` (done by
  `decorate`, which needs neighbours). `generate` returns a chunk with status `Terrain`.
* Features: `decorate([&mut ProtoChunk; 9])` runs vanilla `applyBiomeDecoration` for the centre
  of a 3x3 neighbourhood of `Terrain` chunks (`WorldGenRegion` semantics, writes land in all
  nine). `decorate_area(&mut HashMap<(x, z), ProtoChunk>, (x0, z0, x1, z1), threads)` decorates a
  whole box with the deterministic parallel schedule described under [Scheduling](#scheduling).
* Structures: install `structure::integration::StructureManager` with `with_structure_hooks`
  (see the seam below). `structure::locate::find_nearest_map_structure_with(manager, structures,
  pos, radius, create_reference)` = vanilla `findNearestMapStructure`: `false` for `/locate`, eyes
  of ender (`#minecraft:eye_of_ender_located`, radius 100) and dolphins; `true` for exploration
  maps (`skipKnownStructures`): referenced starts are skipped and the answer's start gets a
  reference (persisted as `references` by `chunk_structures_nbt`). `StructureGenerator::
  structure_set("#tag" | "id")` resolves a holder set in tag order.
* World spawn (`spawn`): `NoiseChunkGenerator::spawn_origin()` = `getOrigin` (`NoiseSpawnFinder`
  climate search over the noise settings' `spawn_target`); `initial_spawn(threads)` = vanilla
  `setInitialSpawn` (11x11 chunk spiral of `getSpawnPosInChunk` over FULL chunks it generates —
  terrain, structures when hooks are installed, features in z-then-x order). For the server's own
  chunks: `spawn::initial_spawn(origin, &mut impl SpawnLevel)`, `spawn::level_respawn_pos`
  (`getLevelRespawnPos`) and `spawn::PlayerSpawnCandidates` (the per-player `PlayerSpawnFinder`
  candidate order; the player-collision check is the server's).
* Bonus chest: `feature::f_bonus::place_bonus_chest(&mut impl BonusChestLevel, random, spawn)` =
  vanilla `BonusChestFeature.place` (vanilla calls it with the level's unseeded random at the
  world spawn; `WorldGenRegion` implements the trait, the server implements it for FULL chunks).
* Flat worlds (`flat`): `FlatSettings::parse(generator-settings json)` / `FlatSettings::preset(src,
  name)` → `generator(min_y, height, biome_ids)` → `FlatGenerator` (`ChunkGenerator`, FULL chunks
  with vanilla heightmap predicates); `flat::install_heightmap_tags(src)` makes data-pack tags
  effective; `FlatSettings::unimplemented()` lists what vanilla would do beyond terrain.
* `NoiseChunkGenerator::from_dimension(source, dimension, &DimensionDef, seed, biome_ids,
  load_features)` builds a generator from an already resolved level stem (used by `mc-jni` with
  the live Java server's exported registries); `load_features = false` skips placed features
  (terrain stages only). Biome sources also accept the non-vanilla type
  `mcrs:multi_noise_quantized` (`biomes: [{biome, parameters: [13 quantized longs]}]`), a lossless
  form of a runtime `Climate.ParameterList`.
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
| `feature::{survive, shape, fire, blocks, block_classes}` | `BlockBehaviour.canSurvive`, `BlockState.updateShape` (dispatched over each block's Java class chain; the single entry point for features, trees and templates), `StructureTemplate.updateShapeAtEdge`, fire odds, block tags/shapes |
| `feature::{f_template, f_bonus}` | `FossilFeature`, `TemplateFeature` (via `structure::place::place_in_world`), `BonusChestFeature` |
| `spawn` | `NoiseSpawnFinder`, `MinecraftServer.setInitialSpawn`, `PlayerSpawnFinder` |
| `flat` | `FlatLevelSource` terrain, `FlatLevelGeneratorSettings` |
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
   regions) plus 96 chunks of 6 regions with `minecraft:template` features (a desert well, sulfur
   springs; `oracle/templates_12345.txt`): **1880 / 1880 chunks fully exact** — 172.0 M blocks,
   heightmaps, biomes, 518 block entities, 391,512 entities + ticks + post-processing marks; 10
   fossil/template placements (3 fossils, desert well + 2 suspicious-sand overlays, 4 springs).
   The harness computes chunk biomes on one thread before the parallel terrain pass: the biome
   R-tree breaks exact ties with the calling thread's previous result (vanilla `ThreadLocal`), so
   racing workers made one tie timing-dependent.
8. **Features + structures** (`tests/features_structures_diff.rs`): the same pipeline with
   `generate-structures=true` (`oracle/structures_<seed>.txt`), 31 regions in both seeds with
   ancient cities, strongholds crossed by mineshafts, trial chambers, plains/snowy/savanna/desert
   villages (one next to a desert pyramid), monuments, a mansion, outpost, igloo, temples, swamp
   hut, ruins, shipwreck, buried treasure, camp, bastions, fortresses, a nether fossil and end
   cities: **1229 / 1229 chunks fully exact** (114.6 M blocks, 1,738 block entities incl. loot
   seeds, 326,219 entities + ticks + post-processing marks), plus the spawn chunks of 3 seeds
   (see 9). The three residuals of the structures-only comparison (an ancient city sculk patch,
   a mineshaft corridor crossing a stronghold, a hay block where a desert village street meets a
   desert pyramid) are all exact here: they come from the decoration order of that real-server
   world (`struct_place.py` runs vanilla's scheduler), not from the port. Structure entities get
   vanilla's placement rotation (`Entity.load` `% 360`, `rotate + (mirror - yRot)`, hanging
   entities' directions); end city sentry shulkers keep no yaw (vanilla draws it from an
   unseeded per-entity random), so the harness ignores shulker yaw.
9. **World spawn** (`tests/spawn.rs`, `oracle/spawn_oracle.py` → `tests/data/vanilla_spawns.txt`):
   the spawn in the official server's level.dat for 24 seeds (default world, structures on):
   **24 / 24 spawn columns (x, z) exact, 21 / 24 fully exact**. The other 3 differ only in y at
   the first column vanilla tries (a chunk corner, set by the decoration order of the four
   surrounding chunks): seed 65536 itself gave y = 69 and y = 65 in two official runs, and for
   all three the spawn chunk generated by the official server in the fixed order
   (`run/worldgen-finish/dumps/spawn_check_*`) is block-identical to mcrs's (checked in 8).
10. **Bonus chest** (`tests/bonus_chest.rs`): `BonusChestFeature` on the official `ServerLevel`
    with `RandomSource.create(seed)` at the centre of 5 regions (`oracle/bonus_12345.txt`,
    FULL chunks like `setInitialSpawn`): chest, torches, loot table and loot seed **5 / 5 exact**.
11. **Exploration-map locate** (`tests/structure_locate_maps.rs`, `oracle/locate_maps_12345.txt`):
    47 consecutive `ServerLevel.findNearestMapStructure` answers (43 with `createReference`, so
    each repeat must skip the previously referenced start; monuments, mansions, trial chambers,
    buried treasure, jungle pyramids, swamp huts, villages, warm ruins, ancient cities,
    mineshafts, stronghold rings, fortresses, end cities): **47 / 47 exact**.
12. **`BlockState.updateShape`** (`tests/update_shape.rs`, `oracle/updateshape_void.txt`): 32,512
    random trials on the official `ServerLevel` in a void world (85 % with blocks whose class
    overrides `updateShape`; neighbours from a palette, the block's own states and random
    states), result state + scheduled block/water/lava tick: **32,047 exact, 465 differ only in
    the explicitly unported classes** (see Not implemented), 0 elsewhere.
13. **Flat worlds** (`tests/flat.rs`, `oracle/flat_oracle.py`): every vanilla flat preset's
    layers + biome on the official server (features/lakes/structures off): **9 presets × 144
    FULL chunks = 1296 chunks, blocks and 1,327,104 heightmap values exact** (incl. the water,
    snow and void presets); the data-less heightmap predicates equal the 26.3 tags for every
    block state.

Oracle dumps the tests read (gitignored; regenerate with the commands below): `run/worldgen/`,
`run/worldgen-features/dumps/` (items 5–7), `run/worldgen-structures/` (Structures),
`run/worldgen-finish/dumps/{pipeline_templates,pipeline_structures_12345,pipeline_structures_987654321,spawn_check_*,bonus_12345,locate_maps_12345,updateshape}`
and `run/worldgen-finish/flat/<preset>/` (items 7–13; feature chunk files are gzip-compressed,
terrain copies removed).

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
# items 7-12 (WG_RUN=run/worldgen-finish; spec suffixes: `structures`, `void`)
O=crates/mc-worldgen/oracle; D=$PWD/run/worldgen-finish/dumps; export WG_RUN=$PWD/run/worldgen-finish
$O/oracle.sh pipeline 12345 $D/pipeline_templates $PWD/$O/templates_12345.txt
$O/oracle.sh pipeline 12345 $D/pipeline_structures_12345 $PWD/$O/structures_12345.txt structures
$O/oracle.sh pipeline 987654321 $D/pipeline_structures_987654321 $PWD/$O/structures_987654321.txt structures
$O/oracle.sh pipeline 12345 $D/bonus_12345 $PWD/$O/bonus_12345.txt structures
$O/oracle.sh pipeline 12345 $D/locate_maps_12345 $PWD/$O/locate_maps_12345.txt structures
$O/oracle.sh pipeline 12345 $D/updateshape $PWD/$O/updateshape_void.txt void
python3 -I $O/spawn_oracle.py crates/mc-worldgen/tests/data/vanilla_spawns.txt 12345 987654321 ...
python3 -I $O/flat_oracle.py              # -> run/worldgen-finish/flat/<preset>/
# spawn chunks of the order-dependent seeds: one-chunk regions "minecraft:overworld X Z X Z spawn_<seed>"
#   at the spawn chunk -> $D/spawn_check_<seed> (structures)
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
Beardifier, `structureManager.shouldGenerateStructures() == false` in decoration); the
features-only differential tests run in this configuration, `features_structures_diff` with the
hooks installed.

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

Templates: the `fossil` and `template` features (`feature::f_template`) load their templates
and processor lists at parse time and place them with `structure::place::place_in_world` through
`structure::integration::RegionLevel::for_features` (the region adapter without a structure
manager). `PlaceSettings::explicit_random` models vanilla `setRandom(random)`: palette choice and
`block_rot` draw from the feature's own random (`template::SettingsRng`). Shape updates for every
caller go through `feature::shape::update_shape`, which tries `structure::shape` (stairs, fences,
bars/panes, walls, chests) first and then the class-chain dispatch.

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
  `ChestBlock`; `feature::shape::update_shape` is the single entry point and dispatches to it.
- Template placement for the `fossil`/`template` features: done (`feature::f_template`).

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

Remaining differences of the structures-only comparison (179 blocks + 4 sculk sensors of one
ancient city's `sculk_patch` feature pool element, 10 blocks in a mineshaft corridor crossing a
stronghold, 1 hay block where a desert village street overlaps a desert pyramid) are decoration
order effects of that real-server world (vanilla's scheduler decides which neighbouring chunk is
decorated first): the same three areas are exact in the fixed-order features + structures
pipeline comparison (Verification 8). `tests/structure_place.rs` keeps them as budgets.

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
* mcrs's deterministic order is **z-then-x**. `decorate_area` runs it in parallel waves: a
  chunk's wave is one more than the largest wave of its z-then-x predecessors it depends on —
  those within Chebyshev distance 2 (shared neighbourhood; this alone gives the waves `3z + x`)
  and, with structures, those placing a common structure piece (`StructureHooks::
  referenced_starts`): pieces keep state across chunks (scattered-feature and shipwreck height
  adjustment, buried-treasure position, placed-spawner flags), so their placement order matters
  like vanilla's. Chunks of one wave are independent; the output is verified identical to the
  sequential order with and without structures (`examples/features_bench.rs` hashes blocks,
  ticks, post-processing and block entities of both runs). A server that generates on demand
  must apply the same rules: never decorate two dependent chunks at the same time, prefer the
  z-then-x order, and decorate every chunk once per structure manager (placement mutates starts).

## Performance

`cargo run -p mc-worldgen --release --example bench -- minecraft:overworld 256 <threads>`
(full `generate`: neighbour biomes + noise + surface), 16-core shared machine:

| | 1 thread | 8 threads |
|---|---|---|
| overworld | 98 chunks/s | 555 chunks/s |

Full generation to `features` status (terrain + carvers + structures + decoration),
`cargo run -p mc-worldgen --release --example features_bench -- --dim <dim> --size 48 --threads 8
[--structures]`, 2304 chunks, shared 16-core box (load ≈ 10 from other jobs during the run):

| 8 threads | terrain (incl. starts, references, Beardifier) | decoration 1 thread | decoration 8 threads | end-to-end |
|---|---|---|---|---|
| overworld + structures | 322 chunks/s | 282 chunks/s | 840 chunks/s | **219.5 chunks/s** |
| overworld, no structures | 389 chunks/s | 276 chunks/s | 947 chunks/s | 259.9 chunks/s |
| nether + structures | 1386 chunks/s | 1390 chunks/s | 2705 chunks/s | **867.7 chunks/s** |
| nether, no structures | 1646 chunks/s | 1851 chunks/s | 6288 chunks/s | 1222 chunks/s |
| End (main island area) + structures | 6831 chunks/s | 15603 chunks/s | 49957 chunks/s | **5590 chunks/s** |
| End, no structures | 8913 chunks/s | 18736 chunks/s | 50956 chunks/s | 7074 chunks/s |

(The End box around the origin has no end cities; outer-island regions are slower.)

For comparison, the vanilla server in the pipeline oracle spent 20–35 ms per overworld chunk on
decoration without structures and 10–25 ms with structures (≈ 3.5 ms in mcrs single-threaded). Decoration parallelism is limited by the wave
structure (about a third of a row per wave).

Per overworld chunk: noise 7.7 ms (final density volume 4.5 ms, aquifer 1.5 ms), surface
4.8 ms, biomes 0.36 ms. Vanilla in the same single-threaded oracle (JIT warm): noise 8.4 ms,
noise+surface 17.4 ms. `examples/profile_stages.rs` and `examples/profile_noise.rs` break this
down. The compiled graph is an enum arena with pooled buffers (no per-sample allocation).

Terrain step after the `mcrs-accel` phase-3 work (`noise + surface + carvers` per chunk, seed 12345,
256 overworld chunks around the origin, `cargo run --release -p mc-jni --example bench_terrain --
minecraft:overworld 12345 8 <threads>`, shared 8C/16T machine): 7.6 → **5.1 ms** single-threaded
(noise 4.4 → 2.7, surface 2.9 → 2.1), 16.3 → **11.3 ms** per chunk per thread at 16 threads (1,395
chunks/s). Changes, each bit-identical by construction and checked by the oracle tests plus a
dedicated equivalence test:

* `PerlinNoise` / `SmearedPerlinNoise` `add_to_volume`: the row terms (`floor`, fraction,
  smoothstep, smeared fudge) depend only on the row, so they are computed once per call instead of
  per point; corners are set up once per run of rows in the same lattice cell, and the per-point
  arithmetic is a branch-free loop over the run that the compiler vectorizes (same IEEE
  operations per lane, no FMA). Unit test `noise::volume_tests` compares against vanilla's loop.
* `Program::sample_volume_tiled` (used for `final_density` in `doFill` and the ore-vein prefill
  of the surface rules): the full-resolution part of the graph (everything above the
  `Interpolated` nodes) is evaluated in 16-row slabs that stay in L1/L2 instead of ~20 passes over
  384 KB buffers; coarse inputs are sampled over the same coarse volumes in the same order first,
  slabs follow the interpolation cell grid, `Caching` cells end in the same state.
  `tests/tiled_volume.rs` compares output bits and every cache cell for every node of all three
  dimensions' graphs (2,684 tiled evaluations).
* `Aquifer.computeSubstance`: the 12 grid points of the searched cell (with their memoized random
  locations) are kept for consecutive blocks of the cell instead of re-derived per block.
* Surface rules: the compiled rule tree is a flat pre-order program evaluated by one loop (a failed
  condition jumps to the end of its subtree); the prefilled-density index is computed once per
  block. Same tests, same order, same short-circuits as vanilla's nested evaluation.
* Strided writes in the `Y` gradient and `SliceXz` volume paths became column copies.

Other additive API for the mod: `BiomeSource::fill_chunk_seeded` + `ParameterList::find_seeded` /
`find_unique_leaf` (biomes without thread-local R-tree state, see `crates/mc-jni/README.md`),
`ProtoChunk::from_snapshot`, `feature::unimplemented_events` (per-thread count of unimplemented
behaviour hit, so a caller can refuse a possibly divergent decoration), `WorldGenRegion::side_log`
(`region::SideWrite`: the writes that bypass `set_block` — `OreFeature`'s direct section writes and
direct `markPosForPostProcessing` calls — with their position in the write log, so a replay of
`write_log` on another server can reproduce the whole decoration).

## Not implemented

* Flat worlds: only terrain. Vanilla `FlatLevelSource` also decorates when `features: true`
  (biome features on flat terrain), adds lava lakes with `lakes: true` and places
  `structure_overrides`; `FlatSettings::unimplemented()` reports these for a given setting.
* `updateShape` overrides that vanilla worldgen never reaches (logged once as
  `unimplemented: updateShape <Class>` if they are): `NoteBlock` (instrument from the block
  below/above), `RepeaterBlock` (`locked` from side inputs), `NetherPortalBlock` (portal frame
  search), `ChorusPlantBlock`, `ChorusFlowerBlock`, `PitcherCropBlock`, `ConcretePowderBlock`,
  and `CopperChestBlock`'s re-blocking to the neighbour's oxidation stage. They are gameplay
  behaviour and belong in the server's block framework (`crates/mc-server/src/block`); the
  ported classes there can reuse `feature::shape::update_shape`.
* FULL-status `LevelChunk.postProcessGeneration` (shape updates and fluid ticks at the
  post-processing marks, bubble columns) is the server's step; worldgen hands over the marks.
* Mobs placed by structures: `Mob.finalizeSpawn` (level-random draws, equipment, variants) is not
  run; end city sentry shulkers get no yaw (vanilla: unseeded per-entity random).
* `HugeFungusFeature` with `planted = true` (bone meal growth; `destroyBlock` drops) is logged.
* Equal-hash tie-breaks inside Java tree bins use `System.identityHashCode` in vanilla (not
  reproducible); counted in `JavaPosSet::tie_breaks`, none observed.
* Transcendental `Math.sin/cos/pow/log` in a few features (fancy oak branches, icebergs,
  dripstone heights) and `NoiseSpawnFinder`'s radial search use Rust's libm; Java may differ by an
  ulp (no mismatch observed); the `pow`/`log` density functions (unused by vanilla data) likewise.
* Old-chunk blending (`Blender` is always empty — correct for new worlds), `BelowZeroRetrogen`,
  the `checkerboard` biome source.
* Vanilla nondeterminism that a fixed order cannot remove: neighbour decoration order (scheduler
  dependent; two official runs of one seed agree on ~99.8 % of blocks), biome R-tree ties
  resolved by per-thread history, spawn y at decoration-order-dependent chunk corners.
