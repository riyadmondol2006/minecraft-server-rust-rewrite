# Implementation status

Honest, per-area status. Each agent updates only its own section. Legend:
✅ done & verified · 🟡 partial · ❌ not started · 🔬 verified against vanilla (differential)

## Foundation (coordinator)
- ✅ Workspace, data extraction script (`tools/extract-data.sh`), generated `mc-data` tables
  (1286 blocks, 35 723 states — every state round-trips name⇄id; 95 static registries; packet ids).
- ✅ `mc-nbt`: binary file/network NBT, modified UTF-8, depth/size limits, SNBT core grammar.
- ✅ `mc-world`: positions (vanilla packing), paletted containers (vanilla bit strategies, network
  and disk encoding), sections (incl. 26.3 fluid count), chunks, heightmaps, light nibbles.
- ✅ `mc_world::ChunkStatus` matches 26.3 (`terrain` replaces noise/surface/carvers). `has_fluid` now uses the exact extracted table (extractor).

## Protocol & server core
Verification legend for this section: **[vanilla]** = differential against the official 26.3
server.jar run locally; **[e2e]** = `crates/mc-server/tests/e2e.rs` drives the real `mcrs` binary
with the protocol test client (`mc_protocol::client`); **[unit]** = unit tests. **No real GUI
client was run** — everything below was exercised by the protocol-level test client.

**mc-protocol**
- ✅🔬 VarInt/VarLong (known vectors), bounded strings (UTF-16 length like Java), byte/long arrays,
  BitSet as byte array (26.3), fixed bitsets, LpVec3, VecDelta (linear + stepped), PositionPath,
  item stacks (opaque component bytes, untrusted/delimited codec), GameProfile+properties, offline
  UUID (matches the official server's UUID for "Capture") **[unit, vanilla]**.
- ✅ Framing (21-bit varint, zero-length rejected), zlib with threshold (8 MiB limit, declared-size
  and below-threshold validation like `CompressionDecoder`), AES-128/CFB8 (NIST vector), RSA-1024
  key exchange, Minecraft signed-SHA-1 server hash (known vectors) **[unit]**; fuzz-style test feeds
  random/mutated input to every decoder, frame splitter and inflater without panics **[unit]**.
- ✅ Session server client (`hasJoined`, prevent-proxy `ip` param) — exercised against a local mock
  that checks the exact server-id hash **[e2e online-mode test]**; never run against real Mojang.
- ✅ Text components: JSON (status/login) and network NBT (play), click/hover events; matches a
  captured vanilla disconnect component **[unit]**.
- ✅🔬 Packets: handshake, status, login, configuration, and ~95 play packets via a declarative
  `packet!` macro (`Unhandled(id)` for the rest). `examples/probe` decoded every typed packet the
  official server sent during a join (117 chunks, 1155 move_entity_pos, ...) with zero errors
  except entity-data serializers mcrs does not model (item/variant values) **[vanilla]**.

**mc-server (`mcrs`)**
- ✅ server.properties: all 69 keys with 26.3 defaults (note: `white-list` defaults to **true** in
  26.3), unknown keys kept, Java escaping; key set identical to the official server's file
  **[vanilla, unit]**. eula.txt, ops/whitelist/banned-players/banned-ips/usercache in vanilla
  JSON + date formats **[unit]**. `mcrs.toml` (docs/mcrs-toml.md) read: threads, chunk-cache-size,
  network-compression-level, view-distance-cap (2–64), max-pregen-radius, metrics.enabled,
  io-threads (dedicated region-write pool); accepted but not effective: lighting-threads,
  region-cache-size, storage.compression-level.
- ✅ Status (MOTD, sample, favicon 64×64, `enforcesSecureChat:false`), ping, legacy 1.6 ping
  **[e2e]**; login offline/online, compression, encryption, bans/IP bans/whitelist/max players,
  duplicate-login kick, protocol-mismatch messages **[e2e for offline, online(mock), duplicate]**.
- ✅🔬 Configuration: brand, features, known packs (minecraft:core 26.3), 32 registry_data packets
  **byte-identical to the official server**, update_tags identical (all 773 tags, same order)
  **[vanilla]**; code of conduct and resource-pack tasks implemented (not tested). Clients that do
  not accept the core pack are disconnected with an explicit message (full registry NBT codecs
  are unimplemented in mc-registry).
- ✅ Play join sequence in vanilla order (login, difficulty, abilities, held slot, recipes(empty),
  op-level entity event, commands, position, server data, tab list, border, clocks/time, spawn,
  chunk-load-start, ticking state, inventory, entity data, health, xp) **[e2e]**; individual
  packets byte-identical to vanilla where world-independent (border, ticking, game event, held slot,
  abilities, health, xp, difficulty) **[vanilla]**. `update_recipes` sends no property sets
  (vanilla sends recipe property sets) — recipe-book highlighting will be missing.
- ✅🔬 Chunks: vanilla `ChunkTrackingView` geometry (117 chunks at view 4 like vanilla),
  `PlayerChunkSender` batch/rate control, nearest-first, parallel encoding + per-chunk packet cache,
  forget on leave. Against a superflat official server: block/biome contents, heightmaps, block
  entities and light identical in 106/106 compared chunks **[vanilla: tests/vanilla_diff.rs]**.
  Lighting is **simplified**: vertical-only sky light (no horizontal spread), no block light; exact
  for flat terrain only. View distance accepted up to 64 (vanilla 32; vanilla clients request ≤ 32).
- ✅ World generation: `level-type=minecraft:normal` uses mc-worldgen `NoiseChunkGenerator`
  (biomes, terrain, aquifers, surface rules — **no carvers, features, structures**); chunks keep
  status `minecraft:terrain` on disk; spawn = first dry-land column on a spiral (vanilla's
  climate-based spawn search is not ported) **[e2e noise test]**. `minecraft:flat` uses
  FlatGenerator with generator-settings layers. The Nether and the End are loaded with their
  vanilla noise generators (also for flat overworlds) — see "Gameplay core".
- ✅ Persistence (vanilla 26.3 layout via mc-anvil): regions under `dimensions/minecraft/overworld`,
  level.dat (+ `_old`), `data/minecraft/{world_clocks,game_rules,world_gen_settings,weather}.dat`,
  `players/data/<uuid>.dat` (position, rotation, game mode, abilities, inventory/equipment, health);
  autosave every 6000 ticks, save on stop/SIGTERM; restart restores blocks and game mode **[e2e]**.
  Unreadable chunks are never regenerated/overwritten (logged, not sent); unreadable or newer player
  files refuse the login instead of being overwritten. Item components are kept losslessly
  (persistent NBT form; see "Gameplay core"). Entities are loaded/saved (`entities/*.mca`); POI
  are not.
- ✅ Tick loop: one authoritative thread, 50 ms ticks, vanilla catch-up/skip ("Can't keep up!")
  rules, pause-when-empty, MSPT/TPS metrics. Network I/O, compression and encryption on tokio;
  generation, chunk loading and chunk encoding on a rayon pool; chunk serialization + region
  writes on a separate I/O pool, asynchronously (in-flight saves are tracked so a chunk
  re-requested mid-save is restored from memory, never from stale disk data).
- 📊 Measured (release build, 16 cores, this machine, not an isolated benchmark): `mcrs:pregen`
  radius 24 = 2,401 vanilla-noise chunks in 4.2 s ≈ 575 chunks/s generated+saved, TPS 20.0,
  MSPT avg 0.07 ms / p99 0.25 ms during the run, RSS 162 MiB; all 2,401 chunks present in the
  region files after `stop`. Startup to "Done" 0.4–1.0 s.
- ✅ Gameplay basics: keep-alive (15 s, timeout) **[e2e]**, teleport confirm (26.3 echo), creative
  place/break **[e2e]**, spawn protection, reach checks **[e2e]**, chat. Movement validation,
  digging, placement, inventories, entities, blocks and dimensions moved to the "Gameplay core"
  section below.
- ✅ Chat: relayed as `disguised_chat` (minecraft:chat type), illegal characters and spam kicks
  **[e2e]**. **Secure (signed) chat is not implemented**; `enforcesSecureChat` is always false.
- ✅ Commands (vanilla permission levels, Brigadier tree validated by re-parsing like the client
  **[unit]**): stop, say, tp/teleport, gamemode, time (26.3 clock total ticks + markers), list, op,
  deop, kick, ban, ban-ip, pardon, pardon-ip, whitelist, save-all/on/off, difficulty, seed, give,
  msg/tell/w, me, help, gamerule; selectors @s/@a/@p/@r without arguments. No suggestions
  (`command_suggestion` ignored). Console uses the jar's en_us.json for vanilla wording.
- ✅ Management Protocol (JSON-RPC 2.0/WebSocket, Bearer or `minecraft-v1,<secret>` subprotocol):
  every `minecraft:*` method of the 26.3 schema, vanilla notifications, `rpc.discover` (names only),
  `mcrs:metrics`, `mcrs:pregen/{start,status,pause,resume,cancel}` + `mcrs:notification/pregen/progress`
  **[e2e: auth reject, players, status, metrics, unknown method, pregen to completion]**.
  **TLS is not implemented** (`management-server-tls-enabled=true` → endpoint not started, logged).
- ❌ Not implemented: rcon, query, JMX, text filtering, resource-pack/code-of-conduct tests,
  command suggestions, respawn/death (see "Gameplay core" for the gameplay gaps).
- ✅ [skins-int] Player management RPC (docs/panel-players.md), executed on the tick thread:
  `mcrs:players/details` (pos/rot/dimension/health/food/saturation/ping/session/op level/game mode,
  inventory in vanilla `Inventory` slot numbering with component *type names*, skin URL/model; XP,
  effects, ender chest, spawn and last death are `null` and listed in `unsupported`), `teleport`
  (coords + rotation, to player, to world spawn; vanilla bounds), `heal` (instant_health 10 ⇒
  `LivingEntity.heal` to 20), `feed` (saturation 20 ⇒ `FoodData.eat(21, 1.0)`), `gamemode`,
  `give` (vanilla `Inventory.add` order, `maxStack*100` limit), `clear` (vanilla order incl.
  2x2 grid, `max_count` 0 = count), `message` (msg_command_incoming from "Server"); notification
  `mcrs:notification/players/updated` (≤ 1/s, only on change, only with a client connected)
  **[e2e: tests/skins_admin.rs `players_rpc_methods`, every method incl. validation errors]**.
  Refused with JSON-RPC error `not implemented yet: …` (no game mechanic yet): `effects/give`,
  `effects/clear`, `xp`, `spawnpoint`, `kill`, teleport to another dimension, `give` with
  components or when the items do not fit (vanilla would drop an item entity) **[e2e]**.
- ✅ [skins-int] Commands: `/clear [targets] [item] [maxCount]` (vanilla messages), `/give`
  rewritten to vanilla rules (count 1..maxStack*100, `Inventory.add` order, multi-target message),
  `/skin` (see Skins). `/effect`, `/kill`, `/xp`/`/experience`, `/spawnpoint` answer
  `not implemented yet in mcrs: …` and are not in the client command tree **[e2e console]**.
  `item_predicate` accepts plain item ids and `*` only (tags/components refused).
- How to test: `cargo test -p mc-protocol -p mc-server` (e2e needs `server.jar` at the repo root);
  `cargo test -p mc-server --test vanilla_diff -- --ignored` (launches the official server);
  `cargo run -p mc-protocol --example probe -- HOST PORT`. See crates/mc-server/README.md.

## Gameplay core
Architecture, ownership for agents A/B/C, extension points and rules: **docs/gameplay-architecture.md**.
Verification legend as above (**[e2e]** here = `crates/mc-server/tests/gameplay.rs`, real binary +
protocol test client, ports 25770–25779; **[unit]** = unit tests; "ported" = code follows the
cited vanilla method but has no dedicated test yet). No GUI client was run.

**Tick structure & dimensions**
- ✅ Vanilla 26.3 order: levels (border → weather → block ticks → fluid ticks → random ticks →
  changed-chunk broadcast → entity/player tracking → block events → `ServerPlayer.tick` + entity
  tick list → block entities) → connections (`ServerGamePacketListenerImpl.tick`: ack, `doTick`,
  floating kick, keep-alive, throttles, idle) → player list → chunk sending (`game/tick.rs`).
  Deviations (documented): players are ticked before the other entities (vanilla: join order in
  the same list); chunk loads complete asynchronously at tick start.
- ✅ Ticking ranges from PLAYER_SIMULATION tickets (entity ticking ≤ simulation distance, block
  ticking ≤ +1, `spectators_generate_chunks`).
- ✅ Overworld, `minecraft:the_nether`, `minecraft:the_end` loaded with mc-worldgen noise
  generators, own `region/` and `entities/` folders, all three in the Login level list; player
  `Dimension` saved/restored **[e2e restart in the nether]**; dimension change = vanilla
  `ServerPlayer.teleport(TeleportTransition)` flow (Respawn KEEP_ALL_DATA, difficulty, op level,
  removal from the old level incl. forget packets, teleport, abilities, `sendLevelInfo`,
  `sendAllPlayerInfo`) via `/execute in <dimension> run tp [target] x y z` **[e2e]** (other
  `/execute` forms refused explicitly). ❌ Portals (blocks and `handlePortal`). An open container
  is closed in its own level before the change (vanilla: on the next tick).
- 🟡 Weather: `advanceWeatherCycle` ported (uniform durations, rain/thunder level ramps, level and
  global game events), `weather.dat` loaded/saved, `prepareWeather` on start, rain state sent on
  join/dimension change — ported, not tested. ❌ Lightning, snow/ice precipitation effects.
- ✅ Scheduled ticks: `LevelTicks` semantics (unique (type,pos), per-chunk
  DRAIN_ORDER, containers merged by INTRA_TICK_DRAIN_ORDER with `drainFromCurrentContainer`, 65536
  limit, only entity-ticking chunks, `{i,x,y,z,t,p}` persistence with sub-tick unpacking incl.
  saved duplicates) **[unit; checked against the decompiled source, no differential run]**. Fluid ticks are scheduled/saved but **not executed** (no fluid
  flow; logged once).
- ✅ Random ticks: `getBlockRandomPos` LCG, per-section randomly-ticking check (cached), only in
  entity-ticking chunks; the precipitation position draw is kept (effects ❌) — ported.

**Blocks** (`block/`)
- ✅ `BlockBehaviour` trait with vanilla defaults; binding by vanilla class chain dumped from the
  jar (`tools/gameplay_dump.sh` → `block/classes.rs`: 1286 blocks, 1658 items, 366 classes)
  **[unit: classes match mc-data]**.
- ✅ `Level.setBlock` pipeline with all update flags, `LevelChunk.setBlockState` side effects,
  `CollectingNeighborUpdater` (stack/order, max chained updates) incl. 26.3 `Orientation`
  (48-entry table **[unit]**), shape updates with the 512 limit, `updateOrDestroy`,
  `destroyBlock`, `ChunkHolder` per-section batching (BlockUpdate vs SectionBlocksUpdate + block
  entity packets, only block-ticking chunks) **[e2e: changes seen by the other client]**.
- ✅ 26.3 `SignalGetter` (`ownSignal`/`getSignal`/conductors/`hasNeighborSignal`) — used by doors,
  trapdoors, gates (lever powers them). ❌ Redstone wire, torches, repeaters, comparators, pistons,
  observers (agent B).
- ✅ Behaviours: FallingBlock (sand/gravel/…; drop/land) **[e2e falling sand]**; Snowy/
  SpreadingSnowyBlock (grass/mycelium snowy + spread/decay; `getLightDampeningInto` with
  `mergedFaceOccludes` **[unit]**, brightness from the simplified vertical sky light, no block
  light, skyDarken = 0 → spreads at night too: approximation); Fence, IronBars/panes, Wall (low/
  tall sides, post), Stairs (shape) — `isFaceSturdy`/face-coverage exact on mc-data shapes
  **[unit]**; Door (halves, hinge, power, by-hand from BlockSetType), TrapDoor, FenceGate, Lever
  (placement, survival, power, orientation updates); Chest (double-chest placement/connection,
  blocked-by-conductor, menu, lid events **[e2e]**, comparator output); signs (standing/wall
  placement + survival, editor on place/use, text updates with style kept, waxed); DoublePlant
  (halves, drops). Interaction/place sounds from the jar's BlockSetType/SoundType. ❌ ConcretePowder
  solidifying, anvils, dragon egg teleport, hanging-sign placement rules, sign dyes/ink/honeycomb.
- 🟡 Placement for classes without a ported `getStateForPlacement` uses the previous generic
  heuristic (axis/facing/half/slab/waterlogged) — **not vanilla** for those classes.
- ✅ Block tags as bitsets from the loaded data pack.

**Block entities** (`block_entity/`)
- ✅ Per-chunk storage, load/save with every unmodelled key kept, unknown types kept verbatim
  **[unit]**, update tags in chunk packets and `BlockEntityData`, ticking. Chest: 27 slots,
  opener counting/recheck (range, spectators), lid block events + sounds **[e2e]**, contents
  persist across restart **[e2e]**, `custom_name`/`container`/`lock` from the placed item. Sign:
  texts, waxed, editor lease cleanup. 🟡 Locked containers refuse to open (lock predicates ❌).

**Entities** (`entity/`, `physics/`)
- ✅ Store with generational handles, vanilla int ids, UUID index, `SectionPos` index and query
  order, insertion-ordered tick list **[unit]**; `entities/*.mca` load with the chunk, save on
  autosave/unload/stop, unknown types inert and saved back verbatim **[unit]**.
- ✅ Tracking per type (mc-data range/interval/trackDeltas, broadcast range %), literal
  `ServerEntity.sendChanges` (exact base, precise-position rule for items, forced sync, velocity)
  for entities **and players** **[e2e: item and falling block seen by two clients, player moves]**.
- ✅ Physics core: `VoxelShape` grid + literal `collideX`, `BlockCollisions` shell rules, step-up,
  axis order, world border, supporting block, float-exact boxes **[unit]**.
- ✅ ItemEntity (drop spread, pickup delays, merging, despawn, pickup → `TakeItemEntity`)
  **[e2e break → drop → pickup]**; ExperienceOrb (merge, follow, award) — ported, not tested;
  FallingBlockEntity **[e2e]**. ❌ All mobs, damage/health, fall damage, fluids pushing, vehicles.
- ✅ Player movement validation: vanilla `handlePlayerPositionChange` with a server-side
  `Entity.move` (collisions, step 0.6), "moved wrongly" (incl. the `yDist3` quirk),
  new-collision rollback **[e2e: walking into a block is rolled back]**, floating kick (80 ticks),
  one position per client tick (reset on `ClientTickEnd` like vanilla). ❌ Fall damage, edge
  back-off, elytra.

**Player actions**
- ✅ `ServerPlayerGameMode` digging state machine (destroy progress, 0.7 stop rule, delayed
  destroy, progress broadcast, 2019/2020 events) **[e2e]**; `destroyBlock` (game-master blocks,
  adventure restriction, `playerWillDestroy`, drops only with the correct tool).
- 🟡 **Drops are a placeholder: the block's own item** (no loot tables; door/plant upper halves
  and bed feet drop nothing to avoid duplicates) **[e2e]**. Agent C replaces `BlockBehaviour::drops`.
- ✅ `useItemOn` (block use, empty-hand fallback, secondary use, block-item placement via
  `BlockItem.place`: standing/wall items, double-high items, block-state component, place sound,
  creative count) **[e2e]**; swing animations (SwingState gate); equipment change detection.
- ✅ Survival inventory: all click types incl. QUICK_CRAFT drag, PICKUP_ALL, SWAP, THROW, CLONE,
  quick move (InventoryMenu/ChestMenu rules), state ids, hashed remote slots, full resync on stale
  state id **[e2e]**; drop (Q/ctrl+Q), pick block, creative slots, offhand swap — ported. Crafting
  grid result ❌ (result slot inert), bundles ❌ (click ignored + resync), menu data slots ❌.
- ✅ Items: lossless NBT (vanilla `components`, removals `!x`), network codecs for the common
  components (names, lore, enchantments, damage, colors, potion contents, containers, block state,
  custom data, …) **[unit]**, unimplemented types reported explicitly; `HashedStack` CRC32C hashing
  **[unit]**; `Tool` component rules for speed/correct drops.
- ✅ Experience values (give points/levels, sync, saved `XpP/XpLevel/XpTotal`).

**Performance**
- 📊 2,000 item entities in 81 entity-ticking chunks (real `Game`, vanilla data, in-process,
  no players): level tick mean 2.50 ms, p50 2.49 ms, p99 3.39 ms (first 20 ticks while falling:
  3.5 ms) — `cargo test -p mc-server --lib -- --ignored mspt_2000_items --nocapture`, this
  machine (shared, other agents running), dev profile.

**Not implemented / follow-ups** (owners): loot tables, crafting, recipes, advancements, stats,
bundles, enchantments, item use of non-block items (C); fluids, redstone components, POI, light
engine integration (`mc-light`), portals, remaining block classes (B); mobs, AI, spawning,
damage, hunger, vehicles, fall damage, piglin anger, game events (A).

## World generation
Crate `mc-worldgen` (details, reproduction steps and numbers in `crates/mc-worldgen/README.md`).
- 🔬 RNGs (legacy LCG, Xoroshiro128++, positional factories, MD5/SHA-256 seeding) and all float
  noises (Perlin, smeared Perlin, simplex, NoiseStack, NormalNoise incl. legacy nether, blended
  fbm), point and volume paths — bit-exact vs Java test vectors (`tests/java_vectors.rs`).
- 🔬 26.3 density-function engine: JSON via `ResourceSource` (data-pack overridable), vanilla
  optimizer (reference inlining, cache dedupe, slice-uniform-axes), compiler and every sampler
  with exact `sampleValue`/`sampleVolume` + cache-cell semantics. All router + aquifer functions of
  overworld/nether/end bit-exact vs vanilla uncached sampling (`tests/density_diff.rs`).
- 🔬 Biomes: multi-noise (ported `OverworldBiomeBuilder`, 7594 entries identical to vanilla;
  nether preset; direct lists), End, fixed; R-tree incl. per-thread tie-breaking; chunk fill via
  the volume path; `BiomeManager` zoom.
- 🔬 Noise stage (aquifers, `doFill`, WG heightmaps), material system/surface (all 26.3 rules and
  conditions, ore veins, eroded badlands, icebergs, clay bands), `getBaseHeight`.
- 🔬 Differential test vs vanilla (own reflection oracle `crates/mc-worldgen/oracle/`, runs vanilla
  `doCreateBiomes`/`doFill`/`buildSurface`): **1215 chunks noise+surface, 100.00000 % exact**
  blocks + biomes + heightmaps (overworld 692 chunks/68.0 M blocks, nether 217, end 306; 3 seeds;
  rare-biome regions, outer End islands, |x| up to 320 000) + 64 noise-only chunks; the public
  `generate()` path is exact on the 959 campaign chunks (`tests/chunk_diff.rs`, `examples/diff.rs`).
- 🔬 Carvers (cave, nether cave, canyon; `CarvingMask`, aquifer substance, grass/mycelium top
  material, post-processing of carved fluids) inside the TERRAIN step: **1955/1955 chunks
  100.00000 % exact** (overworld 1428, nether 233, end 294; blocks, biomes, all six heightmaps;
  3 seeds) vs vanilla `generateCarvers` (reflection oracle) and the real-server terrain dumps
  (`tests/chunk_diff.rs`).
- 🔬 Features (`applyBiomeDecoration`: FeatureSorter, decoration/feature seeds, every placement
  modifier and every feature type in the 26.3 data except `fossil`/`template`; trees with all
  trunk/foliage/root placers and decorators, `updateLeaves`, `updateShapeAtEdge` +
  `BlockState.updateShape`; sculk spreader; Java `HashSet<BlockPos>` order incl. tree bins).
  Verified against the real server (`oracle/WgPipeline.java`: `DedicatedServer`,
  `generate-structures=false`, fixed z-then-x decoration order) on 1784 chunks (seed 12345: every
  overworld biome, 5 nether biomes, 6 End regions; seed 987654321: 48 more regions): **1781
  chunks fully exact** (overworld 1389/1392, nether 160/160, end 232/232) — blocks, heightmaps, biomes, block entities incl. loot seeds / spawner
  mobs / bees, entities (End crystals), scheduled block+fluid ticks, post-processing marks. The 3
  other chunks differ only by a vanilla fossil (needs structure templates). `tests/features_diff.rs`
  fails on any other difference (and when dumps are missing).
- ✅ Deterministic parallel decoration: `decorate_area` runs mcrs's z-then-x order in waves
  `t = 3z + x` (proved equivalent; verified bit-identical to the sequential order). Scheduling
  rule for servers in the README ("Scheduling"). Throughput to `features` status, 8 threads on the
  shared 16-core box: overworld 161 chunks/s end-to-end (terrain 313/s, decoration 240/s on one
  thread, 407/s on 8), nether 483/s, end 2066/s; vanilla spent 20–35 ms per overworld chunk on
  decoration in the oracle vs 4.2 ms here.
- ✅ `NoiseChunkGenerator` implements `ChunkGenerator` (`Send + Sync`, tested); `implemented_stages` =
  Empty, Biomes; `partial_stages` = Terrain (beardifier comes from the structure module) and
  Features (fossil/template missing). Throughput (full generate, overworld): 98 chunks/s on 1
  thread, 555 chunks/s on 8 threads; vanilla oracle noise+surface 17.4 ms/chunk vs 12.5 ms in Rust
  (single thread). `StructureHooks` are called for starts/references, the beardifier
  (`fill_noise`) and structure placement in decoration; with hooks installed, exactness of
  structure-dependent output is the structure module's verification.
- ❌ `fossil` and `template` features (desert well, sulfur spring, fossils: need the structure
  module's `StructureTemplate` placement; log `unimplemented`, place nothing), `bonus_chest`
  (spawn only), `updateShape` of blocks that never neighbour trees without structures (signs,
  rails, stairs, walls, …; logged if reached), planted huge fungus (`destroyBlock` drops), lighting,
  old-chunk blending, `BelowZeroRetrogen`, checkerboard biome source, spawn search
  (`NoiseSpawnFinder`).
- ✅ `FlatGenerator` FULL chunks now carry only the four final heightmaps (extractor review
  request); all four still use a "not air" predicate (exact for solid layers, approximate for
  water/leaves layers).
- Known: vanilla itself is not deterministic at FEATURES (neighbour decoration order depends on
  its scheduler; two official runs agreed on 99.803 %), so exactness is measured under a fixed
  order. Equal-hash tie-breaks inside Java tree bins use `System.identityHashCode` (not
  reproducible, none observed); a few features call `Math.sin/cos/pow/log` (Rust libm, ulp
  differences possible, none observed). Biome R-tree ties depend on per-thread history in vanilla
  too (seen once as a 1-biome difference when regions of two seeds ran in one test process).
- Known: `pow`/`log` density functions (unused by vanilla data) call Rust libm; Java's intrinsics
  may differ by 1 ulp before the float narrowing.

### World generation — structures (structure agent, `mc-worldgen/src/structure`)
Details, reproduction and numbers: `crates/mc-worldgen/README.md` ("Structures").
- 🔬 Structure sets and starts for every 26.3 structure: random-spread / concentric-ring /
  dimension-origin placements (frequency reductions, exclusion zones, biome-directed rings),
  `createStructures` / `createReferences`, all jigsaw structures (villages, outposts, bastions,
  ancient cities, trail ruins, trial chambers, abandoned camps) and every hand-written layout
  (stronghold, fortress, monument, mansion, mineshafts, temples, swamp hut, igloo, shipwrecks,
  ocean ruins, ruined portals, buried treasure, end city, nether fossils). Verified against vanilla
  `createStructures` for 3 seeds × 3 dimensions × 256×256 chunks: **7,110/7,110 starts and
  191,057/191,057 pieces exact** (type, box, orientation, depth, every NBT field); 384 stronghold
  ring positions exact (`tests/structure_starts.rs`).
- 🔬 Beardifier wired into the density engine's `minecraft:beardifier` node: terrain next to
  structures 100 % exact (578 chunks, 56.8 M blocks; `tests/structure_terrain.rs`).
- 🔬 Placement through the features stage (`StructureHooks` → `StructureStart.placeInChunk`):
  templates (`placeInWorld`: processors, waterlogging, block entities + loot seeds, entities,
  `updateShapeAtEdge`, data markers, jigsaw final states), pool elements (single/legacy/list/
  feature), every hand-written `postProcess` and `afterPlace`. Real-server comparison on a
  structures-only world (28 structures, 2 seeds, 3 dimensions): **48,267,264 blocks, 190 differ**,
  block entities incl. loot seeds 554/558 (`tests/structure_place.rs`). Known residuals: an ancient
  city's `sculk_patch` feature pool element (179 blocks + 4 sculk sensors), one mineshaft corridor
  crossing a stronghold (10 blocks, unexplained), one hay block where a village street overlaps a
  desert pyramid (decoration order).
- 🔬 `/locate structure` (`findNearestMapStructure`, `createReference = false`): 100/100 vanilla
  answers (`tests/structure_locate.rs`).
- 🔬 Chunk NBT: `StructureManager::chunk_structures_nbt` writes vanilla's `structures`
  (`starts` + `References`, references in vanilla `LongOpenHashSet` order);
  `load_chunk_structures` reads it back. All 7,110 vanilla starts of the campaign survive
  load → save byte-for-byte (canonical NBT comparison, `tests/structure_starts.rs`).
- ⚠️ Partial: entity NBT from structures is minimal (id, `Pos`, `PersistenceRequired`, template
  entity tags); vanilla's `finalizeSpawn` randomisation (level random) and the allay count of
  mansion markers are not reproduced. Template block-entity NBT is stored verbatim (vanilla
  round-trips it through the block entity class). Desert pyramid/igloo/scattered heights read
  `MOTION_BLOCKING_NO_LEAVES`, which depends on neighbour decoration order like in vanilla.
- ❌ Not implemented: `createReference = true` locate bookkeeping (maps, eyes of ender:
  `StructureStart.references`), template placement for the `fossil` / `template` features
  (requested by the features agent), vanilla's FULL-status post-processing (features agent /
  server; see cross-team requests).
- Performance: starts 11.5 s per 65,536 overworld chunks single-threaded (vanilla 14.3 s), 5 s on
  8 threads; nether 1.3 s (vanilla 3.1 s); placement ≈ 1.2 ms/chunk.

## Storage & registries
- ✅ `mc-registry`: retained ResourceSource/DirSource API, additive resource stacks,
  bounded direct ZIP/bundler `JarSource` without JVM, enabled/disabled `PackStack`,
  metadata/format ranges, overlays and resource filters, `pack.mcmeta` features. Rust
  regex supports a subset of Java filter syntax. Directory reads prevent traversal and
  symlink escapes. `float_roundtrip` JSON parsing (last-digit doubles differed from Java).
- 🔬 `DataRegistries::load` loads the actual 26.3 WORLD_REGISTRIES + dimensions
  (52 registries, 1,995 entries). JarSource(server.jar) and DirSource(reference/generated)
  produced identical JSON registries and tags for 20 registries. IDs use vanilla
  Identifier path-then-namespace ordering; tests include multiple namespaces.
  Static/dynamic tag IDs support replace, nested/optional entries and deduplication.
- 🔬 Registry sync encoding (storage follow-up): `DataRegistries::synced_for(client_known)`
  follows `RegistrySynchronization.packRegistry` (entries from a known pack the client has →
  no data; all others → NBT from the vanilla network codec; provenance = topmost pack
  providing the resource, `ResourceSource::known_pack`). `netcodec` ports the network codecs
  of all 32 synchronized registries. Verified with a Java helper that encodes every entry
  with vanilla's codecs (`tools/NetDump.java`): **432/432 vanilla entries tag-for-tag
  identical**; plus **546/546** on vanilla + a 114-entry generated stress pack (explicit
  defaults, alternate numeric/colour/text forms, optional fields, every dialog/test/
  enchantment effect kind). The stress run found and fixed several divergences (float
  arguments, JSON→NBT number narrowing, FloatWithAlpha only on alpha_blend, RGB/ARGB modifier
  argument types, simple providers encoded as bare states, ...). Gaps (explicit
  `unsupported:` errors): click/hover events in text, `nbt`/`object` text contents, object
  fonts, parameterized particles beyond dust/sculk_charge, entity-/item-predicate and
  loot-condition kinds vanilla's enchantments do not use. No client connection test has been
  run.
- 🔬 Feature flags / packs: `FeatureSet`, `PackRepository` (vanilla, the jar's 3 built-in
  feature packs, `world/datapacks`), `configure()` = `MinecraftServer.configurePackRepository`
  (+forced feature packs, auto-adding world packs, dropping packs with missing features).
  Verified against the official server on 4 level.dat scenarios (new world with
  `initial-enabled-packs`, features forcing a pack on, pack dropped for a missing feature,
  new world packs auto-added only when their features are allowed): prediction == the
  `DataPacks`/`enabled_features` the server wrote. FeatureDump.java: in 26.3 the only
  feature-gated built-in element is the game rule `max_minecart_speed` (items, blocks and
  entities are not gated).
- ✅ `mc-anvil` regions: vanilla-tolerant open (`RegionFile.<init>`: short/empty header = zeros,
  invalid entries dropped per entry and written back on the next header write, overlaps kept
  with reference-counted sectors), damaged records are `Error::Corrupt` (never "absent"),
  absolute-coordinate check against the file name (`.mcc` cannot alias another region),
  first-fit copy-on-write writes, `clear`, `flush`/`close` (pad + fsync) and fsync on drop,
  timestamps, external .mcc, gzip/zlib/none/Java LZ4Block (missing terminator/trailing bytes
  tolerated), XXHash; custom 127 refused like vanilla. `RegionStorage` (`with_options`:
  compression, deflate level, cache size, limits): LRU with vanilla-style closing eviction,
  `flush_all`/`close_all`, and write protection of chunks whose read failed or whose
  DataVersion is not 5023 (`Error::Protected`; `write_replacing`/`clear` override). Limits:
  depth 512, configurable byte quotas (`Error::TooLarge`). Not a journal; whole-world saves
  are not transactional. Caller must serialize paths (session lock).
- ✅ Atomic file saves (level.dat, players, saved data, .mcc): unique temp names
  (`<file>.<pid>-<n>-<nanos>.mcrs-tmp`) in the same directory, `_old` backup via its own temp,
  stale temps of dead processes removed by `SessionLock::acquire`; `SessionLock::check()`.
- 🔬 LZ4 interoperability checked both directions with the bundled lz4-java 1.10.1:
  Java decoded Rust output; Rust decoded a Java-produced LZ4Block region fixture.
- 🟡 ChunkData bridges blocks, biomes, light, heightmaps, supported status, positions,
  times, block entities and ticks. Full raw compound retains structures, postprocessing,
  carving masks, extra sections and unmodeled keys; normalized palettes use actual
  26.3 compact strings / {id, properties} with mixed-list NbtOps wrappers. Palette
  entry-internal unknown keys are not retained. `minecraft:terrain` proto-chunks now
  convert (mc-world enum fixed by coordinator).
- ✅ LevelData raw root/Data and pack accessors; `LevelData::load` = vanilla level.dat_old
  fallback + restore (`level.dat_corrupted_<date>`), `read` stays strict/read-only.
  🔬 PlayerData in `players/data/<uuid>.dat` (26.3 `PLAYER_DATA_DIR`): `load` with `.dat_old`
  fallback and `_corrupted_` copy, legacy-only `playerdata/` reported as `LegacyLayout`
  (never "new player", never written); the official server loaded a player written by
  `PlayerData::write`. session.lock OS/Java POSIX record lock interoperability. Entity
  wrappers raw, POI typed. validate_world (read-only) reports level/version/header/NBT
  issues incl. what vanilla tolerates. DataVersions: `Versioned`/`VersionStatus` and the
  `load` APIs return other versions raw (`NeedsUpgrade`/`Newer`) instead of refusing;
  strict APIs keep `Error::Version`. **No DFU upgrade engine** (separate task).
- 🔬 Typed world settings: `WorldSettings` (level.dat `LevelSettings`, `WorldGenSettings`
  with flat/noise/debug generators and biome sources, all 59 `GameRules`, weather, world
  clocks, world borders), `create_new_world` (numeric/text/random seed per
  `WorldOptions.parseSeed`, 6 presets + preset JSON from data packs, flat generator JSON,
  hardcore/difficulty/mode/rules/time/weather/border/spawn/packs). Verified: typed
  read→write of the files of 7 official-server worlds reproduces them exactly
  (world_gen_settings, game_rules, weather, clocks, 3 borders, level.dat); worlds made by
  the API have `world_gen_settings.dat`/`game_rules.dat` equal to vanilla's for all 6
  presets; built-in presets equal the jar's JSON; 13 official-server runs (ignored tests,
  ports 25640-25659) load API-created worlds whose `server.properties` contradict them and
  confirm seed (numeric/text hash/i64 min,max/random), rules, hardcore, flat generation,
  time/weather/border/spawn, feature packs, with no errors/data-fixer warnings. Not
  covered: typed codecs of scheduled_events/stopwatches/random_sequences/raids/chunk_tickets/
  ender_dragon_fight (raw saved-data access only), inline dimension types/noise settings
  from JSON, multi_noise biome parameter lists from JSON, DataFixerUpper migrations.
- 🔬 Created run/storage/vanilla with official server, seed 12345, offline loopback
  port 25640; force-loaded all three dimensions, saved/stopped. Differential harness
  rewrote every record: 2,285 across 16 files, 2,279 typed chunk conversions (incl.
  terrain-status proto-chunks, re-verified by coordinator after the enum fix and
  reloaded cleanly by the official server), 6 raw entity records. Block
  and biome arrays match; non-palette NBT is semantically equal after documented
  normalization. level.dat round-tripped and backed up. Validation reports no issues.
  Vanilla restarted this rewritten world, saved/stopped, with no error/corruption
  messages.
- 🔬 POI: typed `PoiChunk`/`PoiSection`/`PoiRecord`/`PoiStorage` and `poi_type_for_state`.
  `PoiTypes.forState` compared for all 35,723 block states (496 POI states, 21 types,
  ticket counts and ranges). A server-generated world (village at (-144,-832) plus
  hand-placed job sites/beds/bells/portals/lightning rods/hives/lodestones across sections):
  23 chunks, 40 sections, 755 records round-trip exactly through the typed codec; 752
  records match the block at their position (the 3 others are stale `home` records vanilla
  itself left after my overlapping /setblock beds broke); the official server loads the
  typed-rewritten POI folder and keeps all 755 records.
- 🔬 Sample throughput evidence (optimized dev, warm-cache, includes NBT/compression):
  11,682,090 raw bytes; reads 2.329 s, writes+fsync 35.389 s, entire harness 43.719 s.
  This is a recorded workload, not an isolated/release performance benchmark.
- 🔬 Storage review fixes (docs/reviews/storage-review.md, every finding annotated): C1, C2,
  M1–M6 and m1, m2, m4–m8 fixed, m3 partly (missing biomes → plains, bad heightmaps ignored;
  unknown blocks/properties and missing Status stay strict on purpose). Each has a regression
  test written against the review-time API (`mc-anvil/tests/review_regressions.rs`,
  `mc-registry/tests/review_packs.rs`: 10/10 fail on the reviewed code, pass now). Re-run of
  the reviewer's harness: truncation 839/835/784/312 readable like vanilla (was 0),
  zip bomb rejected at 92 MB RSS (was loaded at 1,067 MB), roundtrip of 4 official worlds
  23,837 records / 23,345 typed / 0 errors / 0 mismatches, official server reloads the
  rewritten worlds. Evidence: run/storage-fix/logs/.
- `mc-registry` packs/tags now vanilla-lenient: `pack.mcmeta` validated like
  `PackFormat`/`Pack.readPackMetadata` with the description-only fallback, packs of other
  formats load (compatibility is informational), overlay dirs `[-_a-zA-Z0-9.]+`, `TagLoader`
  semantics (bad tag file/tag skipped and listed in `warnings()`), entry order by file id
  (`<path>.json`), `tags_for_sync` = network-safe registries (15, like the wire capture;
  `all_tags` for the rest), bundler detection via `META-INF/versions.list`, zip limits on
  inflated bytes + ratio cap, `from_world` auto-enables new world packs.
- ✅ Tests: mc-anvil 43 unit + 6 review regressions + 5 integration (7 vanilla worlds,
  POI tables/records) + 13 ignored official-server tests (re-run after the storage fix:
  13/13 with Java 25); mc-registry 7 unit + 4 review regressions + 11 netcodec + the jar/dir
  differential. Both crates clippy-clean (mc-nbt's two pre-existing lints remain).
- Build note (storage fix): `crates/mc-light` (another agent, no targets yet) breaks the root
  workspace, so I built from a private symlinked workspace (`run/storage-fix/ws`). HEAD
  mc-server + mc-panel compile warning-free against the new mc-anvil/mc-registry and their
  unit tests pass (24 + 44); the working-tree mc-panel builds; the working-tree mc-server
  currently fails only in `game/handlers.rs` (non-exhaustive match on new mc-protocol
  packets, unrelated to storage). Oracles are regenerated by
  `crates/mc-registry/tools/run_java_tools.sh` (NetDump, FeatureDump, PoiDump, stress pack)
  and `crates/mc-anvil/tools/{vanilla,poi_gen}.sh`. Both crates are warning-free and
  clippy-clean (dependency mc-nbt has two pre-existing chunks_exact_to_as_chunks lints).
  Evidence: run/storage2/{official_final,java_tools}.log. All storage JVMs stopped.
- Build note: another agent's half-created `crates/mc-skins` briefly broke the whole
  workspace; I built from a private workspace (run/storage2/ws, symlinks) meanwhile.

## Java extractor & worldgen oracle
- ✅ `tools/java-extractor/{build,run}.sh`: plain javac / bundled libraries, Java 25,
  isolated `run/extractor/session.*` working directories; no production Java dependency.
  WorldLoader loads vanilla components/tags/dynamic registries before extraction.
- 🔬 Extracted 35,723 block states, 1,658 items (codec components including food/tool
  rules), 161 entity kinds (DefaultAttributes), four shape kinds, exact fluid states,
  sound events, biome codec/climate data, and registry names. Output is gitignored
  `reference/extracted/*.json`. Context-sensitive block properties use an empty world
  at origin; they are samples, not runtime neighbour/entity-dependent evaluators.
  (Review fix: offset blocks' shapes were stored moved by the origin offset, wrong at
  almost every other position — e.g. bamboo/pointed dripstone/sulfur spike collision.
  Now unmoved base shapes + per-kind offset flags + max offsets; `BlockState::offset`
  and `*_shapes_at` match vanilla bit-exactly for 151 offset states x 1000 positions.)
- ✅ Additive mc-data properties/accessors and exact `BlockState::has_fluid`; existing
  BlockState/Block/registries/packets APIs preserved. Generated source (after review fix):
  12,089,651 bytes, 35,723 u16 state indexes, 13,482 property records, 941 shared shapes.
  Item component JSON and entity default attributes are included. Sound/biome data
  remain extracted JSON; food/tool rule-specific Rust structs are not implemented.
- 🔬 Real DedicatedServer chunk pipeline oracle: `worldgen --seed --dimension --status
  biomes|terrain|features|full --x0 --z0 --x1 --z1 --out`, optional `--datapack`.
  One JVM per inclusive range; uncompressed named NBT `c.X.Z.nbt` contains global state
  ids, chunk-local biome-name palette, sections, absolute first-free-Y heightmaps.
  Full format, commands and position-dependent property caveats are documented in
  `tools/java-extractor/README.md`. All statuses skip spawn search and reject
  unexpectedly advanced snapshots. (Review: `full` was NOT reproducible — two runs
  differed in 47/81 chunks because vanilla decorates neighbours in scheduler order;
  now a fixed z-then-x decoration order over the range plus a 1-chunk margin, three runs
  identical. `full` dumps are pre-postProcessGeneration and pre-tick. Exports longer
  than 60 s were killed by the vanilla watchdog and left partial dumps; fixed.)
- 🔬 Ran seed 12345 overworld chunks -4..4 (81 each) at biomes, terrain and full;
  End chunk 0,0 at features. Vanilla pack overlay verified with custom `oracle:constant`
  density function returning 0.25 at two positions. Router-field density samples,
  text-seed Nether biome queries, and Xoroshiro positional random nextLong ran successfully.
- ✅ `mc-worldgen-diff` compares dump directories, resolving biome palettes by name,
  reporting section/chunk/global rates and first differences. Bounds NBT input; checks
  metadata, file/section/heightmap sets and palette indexes. Optional `rust-generator`
  feature bridges the existing ChunkGenerator trait; exercised with FlatGenerator.
  `tools/difftest.sh` runs Java and a supplied Rust dump executable with identical options.
- 🔬 Comparator read all 81 full dumps in a self-comparison; an injected one-block
  mutation was located at (0,-64,0) and returned exit 1. Unit tests cover palette
  reordering, invalid palette indexes, mismatches and the Rust generator dump adapter.
  `cargo test -p mc-data -p mc-worldgen-diff --all-features`: 11 tests pass (after review);
  `cargo clippy -p mc-data -p mc-worldgen-diff --all-features --no-deps -- -D warnings`
  clean. Strict clippy without --no-deps encounters pre-existing mc-nbt
  `chunks_exact_to_as_chunks` warnings; no other team's code was changed.
- 🟡 26.3 has a combined TERRAIN stage, not NOISE/SURFACE/CARVERS statuses. Requests
  for those three fail explicitly; intra-terrain instrumentation remains unimplemented.
  The current Rust worldgen only exposes superflat, so vanilla noise parity and a complete
  oracle-vs-Rust pipeline run remain pending its dump executable. No such parity is claimed.
  Legacy RNG helpers and specialized food/tool-rule Rust types remain unimplemented.
  Worldgen binds loopback `$MCRS_ORACLE_PORT` (default 25620); parallel runs need
  distinct ports. All verification JVMs have stopped. End-to-end `extract-data.sh` report regeneration was
  not repeated; its appended extractor and datagen steps were run directly.
- 🔬 Independent review (docs/reviews/extractor-review.md): oracle vs official server,
  seed 12345, same chunks: biomes 100% (all 386 compared chunks); terrain-status blocks 0 differences
  in 2,050,560 blocks ≥12 blocks from decorated chunks (nearer blocks carry neighbours'
  features in vanilla too); unticked FULL chunks 99.47% blocks (region B 99.97%), versus
  99.80% between two official-server runs — FULL equality with "vanilla" is only defined
  for a fixed decoration order. Tables vs jar: all 35,723 states x 32 fields, 1,658 items
  and 161 entities bit-exact. Comparator: 28/28 mutation cases behave as specified.

## Skins
🟡 `crates/mc-skins` (new, independent of mc-server; API + integration contract in `crates/mc-skins/README.md`).
Implemented: `SkinsConfig` (`[skins]` TOML + JSON, all SkinRestorer options with the mod's defaults, `validate()`
→ field errors, `sanitized()`, secret redaction); `SkinStore` (per-UUID JSON, Gson-compatible bytes incl. `\u003d`
escaping, `version` handling, atomic temp+fsync+rename writes, bounded cache, corrupt/oversized/newer files logged and
treated as absent); providers `mojang` (name lookup with legacy fallback + session profile `unsigned=false`),
`web` (SSRF-safe download → MineSkin v2 queue/poll/skin), `ely.by` (disabled by default), `collection` (PNG/URL sources +
pre-signed directory), `empty`, all with TTL single-flight caches; pure login decision tree (`on_login`), `plan_apply`,
`plan_reset`, `refresh_context`; `/skin` parser + permission checks; `SkinService` facade (login timeout, live
`reload`, disable/enable helpers, PNG upload signing).
Verified: 123 unit tests (`cargo test -p mc-skins`; clippy `--all-targets` clean) — config defaults/validation/TOML+JSON
round trips, golden storage samples derived from the mod's Gson record layout, every branch of the login tree with a mock
provider, SSRF guard (IPv4/IPv6/mapped/NAT64/6to4, URL forms, redirects to metadata/loopback/file:, loops, size and PNG
checks, resolver), MineSkin client against a local mock of the v2 API (queue flow, 429/Retry-After, errors, Bearer header,
multipart), command grammar/permissions. Live: `cargo test -p mc-skins --test network -- --ignored` fetched **Notch** from
Mojang: signed `textures` property, 512-byte base64 signature, skin URL on `textures.minecraft.net` (passes).
Not verified: **MineSkin generation against the real service** (nothing was uploaded; with no key the API accepts
the request past authentication — a malformed `POST /v2/queue` got 400 with anonymous limits 10/min, 60/h, but a real
anonymous skin generation was not tried; an API key is expected by the docs). Storage files were not diffed against
files written by a real SkinRestorer install (format derived from the decompiled code). Panel "Skins" page: not done
(panel agent).

🟡 **mc-server integration** [skins-int] (`crates/mc-server/src/game/skins.rs`, `game/admin.rs`, `net/login.rs`):
- ✅ `[skins]` read from `mcrs.toml` at startup (absent → defaults, `enabled = true`; invalid → startup error like the
  engine config); store `<world>/skinrestorer/<uuid>.json`.
- ✅ Login hook after authentication, before `canPlayerLogin`: `SkinService::on_login` awaited by the login task (bounded by
  `request.timeout` and the 30 s login deadline; tick thread never blocked); a client that disconnects while waiting
  evicts the cache entry. Join hook before the player info broadcast (`on_join`, `join.apply_delay` in ticks via the tick
  hook, then the refresh sequence); disconnect hook evicts.
- ✅ Refresh sequence (`PlayerUtils.refreshPlayer`): PlayerInfoRemove + PlayerInfoUpdate(initialising actions) to all;
  observers' tracking of the player and the player's tracking of observers dropped (RemoveEntities now, AddEntity from
  the entity tracker in the same tick); for the living player: bundle{Respawn(same dimension, keep 3), GameEvent 13},
  teleport, SetEntityMotion(0), abilities, SetExperience(0 — mcrs has no XP), permission event + command tree, level info
  (border/clocks/spawn/chunk-load-start/tick rate), inventory, health, held slot. Not sent (no such state in mcrs yet):
  vehicle/passengers, mob effects, weather.
- ✅ `/skin set <provider> [classic|slim] <arg> [targets]`, `clear`, `reset`, `refresh`, `config reload`, with the mod's
  permission rules, target resolution (UUID / offline name / selector / profile cache), async fetch ("Loading skin..." then
  result), the mod's messages as translatable-with-fallback components, op feedback; tree shown per live config.
- ✅ RPC `mcrs:skins/config`, `config/set` (validated → JSON-RPC -32602 with `[FieldError]` as `data`; secret kept when
  posted back redacted; `[skins]` rewritten in `mcrs.toml` keeping every other line; applied live; `enabled` off restores
  own textures of online players, on re-applies saved skins; command trees resent), `get`, `set`, `upload` (`{player,
  png: base64, variant?}` → MineSkin), `reset`, `list`.
- Verified **[e2e: tests/skins_admin.rs]** with the `collection` provider and pre-signed files (no network): auto-fetch at
  login → signed textures in ADD_PLAYER and the file saved; `/skin set collection knight` → observer gets
  remove → add(new textures) → RemoveEntities → AddEntity in that order, the player gets Respawn(keep 3) + position +
  inventory resync; RPC get/list/set (offline target)/reset/validation; config/set invalid → field errors;
  `enabled=false` → textures restored for both online players, `mcrs.toml` rewritten with engine keys intact; console
  `skin config reload` re-enables and re-applies; rejoin applies the saved skin; disabled server → no textures, no files.
  **[network, `--ignored`, run 2026-11-02: passed]** offline-mode login as `Notch` → ADD_PLAYER carries Mojang's signed
  textures (512-byte signature, `textures.minecraft.net`). `/skin` tree checked by unit tests (re-parsed like the client).
- Not verified: a real game client rendering the skin after the refresh (no GUI client available); `web`/MineSkin
  uploads end-to-end (no API key); `join.apply_delay > 0` has no e2e test.
Missing / deviations: custom, authlib-injector and SkinShuffle providers of the mod; `proxy_url_upload` (mcrs always
downloads and uploads the bytes itself); persisted Mojang name→UUID cache file; with `request.proxy` set DNS pinning of
downloads is impossible (host pre-checked only); the mod's login deviation: when auto-fetch overrides existing textures
mc-skins records them as `originalValue` (the mod loses them); corrupt skin files are treated as absent (the mod yields an `empty` skin).

## Dashboard
🟡 Backend + UI feature-complete for the task scope; 🔬 verified end-to-end against the official
26.3 server. Docs: docs/panel.md, docs/panel-api.md, docs/bench-results-schema.md, docs/mcrs-toml.md.
- ✅ Auth: setup token (no default passwords), argon2id, lockout + per-IP throttle, TOTP 2FA with
  replay protection + recovery codes, mandatory-2FA policy, HttpOnly/SameSite=Strict sessions, CSRF
  token + Origin checks (also on WebSocket), API tokens (read-only option), RBAC owner/admin/operator/
  viewer with per-instance grants, audit log (secrets redacted). HTTPS via rustls (self-signed rcgen
  cert or user PEM), strict CSP/security headers. Verified: unit tests + tests/api.rs (10 HTTP tests).
- ✅ Supervisor: start / graceful stop (management `server/stop` → console `stop` → SIGTERM → SIGKILL
  on the process group) / restart / kill, crash detection + auto-restart with backoff, auto-start,
  panel shutdown stops servers gracefully, nice/affinity, memory/CPU limits via `systemd-run --user
  --scope` when available (detected; honest error otherwise). 🔬 kill -9 → crash alert → restart.
- ✅ Management protocol client (JSON-RPC 2.0/WebSocket, bearer secret, notifications as `[param]`,
  replies to server-initiated requests); readiness from `minecraft:server/status` (the port opens
  before the world is loaded). 🔬 players, allowlist, operators, bans, IP bans, gamerules,
  serversettings/*/set, system_message, server/stop against the real server.
- ✅ Console (ring buffer, rotated persistent capture, commands), log search incl. .log.gz,
  crash reports, pattern diagnostics.
- ✅ Metrics: /proc process + host sampling, mcrs:metrics, Java TPS/MSPT from vanilla `tick query`
  (🔬 parsed from the real server), SQLite tiers 5 s/6 h, 1 min/8 d, 15 min/400 d, uPlot charts.
- ✅ Worlds: create (vanilla parseSeed incl. Unicode digits, presets, generator JSON), activate, clone,
  rename, delete (+backup), streamed zip export, safe import (zip/tar.gz/tar.zst; zip-slip/link/bomb
  protection), validation (level.dat DataVersion 5023, region headers, deep `mc_anvil::validate_world`),
  dimension reset, data packs (live `/datapack` or level.dat), border/spawn commands. 🔬 export →
  import round trip, deep validation of a real 26.3 world (529 chunks, 0 issues).
- ✅ Backups: tar.zst, save-off/save-all flush/save-on (🔬), SHA-256 + read-back verification,
  retention, download, restore with verification and pre-restore copy (🔬), cron schedules.
- ✅ Settings: all 68 server.properties keys (schema test equals the real server's file), comment/
  order-preserving writer, validation, diff preview, live apply (🔬); 59 game rules live/offline
  (game_rules.dat, 🔬 honoured by the real server); mcrs.toml editor; instance config; profile
  export/import with diff.
- ✅ Players: online/kick, lists live or via JSON files while stopped (offline UUIDs, usercache,
  Mojang lookup), session history. Scheduler (restart/start/stop/backup/command/message/pregen),
  alerts + Discord/generic webhooks, file manager (traversal/symlink-proof), users UI, audit viewer,
  benchmarks page (schema-validated, honest empty state).
- ✅ Frontend: React 19 + TS + Vite, embedded via build.rs (binary builds without web/dist and serves
  an explanatory page), dark/light/auto themes, responsive, keyboard/ARIA basics. Checked with
  Playwright (login, live console + command, settings diff/save, themes, mobile).
- Tests: `cargo test -p mc-panel` (44 unit + 10 HTTP integration), `cargo test -p mc-panel --test
  e2e_java -- --ignored` (real server.jar, ports 25664/25665). clippy clean.
- 🟡 Not verified yet (needs mcrs with the extensions): mcrs:metrics display, mcrs:pregen/* UI,
  Rust-instance start (`binary`/`engine_args` contract unknown — defaults to running `mcrs` with no
  args in the instance dir). The UI labels these as unsupported/unconfirmed until the server answers.
- 🟡 Network rates are host-wide (no per-process accounting on Linux); per-server network only for mcrs.
  Java TPS needs the console probe (adds `tick query` lines to the server's own latest.log; set
  tps_probe_secs = 0 to disable). Java TPS while the server is paused (empty) reflects the last ticks.
- 🟡 World border/spawn only via commands on a running server (no offline level.dat editing).
  Player-management GUI (docs/panel-players.md) and the Skins page (docs/skins.md) are scheduled
  follow-ups — ❌ not started. No automated browser test suite checked in (Playwright run was manual).
- Known: a running server writes server.properties itself after live changes (vanilla behaviour), so
  comments added by hand may be lost when keys are changed live.

## Benchmarks
❌ not started

## Lighting
Crate `mc-light` (new; API, integration guide, numbers and reproduction in `crates/mc-light/README.md`).
- 🔬 Port of 26.3 `LevelLightEngine` (block + sky engines, `LayerLightSectionStorage` /
  `SkyLightSectionStorage` incl. neighbour-counted section states, queued/retained data, top
  sections, light-enabled columns), `ChunkSkyLightSources`, `DataLayer` (unmaterialized/empty
  layers), queue-based decrease/increase, directional shape occlusion, light sections one below
  and one above the world, vanilla's saved/sent layer selection; `ThreadedLevelLightEngine`
  entry points (`initialize_light`, `light`, unload, load of saved light, block change).
- 🔬 Differential vs the official server (all JVMs stopped; port 25760): relight from scratch vs
  vanilla `--forceUpgrade --eraseCache --recreateRegionFiles` relighting the same worlds (normal,
  large biomes, amplified, LZ4 + quirk world; overworld, nether, end): **7,905 lit chunks,
  1,329,414,144 nibbles, 100.000 %**, saved form (layer presence + bytes) identical. Incremental:
  vanilla console `/setblock`/`/fill` scripts (torches, holes, glowstone/lava in caves, shafts
  into caves, roofs, slabs/stairs/leaves/glass, sea lanterns, place-then-remove, floating
  platforms over empty sections, a platform built and removed; 113–1,737 block changes) replayed
  through the vanilla load path + `block_changed`: 3 × 1,305 chunks **100.000 % of values**
  (saved form 99.94–100 % of sections; rest = zero layers vanilla materialized in intermediate
  states). Network: light data of **213/213** captured vanilla `level_chunk_with_light` packets
  byte-identical to `packet_data()` (all four masks + arrays). Properties: 35,723 states × 6 face
  shapes and 4,540 face-pair occlusion results identical to the jar (Java oracle).
- 🔬 Vanilla path dependence reproduced: a bottom slab/stairs at local y 0 over an all-air
  section shadows the sky when placed incrementally (`ChunkSkyLightSources.update`) but not after
  a fresh relight (`fillFrom`); vanilla gives 14 vs 15, mcrs gives the same on each path.
  Not reproducible by design: vanilla's worldgen race (a neighbour's features write into a
  proto-chunk between `initializeLightSources()` and its status flip) — on generation-time worlds
  mcrs matches 99.99984 % of nibbles (4,371/4,408 finalized chunks); all differences vanish when
  vanilla relights the same blocks. Also found: vanilla's `--eraseCache` skips the rest of a
  region file after an already-clean chunk unless `--recreateRegionFiles` is given.
- ✅ Performance (release; normal overworld, 1,479 chunks): initial lighting 4,084 chunks/s on 1
  thread, 6,661 / 10,342 / 14,611 on 2 / 4 / 8 threads (`light_chunks_parallel`, tile-parallel,
  result identical); 14,593 block updates/s with a full `run_updates` after each; nether
  ≈1,000–1,700 chunks/s, end ≈50,000. Allocation-free hot loops (packed positions/queue entries,
  slab columns with lookup cache, precomputed face-occlusion table, 27-bit affected masks).
- ✅ Tests: `cargo test -p mc-light` — 5 unit, 7 synthetic (incl. 2,400 random edits checked
  against fresh relights, unload/reload, packet masks, no-sky dimension), 5 vanilla-reference
  tests that **fail when `run/light` data is missing** (regenerate with
  `crates/mc-light/tools/make_reference.sh`, ~15 min). Clippy clean (`--all-targets`).
- ❌ Not integrated into mc-server (cross-team request below; mcrs still sends its simplified
  sky light). `useShapeForLightOcclusion` comes from a generated table in mc-light until mc-data
  has it. Gaps: zero-layer materialization after long incremental histories can differ from
  vanilla (values identical); no async light thread (timing only); only 26.3's three dimension
  types compared.
- Build note: `crates/mc-datafix` (another agent's, no Cargo.toml yet) breaks the workspace;
  mc-light was built and tested from a private workspace (`run/light/ws`, symlinked crates).

## Older-world upgrades
Crate `mc-datafix` (new; API, coverage table, quirks and reproduction in `crates/mc-datafix/README.md`).
- 🔬 Port of the vanilla 26.3 DataFixerUpper for records at **DataVersion 2852–5023** (1.18 → 26.3):
  - every vanilla fixer after 2852 (186 fixes at 143 version keys; `tests/schedule.rs` checks the
    schedule against `DataFixers.addFixers`);
  - schemas V1460–V5000 as type trees, with DFU's type-driven traversal (single decode,
    bottom-up recursive types, `optional` fallback, tagged choices, remainder stale copies,
    namespacing, read hooks) and the vanilla quirks visible in its output.

  `upgrade(DataKind, Compound, from)` covers chunks (with the dimension/generator context),
  entity chunks, POI, player data, level.dat, every saved-data type, structure templates and
  `Raw(TypeRef)`. `upgrade_json` covers stats/advancements (vanilla `JsonOps`).
- 🔬 Verified record by record against the official 26.3 DFU (in-process oracle) on worlds
  generated by the official 1.18.2, 1.19.4, 1.20.1, 1.20.6, 1.21.1, 1.21.4, 1.21.11 and 26.2
  servers. The worlds have all containers with enchanted, written and dyed items, signs, banners,
  spawners, beehives, pots, about 60 entity types and a real player.
  - Region chunks 30,114/30,114, entity chunks 584/584, POI 82/82, player 8/8, level.dat 8/8,
    saved data 81/81, stats 8/8, advancements 8/8: **100 % exact NBT/JSON**.
  - Against the official `java -jar server.jar --forceUpgrade` end to end: 30,771/30,771 records
    exact. Excluded are 9 entity chunks that vanilla itself left un-upgraded (vanilla race:
    `RegionStorageUpgrader` closes its `IOWorker` without joining the last write).
  - 38 NBT and 4 JSON fixtures produced by the official DFU are committed (`cargo test -p
    mc-datafix`). The full differential runs are an `#[ignore]` test plus the scripts in
    `crates/mc-datafix/tools/`.
- ❌ Not implemented:
  - DataVersion < 2852 (1.13–1.17, pre-flattening) is refused with `Error::Unsupported`;
  - FileFixerUpper world-layout fixes 4772/4773/4899 (dimension/player folder moves, level.dat →
    saved-data files, generated-structures rename, spectators flag): needed for pre-26.1
    worlds, see the cross-team request;
  - client-only fixes (options, hotbar, debug profiles);
  - chunk-load migrations outside DFU (`UpgradeData`, below-zero retrogen, blending) belong to
    worldgen/the chunk loader. mc-datafix produces the fields they read.
- Known differences from vanilla:
  - an undecodable root returns `Error::Decode` (vanilla logs it and returns the input);
  - decodability is evaluated per fix, which differs from DFU only for ids unknown at the source
    version but registered later;
  - a JSON `null` in text components is dropped.
- Not integrated into mc-server or mc-anvil yet (cross-team request below). Built and tested in
  a private workspace (`run/datafix/ws`); the crate is not in the root member list yet
  (coordinator). Clippy clean (`--all-targets`).

## Cross-team requests
(append-only: `- [from area → to area] request`)
- [coordinator → server, panel] Built-in skin restoring (docs/skins.md): integrate `mc-skins` into mc-server (login hook, /skin, refresh sequence, `mcrs:skins/*` RPC) and add the panel "Skins" page with on/off switch. Scheduled as a follow-up once the current server and panel tasks finish.
- [coordinator → server, panel] Player management GUI (docs/panel-players.md): panel players table/detail/actions (teleport, heal, feed, game mode, give/clear, effects, xp, spawnpoint, kill, message, kick/ban/op/allowlist) for Java (console commands) and mcrs (`mcrs:players/*` RPC, to be added to mc-server). Scheduled with the skins follow-up.
- [coordinator → server] Storage review (docs/reviews/storage-review.md): a chunk/level read error or unsupported DataVersion must NEVER cause the server to regenerate and overwrite that chunk/world; fail loudly and keep the original data. Player data lives in `players/data/` in 26.3 (not `playerdata/`).
- [storage → coordinator/mc-world] 26.3 ChunkStatus.java has TERRAIN (`minecraft:terrain`) after BIOMES; Noise/Surface/Carvers are absent. Please add Terrain to mc_world::ChunkStatus and update its order/name/parser. **Resolved** (coordinator, commit after 29b61e8).

- [extractor → coordinator] Foundation's has_fluid heuristic note is now stale: mc-data uses exact extracted fluid states. Please update your section.
- [extractor → worldgen/coordinator] Vanilla 26.3 ChunkStatus has TERRAIN (no separate NOISE/SURFACE/CARVERS). Oracle supports terrain and fails those old status requests. **Resolved**: mc-world enum updated. Dump format and Rust adapter are documented in tools/java-extractor/README.md.

- [skins → server] Hook `mc_skins::SkinService` as described in `crates/mc-skins/README.md` (login/join/disconnect, `/skin`, refresh sequence, `mcrs:skins/*`, `enabled=false` handling). [skins → panel] Skins page: use `skins/config` (API key comes back as `********`; post it back unchanged to keep it) and `SkinDetails.textures.skin_url` for the head preview.

- [worldgen → coordinator] Added a default method `ChunkGenerator::partial_stages()` (additive, empty by default) so generators can report partially implemented steps; `NoiseChunkGenerator` reports `Terrain` there (vanilla terrain = noise+surface+carvers, carvers missing) and returns chunks with status `Terrain`.
- [worldgen → server] Use `mc_worldgen::NoiseChunkGenerator::new(&source, "minecraft:overworld"|"minecraft:the_nether"|"minecraft:the_end", seed, |biome_name| Some(registry_id))`; `generate(pos)` is thread-safe and memoizes per-chunk biomes internally (bounded). `base_height(x, z, Hm)` = vanilla `getBaseHeight` (spawn/structures). Structures/carvers/features are not generated yet.

- [panel → server] mcrs needs, for the panel: (1) vanilla-compatible console (stdin commands, `Done (…)! For help` line, `save-off`/`save-all flush`/`save-on` replies "Automatic saving is now disabled" / "Saved the game" / "Automatic saving is now enabled", `stop`); (2) the vanilla Management Protocol incl. `minecraft:server/status` → `{started}` and `server/started` notification; (3) `mcrs:metrics` and `mcrs:pregen/*` exactly as in the panel task (shapes in docs/panel.md); (4) read `mcrs.toml` with the keys in docs/mcrs-toml.md (or tell the panel agent which names you chose); (5) document the `mcrs` command line (the panel runs `<binary> <engine_args…> <server_args…>` in the instance dir).
- [panel → storage] FYI: `Long.parseLong` accepts Unicode decimal digits (Character.digit), e.g. "١٢" parses as 12; mc-anvil `seed::java_parse_long` is ASCII-only. The panel's `world::java_parse_long` handles BMP Nd digits if you want to compare.
- [extractor review → server] `player_intersects_block` (crates/mc-server/src/game/mod.rs:1090) uses `collision_shapes()`, which is the unmoved base shape; bamboo, pointed dripstone and sulfur spike collide at `BlockState::collision_shapes_at(x, y, z)` (vanilla getOffset). Please switch collision/outline consumers to the `*_at` accessors.
- [extractor review → worldgen] FlatGenerator writes all six heightmaps on FULL chunks; vanilla keeps only the four final ones (WORLD_SURFACE, OCEAN_FLOOR, MOTION_BLOCKING, MOTION_BLOCKING_NO_LEAVES) after FEATURES. The diff tool refuses mismatched heightmap sets.
- [extractor review → coordinator] mc-data accessors index tables directly; constructing `BlockState(id)`/`Item`/`EntityKind` from untrusted ids must go through `from_id` (validated). Decoders must never build them with the tuple constructor.

- [server → storage] mc-anvil `PlayerData` uses `playerdata/<uuid>.dat`; 26.3 is `players/data/<uuid>.dat`. mc-server reads/writes `players/data/` itself via `read_gzip_nbt`/`write_gzip_nbt` meanwhile (no temp adapter needed).
- [server → storage] Please add registry-specific network NBT codecs (`synced_with_data`) so clients without the `minecraft:core` known pack (and modified data packs) can join; mcrs currently disconnects them with an explicit message.
- [server → storage] Optional: configurable region compression level / handle cache size in `RegionStorage` (mcrs.toml `storage.compression-level`, `cache.region-cache-size` are accepted but not effective).
- [server → worldgen] mcrs uses `NoiseChunkGenerator` for minecraft:normal (overworld only). Wanted next: carvers/features/structures, and vanilla's spawn search (`ServerLevel.setInitialSpawn`); mcrs uses a dry-land spiral search via `base_height` meanwhile.
- [server → panel] Implemented for the panel: vanilla console (stdin, `Done (…)! For help, type "help"`, save-off/save-all flush/save-on/stop with en_us.json wording), Management Protocol incl. `server/status` `{started}` + `server/started`, `mcrs:metrics`/`mcrs:pregen/*` exactly as specified, `mcrs.toml` keys of docs/mcrs-toml.md. CLI: `mcrs [--nogui] [--port N] [--world NAME] [--universe DIR] [--vanilla server.jar|dir] [--threads N]`; vanilla data defaults to `./server.jar` then `$MCRS_VANILLA`. `$MCRS_SESSION_HOST` overrides the session server (tests only).

- [skins-int → architect] Hooks added outside my files (please keep them when refactoring): `game/mod.rs`: `pub mod admin; pub mod skins;`, `admin::tick(self)` in `tick_server` after `flush_acks`, `GameMsg::Task(f) => f(self)` in `handle_msg`, `skins::on_join(self, &mut p)` in `join` before the info broadcast, `commands::commands_packet_for(&self.shared, ..)` in `join`, `skins::on_disconnect(self, ..)` in `remove_player`; `shared.rs`: `GameMsg::Task`, `RpcError.data`, `Shared.ext`; `lib.rs`: `game::admin::install(..)`; `Cargo.toml`: `mc-skins`. When mob effects / experience / death+respawn / respawn points / other dimensions land, `game/admin.rs` (`mcrs:players/{effects/*,xp,spawnpoint,kill}`, cross-dimension teleport) and `skins::refresh_player` (SetExperience, UpdateMobEffect, dead-player skip) must be wired to them — tell skins-int or wire them via those functions.
- [skins-int → protocol] `mc_protocol::client` decodes `ClientboundCommandsPacket` as an empty stub (tests cannot inspect trees); `ClientboundUpdateMobEffectPacket` / `SetPassengers` are not typed yet (needed for refresh steps 4 and 7 once effects/vehicles exist).
- [skins-int → panel] Implemented in mcrs: `mcrs:players/*` exactly as docs/panel-players.md (+ `teleport {spawn: true}`; `details` reports unmodelled values as `null` and names them in `unsupported`; unsupported actions return error `not implemented yet: …`), `mcrs:notification/players/updated` (params[0] = array of `{uuid,name,op_level,game_mode,dimension,pos,health,max_health,food,ping_ms}`), `mcrs:skins/{config,config/set,get,set,reset,list}` as in crates/mc-skins/README.md plus `mcrs:skins/upload {player, png: <base64 PNG ≤ 1 MiB>, variant?}`. Validation errors of `config/set`: code -32602, `error.data` = `[{field, message}]`.

- [storage → server] Storage fix APIs for mc-server (all additive): (1) `RegionStorage::flush_all()` for `save-all flush` and `close_all()` at shutdown (fsync; `Drop` also fsyncs unsynced handles); (2) `RegionStorage::with_options(dir, RegionStorageOptions { sync, compression: Compression::from_property(region-file-compression).unwrap_or(Zlib), compression_level: storage.compression-level, cache_size: cache.region-cache-size, .. })` makes those mcrs.toml/server.properties keys effective; (3) `LevelData::load(world)` instead of `LevelData::read` gives vanilla's level.dat_old fallback (call under the session lock); (4) `SessionLock::check()` before saves (vanilla `checkLock`); (5) `PlayerData::load`/`write` implement `PlayerDataStorage` incl. `.dat_old` fallback/`_corrupted_` copies if you want to replace the server's own players/data code; (6) `RegionStorage::write` now returns `Error::Protected` for a chunk whose read failed or that has another DataVersion (mc-server already never writes those); (7) `tags_for_sync()` is pre-filtered to network-safe registries (`all_tags()` has the rest).
- [light → server] Replace the simplified lighting with `mc-light` (vanilla-exact, verified): one `LevelLight` per dimension, `initialize_light` on insert, `light_chunks`/`light_chunks_parallel` once the 8 neighbours are initialized (send only lit chunks), `block_changed` after every `set_block`, `run_updates` + `take_changed_filters` → `light_update` packets each tick, `packet_data` for chunk packets, `load_chunk_light`/`saved_sections` incl. the light-only sections, `unload_chunk` after saving. Step-by-step guide with code: `crates/mc-light/README.md` "Integrating into mc-server".
- [light → coordinator/extractor] Please add `use_shape_for_light_occlusion` (vanilla `BlockState.useShapeForLightOcclusion()`) to mc-data's per-state properties; mc-light carries a generated range table (`crates/mc-light/src/generated.rs`, 136 ranges / 9,598 states, oracle `crates/mc-light/tools/LightProps.java`) meanwhile.

- [bench → server] **Movement kick (vanilla deviation)**: `received_position_this_tick` is reset in `tick_players` (game/mod.rs) instead of on `client_tick_end` like vanilla 26.3 (`ServerGamePacketListenerImpl.handleClientTickEnd` resets `receivedPositionThisTick`; `handlers.rs` ignores `ClientTickEnd`). Whenever one server tick takes longer than a client tick, every moving player has two positions in that tick and is kicked with "Invalid move player packet received". Reproduced: 10 walking bots all kicked at once after a 255 ms tick (`mcrs:metrics` mspt.max) while they joined; 2 bots kicked within 1 s of joining a fresh world. The official server accepts the same bots. mcrs-bench works around it by sending positions at 2 Hz (docs/benchmarks.md); please fix so real clients (20 Hz) are safe.
- [bench → server] For identical MSPT statistics on both servers: implement vanilla `tick query` (same output lines: "Average time per tick: …ms", "Percentiles: P50: …ms P95: …ms P99: …ms. Sample: 100") or expose per-tick history in `mcrs:metrics` (e.g. `mspt_history`); today mcrs percentiles cover 1200 ticks vs Java's 100-tick windows.
- [bench → server] With the default `mcrs.toml` (skins enabled) an offline-mode login waited 10.0 s for the skin auto-fetch before `login_finished` (bench bot "BenchA", smoke run 2026-11-02); vanilla does no lookup in offline mode. Benchmarks run with `[skins] enabled = false`; consider not blocking offline logins on the fetch.
- [bench → panel] `bench-results/*.json` now use the additive fields documented in docs/bench-results-schema.md ("Additive fields"): please show `conditions.label` prominently, side `na` reasons instead of empty cells, metric `note`, `min`/`max`/`n`, and flag files whose `conditions.noisy_workloads` is non-empty.
- [bench → worldgen] FYI: crates/mc-worldgen README and STATUS still say "no carvers", but the working tree's `generate_proto` runs carvers (uncommitted, and mid-edit builds currently fail). Benchmarks measure the committed HEAD via `git archive`; please update the docs when carvers land so benchmark labels stay correct.

- [worldgen-features → structure] Please provide template placement for the `minecraft:fossil` and `minecraft:template` features (desert well, sulfur spring, fossils), e.g. an additive `StructureHooks` method `place_template_feature(&self, region: &mut WorldGenRegion, feature_json: &serde_json::Value, origin: (i32, i32, i32), random: &mut WorldgenRandom) -> bool` backed by `structure::template` + processors (vanilla `FossilFeature.place` / `TemplateFeature.place`). The features side counts placements that reach these types (`RegionStats::unimplemented_attempts`) and will dispatch to the hook once it exists. `feature::shape::{update_shape, update_shape_at_edge}` (ported `BlockState.updateShape` + `StructureTemplate.updateShapeAtEdge`) are public for reuse in `placeInWorld`.
- [worldgen-features → server] Carvers and features are in: `generate_proto`/`generate` run noise + surface + carvers (TERRAIN); FEATURES = `NoiseChunkGenerator::decorate([&mut ProtoChunk; 9])` for one centre (3x3 neighbourhood at TERRAIN+) or `decorate_area(&mut HashMap<(x,z), ProtoChunk>, (x0,z0,x1,z1), threads)`. Scheduling rule: never decorate two chunks whose 3x3 neighbourhoods overlap (Chebyshev distance <= 2) at the same time; mcrs's deterministic order is z-then-x (`decorate_area` waves `3z + x`). Decorated chunks carry block entities (`ProtoChunk::block_entities`, `DUMMY` = create from state), entities (End crystals), scheduled block/fluid ticks and post-processing marks to carry into the full chunk. Install the structure module with `with_structure_hooks` for structures.
- [worldgen-features → bench] README/STATUS of mc-worldgen updated for carvers + features (and `examples/features_bench.rs` for generation throughput).

- [worldgen-structures → worldgen-features] `hooks::ContextSampler` and `density::ContextSampler` are now one trait (`density/context.rs` re-exports `crate::hooks::ContextSampler`). Structure placement needs `updateShape` for more block classes than `feature::shape` covers; `structure::shape` adds `StairBlock`, `FenceBlock`, `IronBarsBlock`, `WallBlock`, `ChestBlock` (used by `structure::integration::RegionLevel` before delegating) — consider moving them into `feature::shape`'s class dispatch so fossils/templates get them too. README "Not implemented" still lists structures. FULL-status `LevelChunk.postProcessGeneration` (shape updates + fluid ticks at post-processing marks, bubble columns) is required for vanilla-equal full chunks (714 differences in the structure comparison come from it).
- [worldgen-structures → worldgen-features / storage] `proto::BlockEntity` cannot hold arbitrary template block-entity NBT; the structure adapter stores extra keys as SNBT in `BlockEntity.extra` (`mc_nbt::parse_snbt` to restore). A `nbt: mc_nbt::Compound` field would be cleaner. Template placement for the `fossil`/`template` features (requested above) is not done yet.
- [worldgen-structures → storage/server] Chunk `structures` NBT: write `mc_worldgen::structure::integration::StructureManager::chunk_structures_nbt(pos)` into the chunk compound and hand it back with `load_chunk_structures(pos, &structures)` before the chunk (or a neighbour within 8 chunks) is generated further; `forget(pos)` after saving bounds memory.

- [gameplay-arch → skins-int] Mechanical edits made in your files (please keep): `game/admin.rs` imports `crate::item::ItemStack` (same fields: `item`, `count`, `added[].type_id`, `removed`); `game/commands.rs` has `Def { name: "execute" }` + `"execute" => super::dimension::execute_command(..)`. API changes: `inventory::send_all`/`send_slot` keep their signatures (now menu-based, `send_slot` broadcasts the inventory menu's changes); `Player.sync` → `tracked` + `entity_data_dirty`; `p.digging` → `game_mode_state`; entity ids via `g.ids.allocate()`. After sending a Respawn outside `change_dimension` (skin refresh), call `g.reset_client_entities(i)` so non-player entities are paired again. Now available for your gaps: experience (`Player.experience_*`, `give_experience_points`, `last_sent_exp = -1` resends) and cross-dimension teleport (`Game::change_dimension(i, level, pos, yaw, pitch)`).
- [gameplay-arch → bench] Fixed: `received_position_this_tick` now resets on `ServerboundClientTickEnd` (vanilla); clients must send `ClientTickEnd` once per client tick (real clients do; the test client's movement helpers in tests/gameplay.rs and tests/e2e.rs do). The 20 Hz movement kick should be gone.
- [gameplay-arch → light/server] Not done in the gameplay task: `mc-light` integration. Hooks to use: per-dimension state on `game::level::Level`, `Ctx::set_block` (block_changed), chunk packet encoding (`encode_chunk`), and `Level::approx_sky_light` (grass spread) should switch to real light.
- [gameplay-arch → extractor/coordinator] mcrs-server dumps vanilla data mc-data lacks via `crates/mc-server/tools/GameplayDump.java` into `src/block/classes.rs`: block/item class chains, `Block.asItem`, friction/speed/jump/bounce, BlockSetType/WoodType/chest open/close sounds and hand-openability, default-state SoundType place sound/volume/pitch, StandingAndWallBlockItem wall blocks. Consider moving these into mc-data (plus `useShapeForLightOcclusion`, which `block/shapes.rs` hard-codes from the 13 overriding classes).
- [gameplay-arch → A/B/C] Start from docs/gameplay-architecture.md §5; the trait/struct signatures in `block/mod.rs`, `entity/mod.rs`, `block_entity/mod.rs`, `menu/mod.rs` and `game/ctx.rs` are shared — request changes here instead of editing them for one system.
- [datafix → server, storage] Upgrade older worlds with `mc-datafix` on load (`crates/mc-datafix/README.md` "API").
  - For every record whose DataVersion is below 5023 (today `Versioned::NeedsUpgrade`), call
    `mc_datafix::upgrade(kind, nbt, from)`:
    - region chunks: `DataKind::Chunk(ChunkContext::new(dimension_id, Some(generator_type)))`,
      where the generator type comes from world_gen_settings (`minecraft:noise`/`flat`/`debug`);
    - `Entities`, `Poi` and `Player`;
    - `Level` for the `Data` compound of level.dat;
    - `SavedData(SavedData::from_path(ns, path)?)` for `data/<ns>/<path>.dat`;
    - `upgrade_json(Stats|Advancements, text)` for the JSON files.
  - Use the result in memory, mark it dirty, and write it back (now at 5023) through the normal
    save path, only after `upgrade` returned `Ok`.
  - On any `Err` (`Unsupported` < 2852, `Newer`, `Decode`, `Fix`): keep the original bytes,
    keep the record write-protected, report it loudly, and never regenerate or overwrite it.
  - Records at 5023 are returned unchanged.
  - Pre-26.1 worlds (DataVersion < 4772) also need vanilla's FileFixerUpper layout migration
    before records are read (`net.minecraft.util.filefix.fixes`: DimensionStorage,
    PlayerStorage, LevelDatToSavedData, ResourcePackLocation, RemoveObsoleteFiles,
    GeneratedStructuresRename, ReenableSpectatorsGenerateChunksInHardcoreWorlds). mc-datafix
    already applies `LevelDatToSavedDataPreparationFix`, so the upgraded level.dat carries the
    prepared fields (`dragon_fight`, `wandering_trader_migration_data`, weather, …) for that
    split. Until the migration exists, refuse pre-26.1 layouts explicitly.

## Known issues
- ~~[review-storage, critical] mc-anvil `PlayerData` reads/writes `playerdata/<uuid>.dat`~~ **Resolved** (storage fix): `players/data/<uuid>.dat`, see storage-review.md C1.
- ~~[review-storage, critical] mc-anvil `atomic_write` fixed temp name~~ **Resolved** (storage fix): unique temp names + stale-temp cleanup, see storage-review.md C2.
- [storage] No DataFixerUpper: worlds/chunks/players from older versions are returned raw (`Versioned::NeedsUpgrade`) and write-protected, but cannot be used by mcrs until an upgrade engine exists.
- [storage] Chunks with unknown blocks, invalid block properties or no `Status` are refused (vanilla would silently replace/regenerate them); the stored bytes are kept.
