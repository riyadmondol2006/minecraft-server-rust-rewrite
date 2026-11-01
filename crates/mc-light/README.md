# mc-light — vanilla 26.3 light engine

A port of `net.minecraft.world.level.lighting` (`LevelLightEngine`, `LightEngine`,
`BlockLightEngine`, `SkyLightEngine`, `LayerLightSectionStorage`, `SkyLightSectionStorage`,
`ChunkSkyLightSources`, `DataLayer`) and the chunk-status entry points of
`ThreadedLevelLightEngine` (`initialize_light`, `light`, `updateChunkStatus`). It reproduces
vanilla's sky light (source heightmap, horizontal spread, sources above the world, empty
sections without data), block light, the queue-based decrease/increase algorithm, directional
shape occlusion (slabs, stairs, snow, …), the light sections one below and one above the world,
"empty" (unmaterialized) layers, and the exact layers vanilla saves and sends.

## Verification (measured, see `tests/vanilla.rs`)

| What | Result |
|---|---|
| Per-state light properties + face occlusion vs the official jar (`tools/LightProps.java`) | all 35,723 states × 6 faces, all 4,540 face pairs identical |
| From-scratch relight vs the official server relighting the same worlds (`--forceUpgrade --eraseCache --recreateRegionFiles`): 5 worlds (normal, large biomes, amplified, LZ4, + the quirk world), overworld + nether (+ end for 2) | **7,905 lit chunks, 324,564 sections, 1,329,414,144 nibbles: 100.000 %**, layer presence and bytes (saved form) identical too, incl. border chunks |
| Incremental updates vs the official server after console `/setblock` / `/fill` (torches, holes under the sky, glowstone and lava in caves, shafts opening caves, roofs, slabs/stairs/leaves/glass, sea lanterns under water, light placed then removed, floating platforms over empty sections, a platform built and removed, chunk-border cases; 1,202 / 1,737 / 113 block changes incl. the lava flows and ticks they caused) | 3 × 1,305 finalized chunks: **100.000 % of values**; saved form 99.94–100 % of sections (the rest are zero-filled layers vanilla materialized in intermediate states, e.g. glowstone placed then removed — values identical) |
| Network: light part of 213 `level_chunk_with_light` packets captured from the official server (protocol client, ticking frozen) vs `packet_data()` after the vanilla load path | **213 / 213 byte-identical** (all 4 masks incl. the empty masks, all arrays) |
| Parallel lighting (`light_chunks_parallel`, 2/4/8 threads) | identical to vanilla (100 %) |
| Worlds as saved during vanilla's *generation* (4 worlds) | 99.99984 % of nibbles, 4,371 / 4,408 finalized chunks — the rest is vanilla's own worldgen race (below), all differences disappear when vanilla relights the same blocks |

Vanilla behaviours reproduced on purpose (each verified against the official server):

- **Path dependence of sky sources.** `ChunkSkyLightSources.fillFrom` resets the "block above"
  to air when it enters an all-air section, `update` does not. A bottom slab / stairs / snow
  layer at local y = 0 floating over an empty section therefore casts a shadow when placed
  incrementally but not after a fresh relight. mcrs gives 14 / 15 exactly like vanilla's two
  paths (`slab_over_empty_section_matches_both_vanilla_paths`).
- Unloading a chunk keeps the layers of its sections that still border a non-empty section of a
  loaded neighbour (vanilla neighbour counting); a reloaded chunk's saved layers replace them.
- Absent neighbours act as bedrock; sky sources of absent or not-yet-initialized chunks are
  "below the world".

Not reproducible (vanilla non-determinism): during generation a neighbour's `features` step can
write into a proto-chunk between its `initializeLightSources()` and its status flip to
`initialize_light`; vanilla then skips the source update and light check, leaving trees at
chunk borders with too much sky light below them. mcrs computes what vanilla computes when it
relights the final blocks.

## Performance (release, this machine, normal-a overworld, 1,479 chunks, load average ≈ 5)

| | |
|---|---|
| `initialize_light` (sources + section registration) | 34 ms for 1,661 chunks (≈ 20 µs/chunk) |
| `light_chunks`, 1 thread | 328 ms (3.45 M queue entries, ≈ 95 ns/entry) → **4,084 chunks/s** overall |
| `light_chunks_parallel` 2 / 4 / 8 threads | 6,661 / 10,342 / **14,611 chunks/s** |
| incremental: 1,464 changes (torch place/remove, dig under the sky, glowstone in caves), `run_updates` after *each* | **14,593 updates/s**; the vanilla command replays: 156k–430k changes/s with one `run_updates` per batch |
| Nether (lava, glowstone) / End | ≈ 1,000–1,700 / ≈ 50,000 chunks/s single-threaded |

Hot loops are allocation-free: packed `i64` positions and `u64` queue entries in reusable
`VecDeque`s, a slab of columns with a one-entry lookup cache, a two-entry chunk cache (like
vanilla's `getChunk`), per-state light properties in one 8-byte record, face occlusion as a
precomputed face × face table, and affected sections tracked as 27-bit masks per section
(vanilla inserts up to 27 longs into a hash set per write).

## API

```rust
let mut light = mc_light::LevelLight::new(min_y, height, has_skylight); // one per dimension
light.initialize_light(&[(&chunk, lighted)], &getter);      // status initialize_light
light.light_chunks(&[(pos, lighted)], &getter);             // status light (neighbours initialized)
light.light_chunks_parallel(&[(pos, false)], &getter);       // same, tile-parallel (feature "parallel")
light.block_changed(&chunk, x, y, z, old, new, section_was_empty); // after chunk.set_block
light.run_updates(&getter);                                 // vanilla runLightUpdates
light.load_chunk_light(pos, layers);                        // light read from disk
light.saved_sections(pos);                                  // light to write to disk
light.unload_chunk(pos);                                    // vanilla updateChunkStatus
light.packet_data(pos, sky_filter, block_filter);           // ClientboundLightUpdatePacketData
light.take_changed_filters();                               // ChunkHolder light-change filters
light.light_value(LightLayer::Sky, x, y, z); light.raw_brightness(x, y, z, sky_darken);
```

Lower level (vanilla names): `update_section_status`, `check_block`, `set_light_enabled`,
`propagate_light_sources`, `queue_section_data`, `retain_data`, `initialize_sources`,
`update_sources`, `data_layer`, `take_affected_sections`, `has_light_work`. Block properties:
`mc_light::props` (`table()`, `has_different_light_properties`, `use_shape_for_light_occlusion`).

## Integrating into mc-server

**Ownership.** Create one `LevelLight` per dimension (`LevelLight::new(dim.min_y,
dim.height, dim.has_skylight)`), owned next to the chunk map (`Level`). The engine owns all light
data (like vanilla); `ChunkSection::{sky_light, block_light}` are not used by it — treat them as
a copy that is only filled when saving, or drop them.

**Chunk access.** Implement `LightChunkGetter` over the chunk map. Return a chunk only if its
blocks exist (vanilla: status ≥ `features`); everything else is bedrock to the engine:

```rust
struct Chunks<'a>(&'a HashMap<ChunkPos, LoadedChunk>);
impl mc_light::LightChunkGetter for Chunks<'_> {
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&mc_world::Chunk> {
        self.0.get(&ChunkPos::new(x, z)).map(|c| &c.data.chunk)
    }
}
```

**Threading model.** `LevelLight` is `Send`, not `Sync`. Call it from the tick thread, which
already owns the chunk map; vanilla's separate light thread only changes *when* light becomes
visible, not the result. Lighting large batches (spawn preparation, `mcrs:pregen`, many new
chunks in one tick) should use `light_chunks_parallel` inside the existing rayon pool
(`pool.install(|| light.light_chunks_parallel(&batch, &Chunks(&self.chunks)))`): it splits the
batch into 4×4-chunk tiles with a one-chunk margin and runs the four tile colours one after the
other, each colour's tiles in parallel on sub-engines that temporarily own their columns. The
result is identical to the sequential call. `initialize_light` is cheap (≈ 20 µs/chunk) and can
stay sequential.

**Generation (new chunks).** mcrs generates a chunk's final blocks in one step, so:
1. When a generated chunk is inserted: `light.initialize_light(&[(&chunk, false)], &getter)`
   (computes the chunk's sky light sources, registers its non-empty sections, light disabled).
   Batch all chunks that arrive in the same tick into one call.
2. A chunk may be **lit** once all 8 neighbours have been initialized (vanilla's `light` step
   requirement — neighbours need not be lit). Then `light.light_chunks(&[(pos, false)], &getter)`
   (or the parallel version), set `chunk.status = Light`/`Full` and `chunk.is_light_on = true`.
   Do not send a chunk to players before it is lit (vanilla only sends FULL chunks); chunks at
   the edge of the generated area stay unlit until their neighbours exist.
3. When features/structures arrive: blocks written into a neighbour that has already been
   initialized must go through `block_changed` (vanilla `ProtoChunk.setBlockState` does that
   for statuses ≥ `initialize_light`). Initialize a chunk only after every neighbour that can
   still write into it has finished its features, which also avoids vanilla's border race.

**Loading from disk.** Before `initialize_light`, queue the saved light of *all* sections,
including the light-only sections at `min_section - 1` and `max_section + 1` (mc-anvil keeps
those in `ChunkData::raw_extra["sections"]`; in-world ones are in `ChunkSection::sky_light` /
`block_light`):

```rust
light.load_chunk_light(pos, sections.map(|(y, block, sky)| (y,
    block.and_then(mc_light::DataLayer::from_slice), sky.and_then(mc_light::DataLayer::from_slice))));
let lighted = chunk.status >= ChunkStatus::Light && chunk.is_light_on;
light.initialize_light(&[(&chunk, lighted)], &getter);
```
Chunks with `lighted == false` then follow generation step 2.

**Block changes.** After every `chunk.set_block(..)` that changed the state, call `light.block_changed(&chunk, x, y, z, old, new, section_was_empty)` where
`section_was_empty` = the section had only air *before* the change. Then, once per tick (or
before anything reads light), run `light.run_updates(&getter)`.

**Network.**
- Chunk packet: `let p = light.packet_data(pos, None, None);` →
  `LightData { sky_y_mask: BitSet(p.sky_y_mask), block_y_mask: BitSet(p.block_y_mask),
  empty_sky_y_mask: BitSet(p.empty_sky_y_mask), empty_block_y_mask: BitSet(p.empty_block_y_mask),
  sky_updates: p.sky_updates, block_updates: p.block_updates }`. Bit *i* is light section
  `min_light_section() + i` (0 = one below the world, `light_section_count() - 1` = one above).
  Sections without a layer are in neither mask; layers that are all-zero and unmaterialized go
  in the empty masks (vanilla `isEmpty`), so do not compute the masks yourself.
- Light updates: after `run_updates`, `light.take_changed_filters()` returns, per chunk, the
  sky/block section filters (vanilla `ChunkHolder.sectionLightChanged`). For each returned chunk
  that is loaded and visible to players, send
  `LightUpdate { x, z, light: packet_data(pos, Some(&sky), Some(&block)) }` and drop the cached
  `level_chunk_with_light` payload. Call it every tick; it also releases engine columns that
  only remained for pending notifications.

**Saving.** For each section in `min_light_section()..max_light_section()`,
`light.saved_sections(pos)` gives the `BlockLight` / `SkyLight` arrays vanilla writes (sections
outside the world included; write a section compound with only `Y` and the arrays there). Write
`isLightOn` = the chunk is lit.

**Unloading.** Save first, then `light.unload_chunk(pos)` and (later the same tick)
`run_updates`.

**Gameplay queries.** `light.light_value(LightLayer::Block | Sky, x, y, z)` and
`light.raw_brightness(x, y, z, sky_darken)` give vanilla `getBrightness` / `getRawBrightness`
values (mob spawning, crops, ice/snow melting, daylight detectors).

## Reproducing the verification

`tools/make_reference.sh` regenerates everything under `run/light/` (gitignored): the
property oracle (`tools/LightProps.java`), copies/creates the vanilla worlds, relights them
with the official server (`tools/vanilla.py relight`, port 25760), runs the console scripts
(`incr_cmds` example, `tools/cmds-sky.txt`, `tools/cmds-quirk.txt`) and relights the quirk world.
Then `cargo test -p mc-light` (the tests fail when the data is missing). Examples:
`vanilla_diff <world>…`, `incr_diff <base> <post>`, `packet_diff <world> [pre-session world]`,
`bench <world>`, `probe <world> <dim> x z y0 y1`, `blockdiff <a> <b>`.

## Gaps / known differences

- Not wired into mc-server yet (see the integration guide above; cross-team request filed).
- `useShapeForLightOcclusion` is not in mc-data yet; mc-light carries a generated range table
  (`src/generated.rs`, from the official jar) until it is (cross-team request filed).
- Materialization after long incremental histories: vanilla processes `checkBlock` positions in
  `LongOpenHashSet` order and in asynchronous batches; mcrs sorts them. Light values are
  identical (verified); whether an all-zero layer is saved as 2048 zero bytes or omitted can
  differ (≤ 0.06 % of sections in the command replays), which is semantically identical.
- No visible/updating double buffer: light is read between `run_updates` calls only.
- Verified on 26.3's overworld (−64/384), nether and end (0/256) dimension types; other heights
  use the same code paths but have no vanilla comparison.
