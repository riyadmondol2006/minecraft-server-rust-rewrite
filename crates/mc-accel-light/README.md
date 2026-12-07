# mc-accel-light

Native light propagation for the `mcrs-accel` Fabric mod (opt-in `"light": true`; JNI in
`crates/mc-jni/src/light.rs`, Java in `fabric-mod/src/main/java/mcrs/accel/light/`). It runs the
propagation half of vanilla 26.3 `LightEngine.runLightUpdates` with `mc-light`'s mirror mode while
the running Java server keeps all of vanilla's section bookkeeping.

- `Engine` (one per dimension): mirrors the stored layers, `columnsWithSources`, sky
  `topSections`/`currentLowestY`, and the block states + `ChunkSkyLightSources` of the chunks a
  batch may read; `Engine::run` applies one batch's record stream and propagates.
- `protocol`: the `long[]` record stream (Java → native) and result layout (written layers +
  affected sections), bounds-checked; every chunk a batch reads must be named in it, other reads
  fail the batch.
- `table`: per-state light properties computed by the server (dampening, emission, empty shape,
  `useShapeForLightOcclusion`, interned face occlusion shapes and `Shapes.faceShapeOccludes` for
  every face pair), so modded blocks propagate exactly like on the Java path.
- `snapshot`: block sections from Java's raw `PalettedContainer` data (palette ids + storage longs).

Tests (`cargo test -p mc-accel-light`): the record protocol against a reference `mc-light` engine
(identical layers and affected sections after shafts, torches and slabs across chunk borders),
malformed streams, out-of-area reads, handle lifecycle. In-game exactness and speed: see
`fabric-mod/README.md` ("Lighting").
