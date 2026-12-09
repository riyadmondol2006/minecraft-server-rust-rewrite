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
with the protocol test client (`mc_protocol::client`); **[unit]** = unit tests; **[client]** =
the real 26.3 game client (vanilla, Fabric + Fabric API, Fabric + 9-mod pack) driven on a private
Xvfb display against mcrs and, as control, the official server — **docs/client-compatibility.md**.

**Real-client compatibility [client]** (2026-11-02, matrix and screenshots in
docs/client-compatibility.md)
- ✅ Vanilla 26.3 client, Fabric 0.20.1 + Fabric API 0.165.0, and Fabric + Sodium, Lithium, Iris,
  Mod Menu, Xaero's Minimap, JourneyMap, AppleSkin, Jade (65 mods): join, terrain, mobs, chat,
  commands with tab completion, walk/sprint/jump, survival break, place, inventory, crafting
  table/chest/furnace menus, death screen + respawn, nether portal travel, dimension change,
  pause → Disconnect, reconnect with position/inventory kept. Client logs after joining are
  identical to the control (no decode/protocol/registry errors). Code of conduct, required
  resource pack (prompt, download, applied), `bug-report-link` server links and view distance 32
  verified with the vanilla client.
- ✅ Fixed (each with a regression test): **server-wide deadlock** at large view distances
  (mc-worldgen `beardifier_for` re-locked a structure start it held; `structure_beardifier_shared_chunk`);
  **clients that do not accept the offered known packs get full registry NBT** like vanilla
  instead of a kick (byte-identical to the official server: 32 packets / 432 entries / 157,807
  bytes; real client verified via the test hook `MCRS_TEST_EXTRA_KNOWN_PACK=ns:id:version`);
  **`server_links`** from `bug-report-link` (vanilla validation, bytes identical);
  unsolicited **cookie responses** disconnect with `multiplayer.disconnect.unexpected_query_response`
  in configuration and play; disconnect log lines match vanilla (`lost connection: Disconnected`,
  `Name (uuid) lost connection: …` during configuration); unknown custom payloads (Fabric's
  `minecraft:register`/`c:*`/`fabric:*`, mod channels, ≤ 32767 bytes) are ignored and logged at
  debug. Tests: `cargo test -p mc-server --test client_compat` (`-- --ignored`: differential vs
  the official server), `cargo test -p mc-worldgen --test structure_beardifier_shared_chunk`,
  mc-protocol `config::tests`. Tools: `tools/compat/` (hash-checked downloads of the client,
  Fabric and Modrinth mods; launcher; xdotool session driver).
- ⚠️ Not covered: online mode with Microsoft accounts and signed chat (no accounts here),
  Forge/NeoForge/Quilt clients, other-version clients through ViaVersion (only the full-NBT path
  they need was exercised). `update_enabled_features` always advertises `minecraft:vanilla`
  (worlds with experimental feature packs are not advertised; mcrs simulates vanilla data only).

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
  io-threads (dedicated region-write pool), region-cache-size, storage.compression-level,
  `[world] bonus-chest`; accepted without effect: lighting-threads.
- ✅ Status (MOTD, sample, favicon 64×64, `enforcesSecureChat:false`), ping, legacy 1.6 ping
  **[e2e]**; login offline/online, compression, encryption, bans/IP bans/whitelist/max players,
  duplicate-login kick, protocol-mismatch messages **[e2e for offline, online(mock), duplicate]**.
- ✅🔬 Configuration: brand, features, known packs (minecraft:core 26.3), 32 registry_data packets
  **byte-identical to the official server**, update_tags identical (all 773 tags, same order)
  **[vanilla]**; `server_links` (BUG_REPORT from `bug-report-link`) **[vanilla, client]**; code
  of conduct and resource-pack tasks **[client]**. Known packs offered = those the registries come
  from (`DataRegistries::known_packs_in_use`); entries from packs the client accepted are sent
  without data, others with network NBT; clients that do not accept the offered packs get every
  entry's NBT (vanilla `SynchronizeRegistriesTask`) **[vanilla: byte-identical, client]**.
- ✅ Play join sequence in vanilla order (login, difficulty, abilities, held slot, recipes(empty),
  op-level entity event, commands, position, server data, tab list, border, clocks/time, spawn,
  chunk-load-start, ticking state, inventory, entity data, health, xp) **[e2e]**; individual
  packets byte-identical to vanilla where world-independent (border, ticking, game event, held slot,
  abilities, health, xp, difficulty) **[vanilla]**. `update_recipes` sends no property sets
  (vanilla sends recipe property sets) — recipe-book highlighting will be missing.
- ✅🔬 Chunks: vanilla `ChunkTrackingView` geometry (117 chunks at view 4 like vanilla),
  `PlayerChunkSender` batch/rate control, nearest-first, parallel encoding + per-chunk packet cache,
  forget on leave. Against a superflat official server: block/biome contents, heightmaps, block
  entities and light identical in 106/106 compared chunks **[vanilla: tests/vanilla_diff.rs]**
  (measured with the earlier simplified light). Light is now mc-light (vanilla-exact) and chunks
  are sent once ticking-ready — see "World pipeline". View distance accepted up to 64 (vanilla 32;
  vanilla clients request ≤ 32).
- ✅ World generation: the complete vanilla pipeline (structures, terrain, carvers, features,
  light, full) with vanilla spawn search — see **"World pipeline"** below. `minecraft:flat` uses
  FlatGenerator with generator-settings layers. The Nether and the End always use their vanilla
  noise generators.
- ✅ Persistence (vanilla 26.3 layout via mc-anvil): regions under `dimensions/minecraft/overworld`,
  level.dat (+ `_old`), `data/minecraft/{world_clocks,game_rules,world_gen_settings,weather}.dat`,
  `players/data/<uuid>.dat` (position, rotation, game mode, abilities, inventory/equipment, health);
  autosave every 6000 ticks, save on stop/SIGTERM; restart restores blocks and game mode **[e2e]**.
  Unreadable chunks are never regenerated/overwritten (logged, not sent); unreadable or newer player
  files refuse the login instead of being overwritten. Item components are kept losslessly
  (persistent NBT form; see "Gameplay core"). Entities are loaded/saved (`entities/*.mca`); POI
  are not. Session lock, level.dat_old fallback, region options, flush/close and mc-datafix
  upgrades: see "World pipeline".
- ✅ Tick loop: one authoritative thread, 50 ms ticks, vanilla catch-up/skip ("Can't keep up!")
  rules, pause-when-empty, MSPT/TPS metrics. Network I/O, compression and encryption on tokio;
  generation, chunk loading and chunk encoding on a rayon pool; chunk serialization + region
  writes on a separate I/O pool, asynchronously (in-flight saves are tracked so a chunk
  re-requested mid-save is restored from memory, never from stale disk data).
- 📊 Measured **before the full pipeline (terrain only, superseded by "World pipeline")**: `mcrs:pregen`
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
- ❌ Not implemented: rcon, query, JMX, text filtering (see "Gameplay core" for the gameplay gaps).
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
  `/execute` forms refused explicitly). Nether / End portals: see **Gameplay leftovers** below
  (✅ nether portal travel, 🟡 End portals). An open container
  is closed in its own level before the change (vanilla: on the next tick).
- 🟡 Weather: `advanceWeatherCycle` ported (uniform durations, rain/thunder level ramps, level and
  global game events), `weather.dat` loaded/saved, `prepareWeather` on start, rain state sent on
  join/dimension change — ported, not tested. ❌ Lightning, snow/ice precipitation effects.
- ✅ Scheduled ticks: `LevelTicks` semantics (unique (type,pos), per-chunk
  DRAIN_ORDER, containers merged by INTRA_TICK_DRAIN_ORDER with `drainFromCurrentContainer`, 65536
  limit, only entity-ticking chunks, `{i,x,y,z,t,p}` persistence with sub-tick unpacking incl.
  saved duplicates) **[unit; checked against the decompiled source]**; the run loop (`ticks.rs`)
  keeps vanilla's `toRunThisTickSet` for `willTickThisTick` (redstone torches, diodes). Fluid
  ticks run `FlowingFluid.tick` (see "Blocks, redstone, fluids" below) **[differential]**.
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
- ✅ 26.3 `SignalGetter` (`ownSignal`/`getSignal`/conductors/`hasNeighborSignal`,
  `getControlInputSignal`, `getBestOwnOrNeighbourSignal`) — redstone components: see below.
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

**Blocks, redstone, fluids (agent B: `block/`, `block_entity/`, `fluid/`, `redstone/`, `ticks.rs`)**
- Verification: **[differential]** = `block/difftest.rs` (`cargo test -p mc-server --lib --
  --ignored block::difftest --nocapture`, port 25820): the same `/setblock`/`/fill` scenarios on
  the official server (console, `/tick freeze` + `/tick step 1`, `save-all flush` + region
  files) and on mcrs (real `Game` in-process), **every block state of each scenario box
  compared after every tick**. Run of 2026-11-02 (shared tree), 12 scenarios: wire line,
  repeater line, torch chain + burnout clock, comparators (compare / subtract / cauldron
  input), observers, pistons (12-block push, sticky pull, slime branch, 1-tick pulse), water
  flow (81 ticks, 255,150 block states), plant survival (grounds swapped under 23 kinds of
  plants, mushroom light, attached stems, double plants), leaves / farmland / snow (leaf
  distance chains, log removed, farmland under blocks, snow losing support), attachments
  (cactus, sugar cane and bamboo columns, ladders, lanterns, carpets, cocoa, coral wall fans,
  concrete powder next to water, a sponge soaking a 5×5 pool), rails (line, curve, T junction
  switched by a lever, slope, 9 powered + activator rails, rails popping off), settled lava:
  **387 / 387 ticks identical, 0 differing block states** (499,073 block states compared).
  **[world]** = in-process tests (`fluid/flow_tests.rs`, `redstone/tests.rs`,
  `block/plant_tests.rs`).
- ✅ Fluids: `FluidState` (type/amount/falling) per block state, `FlowingFluid` tick / spread /
  `getNewLiquid` / slope search with `SpreadContext` caches / `canPassThroughWall` (cached like
  `OCCLUSION_CACHE`), source conversion game rules, `WaterFluid`/`LavaFluid` (fast lava from
  the dimension's `fast_lava` attribute, lava spread delay randomness, lava → stone flowing
  down into water, fizz events), `LiquidBlock` (tick scheduling, obsidian / cobblestone,
  basalt over soul soil + blue ice, bubble column checks), `BubbleColumnBlock`,
  `LiquidBlockContainer`/`SimpleWaterloggedBlock` from the jar's interface list, `BucketPickup`
  for C's buckets, lava random tick fire spread **[differential water; world]**.
  `FlowingFluid.getFlow` provided for A.
- ✅ Redstone: wire with **`DefaultRedstoneWireEvaluator`** (what 26.3 uses with default feature
  flags; `redstone_experiments` selects the ported `ExperimentalRedstoneWireEvaluator`), incl.
  the update order of its `java.util.HashSet<BlockPos>` (JDK-verified, `redstone/java.rs`);
  torches (burnout), repeaters, comparators (containers / cauldrons / item frames,
  `ComparatorBlockEntity`), observers, buttons, pressure plates, lever, redstone block, lamp,
  target block, copper bulb, note block, lightning rod, TNT priming (→ A's `minecraft:tnt`;
  refused while that type is not simulated), redstone ore (lit by touch / step / use)
  **[differential: wire, repeaters, torches, comparators, observers]**. Rails: `RailState`
  (connections, curves, T junctions switched by redstone, slopes), `BaseRailBlock` survival on
  rigid faces, powered / activator rail power propagation (8 rails) **[differential rails;
  world]**.
- ✅ Pistons: `PistonBaseBlock`, `PistonStructureResolver`, `moveBlocks` (incl. the
  `java.util.HashMap` `deleteAfterMove` order), `PistonHeadBlock`, `MovingPistonBlock`,
  `PistonMovingBlockEntity` **[differential]**. ❌ Entity pushing (needs A's
  `MoverType.PISTON` movement; logged once).
- ✅ Vegetation (`block/behaviours/vegetation.rs`, one behaviour for every `VegetationBlock`
  subclass, switched on the vanilla class): 26.3 ground tags (`#supports_vegetation`,
  `#supports_crops`, stems, nether wart / roots / fungi, dry vegetation, wither rose, azalea,
  propagules incl. hanging, lily pads (fluid tag), seagrass, sea pickles, cactus flowers, leaf
  litter, small dripleaf), crop / mushroom light rules, attached stems, flower beds / leaf
  litter / sea pickle stacking; random ticks: crops (vanilla `getGrowthSpeed` float math),
  beetroots, torchflowers, stems + fruit, nether wart, sweet berries (+ picking), mushroom
  spreading, sapling stages, propagules; double plants + tall seagrass / small dripleaf /
  pitcher crops (`double_plant.rs`) **[differential plant_survival; world]**.
- ✅ Bone meal (`block/bonemeal.rs`): `BonemealableBlock` for crops, stems, saplings (stage),
  grass / ferns, bushes, dry grass, flower beds, sweet berries, pitcher crops, cocoa, bamboo,
  kelp / vines (`NetherVines` growth count), cave vines berries, seagrass, sea pickles,
  mangrove leaves / propagules; `BoneMealItem.useOn` / `growWaterPlant` (corals in warm oceans)
  for C's item dispatch **[world]**.
- ✅ Leaves (distance via scheduled ticks, decay on random ticks, waterlogging), farmland
  (moisture, drying, under-block / trampling → dirt), ice (block-light melting, breaking into
  water), frosted ice, snow layers (survival, stacking, melting), cactus, sugar cane, cocoa,
  kelp / weeping / twisting / cave vines (`GrowingPlantHead/BodyBlock`), bamboo + bamboo
  saplings, corals (blocks, plants, fans, wall fans dying out of water), concrete powder
  (placement, shape updates; `gravity::on_land` for A's falling blocks), sponges (vanilla
  `breadthFirstTraversal`), wet sponges drying in the Nether, carpets, ladders, lanterns, beds
  (both halves, creative break) **[world; differential leaves_farmland_snow / attachments]**.
- ✅ Fire / soul fire, nether portal frames (`PortalShape`), copper weathering, cauldrons
  (precipitation, comparator output), precipitation tick (ice, snow layers, cauldrons).
- ✅ Drops: every block drops through C's loot engine (`BlockBehaviour::drops` default =
  `loot::world::block_drops`); the player break path passes the breaker and the block entity
  captured before removal (`player_destroy`); containers unpack their `LootTable` before
  dropping contents.
- ✅ Commands: `/setblock`, `/fill` (vanilla `BlockInput.place` + `updateNeighboursOnBlockSet`,
  all modes, `max_block_modifications`), `/tick query|rate|step|sprint|freeze|unfreeze`
  (`TickRateManager`, client `ticking_state` / `ticking_step`) **[differential uses them]**.
- ✅ Light: block code reads mc-light through `Ctx::sky_brightness` / `block_brightness`
  (D) and A's `sky_darken` (26.x `day` timeline).
- 📊 MSPT (`cargo test -p mc-server --lib -- --ignored block::bench --nocapture`, this shared
  machine, test profile): 10k redstone components (50 observer-clocked lines of 200 wires +
  repeaters, toggling every other tick): **mcrs mean 116.7 ms** (p50 215, p99 257 ms) vs
  **vanilla 65.9 ms** on the same build (`/tick query`, P50 120, P99 148 ms). A stack sampler
  shows ~50 % of the mcrs tick in the chunk-map lookup (SipHash) behind `Ctx::block_state`;
  with a fast `ChunkPos` hasher (cross-team request to D) mcrs measured 72.7 ms. Water flood
  (256 falling sources), first 100 ticks: **mcrs mean 5.7 ms** (p95 28 ms, p99 146 ms) vs
  **vanilla 4.9 ms** (P95 41 ms, P99 70 ms, `/tick query` 5 s after placing); 300 ticks: mcrs
  mean 1.8 ms. 96×96 lake drop: mean 3.3 ms, max 438 ms (first tick). Primitives: `block_state` 34.6 ns (13.7 ns with the fast hasher),
  `set_block(flags 2)` 5.1 µs, wire `block_signal` 488 ns.
- ❌ Not yet: detector rails (minecart detection, A), sculk sensors and vibrations
  (game events have no listeners), daylight detector (needs the `visual/sun_angle` timeline
  attribute), eyeblossoms
  (timeline attribute), vines / glow lichen (`MultifaceBlock`), chorus, dripleaf (big),
  scaffolding, banners / skulls / cakes / candle cakes / bells (placement + survival),
  pointed dripstone, turtle / sniffer eggs, `pushEntitiesUp` (farmland → dirt), bubble column
  entity effects and block contact damage (A), sleeping (A).
- 🟡 Known deviations (documented in the code): a player-placed kelp / vine head gets its random
  age (and a coral block its death tick) in `set_placed_by`, one step after vanilla's
  `getStateForPlacement` (placement cannot draw from the level random through `&Ctx`) — one
  extra block update to clients.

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
  FallingBlockEntity **[e2e]**. Mobs, damage/health, fall damage, projectiles: see "Gameplay A"
  below. ❌ Vehicles; fluid currents pushing non-living entities.
- ✅ Player movement validation: vanilla `handlePlayerPositionChange` with a server-side
  `Entity.move` (collisions, step 0.6), "moved wrongly" (incl. the `yDist3` quirk),
  new-collision rollback **[e2e: walking into a block is rolled back]**, floating kick (80 ticks),
  one position per client tick (reset on `ClientTickEnd` like vanilla). Fall damage from the
  client's moves: "Gameplay A". ❌ Edge back-off, elytra.

**Player actions**
- ✅ `ServerPlayerGameMode` digging state machine (destroy progress, 0.7 stop rule, delayed
  destroy, progress broadcast, 2019/2020 events) **[e2e]**; `destroyBlock` (game-master blocks,
  adventure restriction, `playerWillDestroy`, drops only with the correct tool).
- ✅ Drops: vanilla loot tables (C's engine) through `BlockBehaviour::drops` /
  `player_destroy`, with the breaking player and the block entity captured before removal
  (agent B) **[e2e: grass block → dirt]**.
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
vehicles, piglin anger, game events, the remaining mobs (A — see "Gameplay A").

### Gameplay A — entities, mob AI, physics, combat (agent A)
Files: `entity/**`, `physics/**`, `combat/**`, `game/movement.rs`, `game/tracking.rs`.
Verification: **[e2e-A]** = `tests/combat.rs` (real binary + protocol client, port 25800);
**[diff-A]** = `tests/physics_diff.rs` (official `server.jar` and mcrs side by side, same console
script, `/tick freeze` + `/tick step 1`, values read back with `/data get`; opt-in
`-- --ignored`, ports 25810–25815); **[bench-A]** = `tests/mob_bench.rs` (opt-in);
**[unit]** = unit tests. Last runs 2026-11-02 on the shared tree: `cargo test -p mc-server --lib`
182 passed; `tests/combat.rs`, `e2e.rs`, `menus.rs`, `world_pipeline.rs` pass; `gameplay.rs`
(`execute in … run tp`) and `skins_admin.rs` (`/tell`) fail in agent C's command routing, not
in gameplay-A code. (While the tree did not compile mid-session, the same tests ran on a private
snapshot: `run/gameplay-a/scripts/sync.sh`.)

**Living entities**
- ✅ `LivingState`: attributes (`AttributeMap`, modifiers, per-type base values from the jar),
  effects (durations, amplifiers, hidden effects, attribute modifiers, particles/ambient data,
  `UpdateMobEffect`/`RemoveMobEffect` for players), equipment, combat tracker + death messages,
  the entity's own random. `hurtServer` port: invulnerability window, damage type tags and
  difficulty scaling, armor/toughness, resistance, absorption, shields (blocking angle, piercing
  arrows bypass), knockback (projectiles push along their motion), hurt/damage-event packets,
  hurt/death sounds, totem of undying, death → loot (agent C's engine with victim/killer/damage
  snapshots), experience, death animation removal **[e2e-A]**.
- ✅ Environment damage: fall damage (incl. creeper swell, `fall_on` block multipliers) **[e2e-A:
  10-block fall = 7]** **[diff-A: an AI zombie falling 9 blocks: per-tick position/motion, landing,
  health, `fall_distance`, `OnGround` identical]**, drowning/air, fire/lava + extinguishing
  (vanilla fire-immune ticks: 0 for mobs, 20 for players), suffocation, void, freezing, sun
  burning (`monsters_burn` environment attribute, sky light from the day timeline).
- ✅ Movement: `travel`/`travelInAir`/fluid travel/climbing, jumping, friction, entity pushing and
  cramming; `NoAI` mobs never travel (vanilla `travel` needs `isEffectiveAi`; the decompiled
  source hides that condition, checked in the bytecode) **[diff-A]**.

**Players**
- ✅ Attack: cooldown, crits, sweeping, sprint knockback, damage events **[e2e-A]**; `FoodData`
  (exhaustion, saturation regeneration, starvation) **[e2e-A: saturation heals and costs
  saturation]**; death screen → `PERFORM_RESPAWN` → respawn at the spawn point **[e2e-A]**;
  stuck-arrow count. Shield item use is now agent C's `item::use_item` hook.
- ✅ Commands through agent C's Brigadier engine: `/effect`, `/kill`, `/summon` (NBT summons skip
  `finalizeSpawn` like vanilla), `/spawnpoint`, `/damage` (… `at`/`by`/`from`), `/xp add points`;
  management RPC `mcrs:players/effects/give|clear`, `xp`, `spawnpoint`, `kill`, `details`.

**Mob AI**
- ✅ `GoalSelector` (priorities, flags, locked flags, 2-tick re-evaluation,
  `requiresUpdateEveryTick`, `removeGoal` order), move/look/jump/body controls, sensing with the
  line-of-sight cache, `TargetingConditions`, `Default/LandRandomPos`, `PathNavigation` +
  `WalkNodeEvaluator` (ground), `WallClimberNavigation`, `getMaxFallDistance` (target/health/
  difficulty; creeper rule). Goals: float, stroll (water avoiding), look at player, random look,
  melee attack (+ zombie arms), nearest attackable target, hurt-by target (+ alert others),
  panic, avoid entity, leap at target, remove block (turtle eggs), spear use, move through
  village (logs: POI ❌), breed, tempt, follow parent, eat block, swell, ranged bow attack,
  restrict sun, flee sun.
- ✅ Mobs: zombie, husk (reinforcements, door-breaking flag, drowning conversion tracker, baby
  rules, hunger hits) **[e2e-A: chases and hits for exactly 3 on normal]**; creeper (swell, fuse,
  ignition by `#creeper_igniters`, powered radius ×2, fall swell, goats ignored) **[e2e-A:
  explodes next to the player]**; spider and cave spider (climbing, leap, light-dependent
  targeting, hard-difficulty spawn effect per group, cave spider poison, poison immunity);
  skeleton, stray, bogged, wither skeleton (bow drawing, strafing, difficulty attack interval,
  arrows with slowness/poison/fire, powder-snow conversion to strays, bogged shearing, wither
  effect, sun avoidance) **[e2e-A: the skeleton shoots the player, arrow owned by the
  skeleton]**; cow, pig, sheep, chicken (variants by biome rules, sound variants, breeding,
  baby ageing, milking, shearing + wool regrowth, egg laying, tempting).
- ✅ Projectiles and explosions: arrows (flight, block sticking + despawn, entity hits with
  crit/piercing/fire, deflection, pickup, target blocks via agent B's `target_hit`, NBT)
  **[diff-A: an arrow's whole flight until it sticks]**; `ServerExplosion` (16³ rays with the
  level random, Java `HashSet` iteration order + `Util.shuffle`, `getSeenPercent`, damage /
  knockback, mob griefing and drop-decay rules, merged drops via agent C's loot, fire,
  `ClientboundExplodePacket`) **[unit]** **[e2e-A]**; primed TNT (fuse, power 4, owner →
  `player_explosion`, chain reactions with short fuses) **[e2e-A: two chained explosions]**;
  item entities and experience orbs take explosion/fire damage.
- ✅ Natural spawning: `NaturalSpawner` (local mob caps, categories and their rules, biome
  spawners from the `natural_mob_spawns` attribute, spawn placement types and heightmaps, light
  and obstruction rules, spawn group data), despawning (instant/random distance, peaceful).
  Custom spawners ❌ (phantoms, patrols, cats, wandering traders, sieges; logged).
- 📊 **[bench-A]** 500 zombies pathfinding to a survival player at night (superflat, view/sim 6,
  this shared machine, test profile opt-level 2): mcrs **8.3 ms/tick** (idle 1.2 ms), official
  server **13.7 ms/tick** (idle 5.1 ms) with the same script; all 500 alive and the bait alive in
  both.

**Not implemented (explicit; logged once where reachable)**: (A2 has since added villagers,
iron golems, zombie villagers, endermen, slimes/magma cubes, mob item pickup, minecarts +
riding, bows — see Gameplay A2) drowned (inert), piglins/hoglins, wolves/cats and the remaining
mob types (inert, saved back unchanged); boats, horses, jockeys; crossbows, tridents, thrown
items (snowballs, eggs, ender pearls, potions); spectral arrows and the potion contents of tipped
arrows; AreaEffectCloud (creeper effect clouds); lightning (charged creepers only via NBT); other
blocks' `onExplosionHit`/`onProjectileHit` reactions and `spawnAfterBreak` (ore xp, silverfish);
enchantment effect components in combat (agent C's engine; neutral values); step sounds; water
currents pushing non-living entities.

**Known issues**: (resolved by A2) the earlier note that vanilla never ignites daylight-burning
mobs under `/tick freeze` + `/tick step` was wrong: `tests/physics_diff.rs`
`frozen_sun_burn_probe` shows vanilla igniting 12/12 zombies after 60 single steps, like mcrs.
Explosion victims are visited stored entities first, then players (vanilla: one section-ordered
list) — only matters for level-random order when several victims die and drop loot.

### Gameplay A2 — brain AI, villagers, golems, more mobs, minecarts & riding, bows (agent A2)
Modules: `entity/ai/brain/` (Brain framework), `entity/poi.rs` (POI manager + storage),
`entity/mobs/villager/` (Villager, data, gossip, trades, villager brain), `entity/mobs/golem.rs`,
`entity/mobs/neutral.rs` (NeutralMob anger), `entity/mobs/zombie_villager.rs` (+
`Variant::ZombieVillager` in `zombie.rs`), `entity/mobs/cube.rs` (slime, magma cube),
`entity/mobs/enderman.rs`, `entity/mobs/pickup.rs`, `entity/mobs/killed.rs` (`killedEntity`),
`entity/types/minecart.rs`, `entity/riding.rs`, `entity/projectiles.rs`, `entity/spawn/util.rs`,
`entity/living/sleep.rs`, `entity/dismount.rs`. Tests (opt-in, launch the official server and/or
mcrs; harness `tests/a2_common/`, run with `--ignored --test-threads=1`): `tests/villager.rs`,
`tests/mobs_a2.rs`, `tests/vehicles.rs`, `tests/riding_e2e.rs`, `tests/villager_bench.rs`; unit
tests in the modules.
- ✅ Brain framework: memories with TTLs + NBT (`Brain.memories`), sensors with randomized
  periods, activities with requirements / erase-on-exit, priority-ordered behaviours in Java
  `HashMap` bucket order (Activity hash = `String.hashCode`), `OneShot`/`Gate`/`RunOne` with
  `ShufflingList`, schedules from the `villager_schedule` timelines **[unit]**.
- ✅ POIs: `PoiManager` (sections, Java `HashSet` order, tickets, `sectionsToVillage`, consistency
  check on chunk load, block-change hook), vanilla `poi/` region storage **[unit]**.
- ✅ Villagers: professions from job sites (acquire → walk → claim → profession), beds (home),
  meeting points, schedules (work / meet / rest / idle / play for babies), sleeping in beds,
  gossip (decay, transfer, reputation), food sharing / inventory, farmers (harvest, plant,
  bonemeal), breeding, panic, golem summoning, trades generated from the `trade_set` data with the
  per-world random sequences, restocking, levelling, special prices **[diff-A2:
  `job_site_and_bed_claiming_match_vanilla` — profession, job-site and home memories and the
  librarian's generated offers identical to vanilla]**.
- ✅ Iron golems: vanilla goal set (melee with knock-up, move towards target, back to village,
  village stroll, offer flower, defend village vs. players with reputation ≤ −100, hurt-by,
  angry-at players, enemies), NeutralMob anger (`anger_end_time` / `angry_at`), iron-ingot repair,
  crackiness sounds, spawn obstruction rule **[diff-A2:
  `villagers_summon_a_golem_that_kills_the_zombie` — same outcome in both servers]**.
- ✅ Zombie villagers: random profession at construction, villager data / gossips / offers / xp,
  golden-apple cure under weakness (strength, conversion time, iron bars / beds speed-up),
  `finishConversion` (preserved bound items, `ZOMBIE_VILLAGER_CURED` reputation, nausea, level
  events 1026 / 1027); villagers killed by any zombie on normal (50 %) / hard become zombie
  villagers through the new `killedEntity` hook **[diff-A2:
  `zombie_villager_infection_and_cure_match_vanilla`]**.
- ✅ Slimes / magma cubes (26.3 `AbstractCubeMob`): sizes (health, speed, attack, armor, xp),
  the cube move control (hops, aggressive jump delay), attack / random-direction / float /
  keep-jumping goals, contact damage to players and pushing iron golems, splitting into 2–4
  half-size cubes on death, spawn sizes, magma cube lava jumps **[diff-A2:
  `cube_mob_sizes_and_splitting_match_vanilla` — attributes, health, children's state]**.
- ✅ Endermen: stare aggression (`isLookingAtMe`, gaze-disguise heads), freeze when looked at,
  random / towards-target teleports (`randomTeleport`, `#enderman_does_not_teleport_to`, not onto
  water), projectile dodging (64 attempts, no damage), daylight and water teleports, water
  sensitivity (drown damage in water / rain), block carrying (take / place goals, carried block
  drops with a silk-touch axe), NeutralMob anger, attacking speed modifier, creepy / stared-at
  flags **[diff-A2: `enderman_teleports_match_vanilla` — arrow dodge, water damage + teleport,
  carried-block NBT]**.
- ✅ Minecarts (26.3 default `OldMinecartBehavior`): rail following (straight, curves, slopes),
  powered / unpowered powered rails (boost, halt, kick-start from a solid block), activator rails,
  off-rail movement, water slowdown, minecart-minecart pushing, picking up mobs, damage and
  breaking, rotation / flipping **[diff-A2: `minecart_track_matches_vanilla` — 60 ticks of
  Pos / Motion across straight rails, a powered rail on a redstone block and a slope: 120 values,
  0 mismatches]**.
- ✅ Riding: `startRiding` / `stopRiding` / `ejectPassengers` for players and mobs,
  `SetPassengers` sync (changes + tracking pairing), passengers tick after their vehicle
  (`tickPassenger`, `positionRider` with the vanilla attachment points), players only turn while
  riding, dismount by sneaking (minecart DismountHelper offsets), minecart pushes from the
  rider's input (`getLastClientMoveIntent`) **[e2e-A2: `ride_a_minecart_end_to_end` — mount by
  interact, forward input moves the cart, sneak dismount + teleport]**.
- ✅ Bows: `BowItem.use` / `releaseUsing` (power curve, critical at full draw, `getProjectile`
  order, `useAmmo` with infinity / infinite materials → intangible creative-only arrows,
  durability, sound with the level random, `minecraft:used` stat) firing agent A's arrow
  (`shoot_arrow_from_player` is the spawn API for other weapons) **[unit]** **[e2e-A2:
  `shoot_a_bow_end_to_end`]**.
- ✅ Mob item pickup (`wantsToPickUp/pickUpItem/equipItemIfPossible`, armour / weapon comparison,
  drop chances, guaranteed drops, zombie glow-ink-sac / egg rules); `Entity.killedEntity`
  (player `minecraft:killed` stat, zombie conversions).
- ✅ Fixed (A's entities): block states in entity NBT (`FallingBlock.BlockState`,
  `PrimedTnt.block_state`, `AbstractArrow.inBlockState`, `Enderman.carriedBlockState`,
  `Minecart.DisplayState`) now use the 26.3 `BlockState.CODEC` (`"id"` string for default states,
  else `{id, properties}`; `entity::persist::block_state_tag`), verified against the official
  server; the old `{Name, Properties}` form is still read. The earlier Gameplay A note about
  daylight burning under `/tick freeze` was wrong (see A's Known issues).
- 📊 **[bench-A2]** `tests/villager_bench.rs`: 200 villagers with 40 job sites and 40 beds,
  daytime, after a 30 s warm-up (this shared machine, test profile, mcrs `--threads 2`):
  mcrs **9.10 ms/tick** (idle 1.00), official server **10.50 ms/tick** (idle 4.50). The cost
  attributable to the villagers is higher in mcrs (+8.1 ms vs +6.0 ms): brain sensors / POI
  queries are not optimized yet.
- ❌ Not done: boats (needs `ServerboundMoveVehicle` / `PaddleBoat` in mc-protocol and the
  vehicle-move validation), horses, jockeys; crossbows, tridents, thrown items, fishing bobbers;
  drowned, piglins / hoglins, wolves / cats; lightning bolts, area-effect clouds, block reactions
  to arrows / explosions; wandering traders; villager composting (26.3 compostable component);
  cartographer trades with `minecraft:villager/variant` predicates (C's predicate engine);
  the `cured_zombie_villager` / `started_riding` advancement
  triggers (C2); minecart variants (chest, furnace, hopper, TNT, command block, spawner) stay
  inert.
- Known issues: the opt-in differential tests are timing based (`tick step` + sleeps); on a
  heavily loaded machine a run can show transient mismatches — rerun with
  `--test-threads=1`. In `enderman_teleports_match_vanilla` the official server's arrow-dodging
  NoAI enderman sometimes ends at 39/40 health (≈1 run in 4; mcrs always 40): one point of
  damage of unknown source after its teleport, not investigated yet (the test only checks that
  the arrow did no damage).

### Gameplay C — items, inventories, crafting, recipes, loot, commands, advancements (agent C)
Modules: `item/` (+`json_nbt`, `resources`), `menu/` (+`crafting`), `loot/`, `recipe/`, `predicate/`,
`enchant/`, `command/` (reader, SNBT, NBT paths, scoreboard, storage), `advancement/` (stats, recipe
book). Oracle: `crates/mc-server/tools/oracle-c/` (`GameplayOracle.java` runs the official 26.3
server in-process; `run.sh`, outputs in `run/gameplay-c/`, port 25840; regeneration steps in its
`README.md`). Differentials: `cargo test -p mc-server --lib -- --include-ignored differential`.

- ✅ **Reloadable resources** (`item/resources.rs`): item/enchantment tags, the 43 enchantments
  (registry order), 1447 loot tables, predicates, item modifiers, context int/float providers,
  2042 recipes, all from the data pack; installed in `Game::new` (hook), `resources::get()`.
  🟡 Only the vanilla source is loaded (world `datapacks/` not yet); `/reload` ❌.
- ✅ **Loot engine** (`loot/`): tables, pools (rolls/bonus rolls/luck), all 9 entry types except
  `slots`, composite entries with vanilla modifier wrapping order, 26.3 `modifier`/`condition`
  holders (inline, references, inline sequences), all 20 condition types
  (`environment_attribute_check` → explicit unimplemented/false), all context int/float providers
  (exact `ArithmeticException` → 0 semantics; `environment_attribute` unimplemented), 30 of 45
  functions (the 15 others — maps, profiles, banners, fireworks, books, attributes, tooltips,
  contents — parse and log `unimplemented`, item unchanged), `createStackSplitter`,
  `LootTable.fill` (shuffle/split), per-world `RandomSequences` (`data/minecraft/random_sequences.dat`),
  block-entity `collectComponents`. **Verified: differential vs the official server — 23,655 /
  23,655 cases equal, 1381 / 1381 tables** (all block tables × up to 4 states × 6 tools × 2 seeds
  + explosion decay; all summonable entity tables × {no killer, killer, looting III} × on fire;
  chest tables generation + 27-slot fill; fishing) — `loot::tests::diff`, NBT-exact.
- ✅ **Predicates** (`predicate/`): item (exact components + `damage`, `enchantments`,
  `stored_enchantments`, `potion_contents` (potions), `custom_data`, `jukebox_playable`, `trim`,
  any-component), block/state (enum ordinals, int/bool ranges), fluid, location (biome via
  `BiomeManager` zoom, dimension, smokey, block/fluid, can_see_sky), entity (type, location,
  stepping_on, movement_affected_by, distance, movement, flags, equipment, nbt, components,
  vehicle/passenger, team, player level/food/gamemode, sheep, cube mob, periodic tick, entity
  tags), damage source. Unsupported parts evaluate false + `unimplemented:` log: light (no
  block light yet), structures, mob effects, raider, lightning, fishing hook, targeted entity,
  player stats/recipes/advancements/looking_at, container/bundle/firework/book/attribute item
  predicates.
- ✅ **Enchantments** (`enchant/`): registry, `LevelBasedValue`, `getItemEnchantmentLevel`,
  slot-based entity level, `selectEnchantment`/`enchantItem`/`getEnchantmentCost`,
  compatibility, upgrade/set (verified through the loot differential: enchant_randomly /
  enchant_with_levels outputs match). Effect components are kept as JSON for combat (A).
- ✅ **Recipes** (`recipe/`): shaped (shrink, mirror, symmetry), shapeless (bipartite matching =
  `canCraft`), transmute, dye (`applyDyes` incl. the int-division quirk), imbue, decorated pot,
  banner duplicate, book cloning, repair item (curses), shield decoration, firework rocket/star/
  fade, cooking (4 types), stonecutting, smithing transform/trim, brewing (parsed only), id order
  + `getRecipeFor`, remainders. `map_extending` → no match + unimplemented (map data). **Verified:
  differential — 8,227 / 8,227 crafting inputs equal (recipe id, assembled result NBT,
  remainders) over all 1,266 crafting recipes** (`recipe::tests::diff`). Cooking/stonecutting/
  smithing lookups: unit-level only so far.
- ✅ **Crafting in menus**: inventory 2×2 and crafting table 3×3 (`menu/crafting.rs`, block
  binding `CraftingTableBlock`): vanilla `slotChangedCraftingGrid` (immediate `ContainerSetSlot`
  with state id on every grid change), `limited_crafting`, `ResultSlot` take/remove-all/
  quick-craft/swap with remainders, `onTake` now called on every vanilla path (PICKUP, SWAP,
  THROW, PICKUP_ALL, QUICK_MOVE), `CraftingMenu.quickMoveStack`, grid returned on close.
  Ported, unit-compiled; e2e ❌ yet.
- ✅ **Containers with loot tables** unpack on open (`menu::chest::open_menu` → vanilla
  `unpackLootTable`, both halves of a double chest).
- 🟡 Stats (`world/stats/<uuid>.json`, vanilla format; crafted + interact_with_crafting_table
  counted; `AwardStats` packet ❌), recipe book (player NBT `recipeBook`, crafted recipes
  unlocked; recipe book packets ❌).
- ✅ **Commands — parsing** (`command/`): the full vanilla tree generated from the official
  server's live dispatcher (`tools/oracle-c/run.sh tree` → `gen_commands.py` → `tree_gen.rs`,
  2467 nodes, Brigadier child order, per-node permission levels); Brigadier `parseNodes` /
  `getRelevantNodes` / result ordering, redirects (`execute … run`), `getParseException` +
  `ContextChain.tryFlatten`, vanilla failure output (red message + gray context line with
  `command.context.here`). All 60 argument types of the tree parse like vanilla: numbers with
  bounds, strings, entity selectors (all options with `InvertableSetOptionState`/set-once rules,
  `EntityArgument`'s cursor-0 errors), game profiles, score holders, coordinates (world, relative,
  local `^`), block states/predicates (`BlockStateParser`), item stacks (`ItemParser`) and item
  predicates (packrat `ComponentPredicateParser` grammar with longest-error collection), SNBT,
  NBT paths, components/styles (loosely validated), messages with selectors, resources /
  resource-or-tag (existence checked), loot table/predicate/modifier holders (ids looked up, inline
  values decoded with the loot parsers), time, ranges, slots, colours, operations, uuids, …
  **Verified: differential vs the official server's dispatcher (console source) — 5,994 / 6,026
  generated command lines (99.5%) give the same result: success, or the same translation key,
  arguments and cursor** (corpus: one valid line per executable path of the tree + invalid-value,
  truncation, literal-typo and trailing-text mutations; `command::tests::command_parse_differential`).
  The 32 differences: SNBT syntax errors (mcrs's SNBT reader is hand-written, vanilla uses the
  packrat `SnbtGrammar`; same accept/reject decisions in the corpus but different error
  key/position, 15), and codec error *texts* inside `argument.component.invalid` (13) /
  `argument.resource_or_id.failed_to_parse` (4) (same key and cursor, message differs).
- ✅ **Commands — execution** (`command/exec.rs`, `cmds*.rs`): the redirect chain runs per source
  with vanilla fork semantics (errors silent once forked). `/execute`: `as`, `at`, `positioned`
  (pos, `as`), `rotated` (rot, `as`), `facing` (pos, `entity … eyes|feet`), `align`, `anchored`,
  `in`, `on vehicle|passengers|controller`, `if|unless` `entity|score (matches, < <= = > >=)|block|
  blocks|data|predicate|dimension|loaded|items entity|biome` (also as the final stage with
  vanilla pass/fail messages), `store result|success score|storage`, `run`. Selectors evaluate
  over players and level entities (type/tags/name/team/scores/nbt/predicate/level/gamemode/
  rotation/distance/volume, sort + limit). Implemented commands (vanilla messages): `say`, `me`,
  `msg/tell/w`, `teammsg/tm`, `tellraw`, `seed`, `help` (Brigadier smart usage), `gamemode`,
  `defaultgamemode`, `give` (leftovers dropped), `clear` (item predicates), `xp` (query, levels,
  set points), `tag`, `scoreboard` (objectives add/remove/list/setdisplay/modify; players
  set/add/remove/reset/get/list/enable/operation), `team` (add/remove/empty/join/leave/list/
  modify), `trigger`, `data` (get/merge/modify/remove on storage; get on entities and block
  entities), `random` (value/roll/reset), `weather`, `enchant`, `loot` (sources `loot`/`kill`/
  `mine`/`fish` through the loot engine, targets `give`/`spawn`; `insert`/`replace` ❌),
  `recipe give|take` (recipe book state; packets ❌); `stop`, `save-*`, `op/deop`,
  `kick`, `ban*/pardon*`, `whitelist`, `list`, `difficulty`, `time`, `gamerule`, `teleport/tp`
  run the older string implementations after vanilla parsing; `setblock`/`fill`/`tick` call agent
  B's `block/commands.rs`. Every other vanilla command parses fully and then answers
  "not implemented yet in mcrs: /<name>". Commands packet = the generated tree filtered by
  permission (+ `/skin`); tab completion (`command/suggest.rs`, hook in `handlers.rs`): literals,
  selectors/player names, objectives, teams, item/block/registry ids, loot ids. **Verified:**
  `command::tests::execute_chains_scoreboard_and_storage` and `loot_command_spawns_items` (real
  `Game` via B's testkit), selector
  /block/item/SNBT/NBT-path unit tests, client-style decoding of the whole packet.
  Gaps: scoreboard/team/title/bossbar packets are not in mc-protocol (scores and teams are
  server-side only); `execute store` into block/entity NBT and bossbars, `execute summon`,
  `positioned over`, `on` (attacker/owner/target/…), selector `advancements=`, entity NBT writes
  (`data merge entity`), `/function` + macros, `/reload`, `/item`, `/kill`, `/summon`,
  `/effect`, `/attribute`, `/damage`, … (explicit not-implemented answers). Player command tags are
  kept in memory (`command::player_tags`; not yet in player data).
- ✅ **Furnace-family cooking logic** (`recipe/furnace.rs`, for agent B's block entities): a
  data-level port of `AbstractFurnaceBlockEntity.serverTick` (lighting, fuel consumption with
  remainders, `canBurn`/`burn` incl. wet sponge → water bucket, the int-division
  `completionRatio` quirk, cooking time / speed multiplier), fuel from the 26.3
  `minecraft:cooking_fuel` component resolved through the data-driven context providers
  (`cooking/time_*`, `cooking/speed_*`), `getTotalCookTime`, recipe XP rounding, NBT keys.
  Verified: `recipe::tests::furnace_smelts_with_coal` (coal = 1600 ticks, 200-tick smelts on a
  real level). The furnace menu + block entity wiring is B's/mine still to do (❌ menu).
- Menus, item use, recipe book, advancements, functions: see "Gameplay C2" below.

#### Gameplay C2 — menus, item use, recipe book, advancements, functions (agent C2, continuing C)
Verification legend: **[diff]** = differential against the official 26.3 server through
`tools/oracle-c` (`GameplayOracle menus | decode-recipes | decode-advancements`, outputs in
`run/gameplay-c/`); **[e2e]** = `crates/mc-server/tests/menus.rs` (real binary + protocol test
client, port 25841, one world; ~50 s); **[unit]** = module tests.

- ✅ **Menu core** (`menu/mod.rs`, `click.rs`): every vanilla menu type, data slots
  (`ContainerSetData` on open and in `broadcastChanges`), per-menu state, slot kinds (result
  containers take the whole stack, furnace/brewing/beacon/lapis/smithing/loom/cartography/
  shulker/crafter `mayPlace` rules, anvil `mayPickup`), `slotsChanged` hooks, vanilla
  `broadcastChanges()` calls inside `createResult`/`slotsChanged`, `clickMenuButton`
  (`ContainerButtonClick`), `removed()` per menu (clearContainer / beacon drop),
  `stillValid` per block, `canTakeItemForPickAll` overrides, `quickMoveStack` of every menu.
  Serverbound packets added to mc-protocol: RenameItem, SelectTrade, SetBeacon, PlaceRecipe,
  RecipeBookChangeSettings, RecipeBookSeenRecipe, ContainerSlotStateChanged, SelectBundleItem,
  SeenAdvancements, EditBook (`menu/packets.rs` handles them).
  Comparator helper for B: `menu::redstone_signal_from_container` / `_from_block_entity` **[unit]**.
- ✅ **Anvil** (`combiner.rs`): `createResult` as a pure function (repair with materials,
  combining, book enchanting, incompatibility price, 40-level cap, rename/remove name, repair
  cost progression), `setItemName` (filterText, 50 chars), `onTake` (levels, addition use, 12 %
  damage → chipped/damaged/destroyed, level events) **[diff 1310/1310 cases equal: cost +
  result NBT; every enchantment × 3 levels as books on 8 targets, book+book, conflicts, renames
  incl. blank/§/51 chars, material repairs, stacked input, creative cap] [e2e rename: cost 1,
  level paid, named sword]**. **Smithing**: recipe lookup, `hasRecipeError`, property-set slot
  filters, onTake (stats, recipe award) — ported.
- ✅ **Enchanting table** (`enchanting.rs`): bookshelf offsets/transmitters, seeded costs
  (`RandomSource.setSeed(seed)`), clue pick, book list removal, `clickMenuButton` (lapis, levels,
  `onEnchantmentPerformed` seed reroll from the player random, stat, sound) **[diff 841/841
  offers equal: costs, clues, level clues and the full enchantment lists of all three slots for
  12 items × 10 seeds × 7 bookshelf counts] [e2e: offers for seed 0 equal the computed ones,
  1 lapis + 1 level paid]**. The seed is `XpSeed` in the player NBT (0 for a new player and
  randomised on load, like vanilla).
- ✅ **Grindstone** **[diff 9/9]**, **stonecutter** (recipe list in vanilla id order, button
  selection, take/quick-move incl. drop of leftovers), **loom** (patterns from `#no_item_required`
  / `provides_banner_patterns`, 6-layer limit), **cartography table** (map saved data ❌ → no
  results, see maps) — ported.
- ✅ **Furnaces** (`recipe/furnace.rs` `FurnaceBlockEntity` + `menu/furnace.rs`): ticking via
  C's `server_tick`, `setItem` cook-time reset, `RecipesUsed`, `speed_multiplier`, lit state,
  XP pop on take and on removal, fuel/bucket slot rules, quick move by property sets **[e2e:
  raw gold + coal smelt with `/tick sprint`, data slots 1600/200, XP orb]**.
- ✅ **Brewing** (`recipe/brewing.rs`): 26.3 data-driven `minecraft:brewing` recipes (280,
  `PotionIngredient` with potion holder sets), `brewing_fuel` component (uses/speed providers),
  `BrewingStandBlockEntity` tick/`doBrew`/bottle properties, menu with potion/ingredient/fuel
  slots and the `brewed_potion` trigger **[unit] [e2e: water + nether wart → awkward]**.
- ✅ **Beacon** (`menu/beacon.rs`): `BeaconBlockEntity` (beam check through
  `light_block`/bedrock, pyramid levels every 80 ticks, effects via A's `add_effect_to`, sounds,
  `construct_beacon`), menu with payment slot and `SetBeacon` validation (invalid → disconnect)
  **[unit validateEffects]**. Beam colours are not computed (clients do it).
- ✅ **Containers** (`menu/container.rs`): `ItemsBlockEntity` for barrel / shulker box / hopper /
  dispenser / dropper (`Items`), menus, barrel `open` + sounds, shulker block events + sounds,
  shulker contents kept on removal (loot table drops them), lock predicates (`can_unlock`).
  **Crafter**: block entity data (disabled slots, triggered, crafting ticks), menu, slot state
  packet, preview result. **Lectern**: `Book`/`Page`, page buttons + redstone pulse, take book,
  placing a book. Hopper transfer, dispensing and crafter crafting: see **Gameplay leftovers**.
  ❌ Shulker lid animation (block-side, agent B), barrel/shulker opener recheck ticks.
- ✅ **Item use** (`item/use_item.rs`): `handleUseItem`, `useItem`, start/update/complete/release/
  stop using for players (state kept in sync with A's `using_item`), consumables (food via A's
  `FoodData`, potions incl. instant health/damage/saturation, stews, consume effects,
  `use_remainder`, `use_cooldown`, `used` stat, sounds), equipment swap (armor, elytra, ...),
  shields, spyglass, goat horns, written/writable books (`OpenBook`), knowledge books
  **[e2e golden apple: effects applied, one eaten] [unit durations, potion table]**.
  ❌ (explicit `unimplemented:` once, item not consumed): bows, crossbows, tridents, snowballs,
  eggs, ender pearls/eyes, splash/lingering potions, XP bottles, fireworks, wind charges, fishing
  rods (no projectile entities yet — A), boats, empty maps, bundles, carrot-on-a-stick, debug
  stick; leads; consume particles. Buckets / bottles, `useOn` of non-block items and name tags:
  see **Gameplay leftovers**.
- ✅ **Recipe book packets**: `UpdateRecipes` (all 9 property sets + the 351 stonecutter entries)
  **[diff: decoded by vanilla's `ClientboundUpdateRecipesPacket.STREAM_CODEC`, 9/9 sets and
  351/351 entries equal, no trailing bytes]**, `RecipeBookSettings` on join and
  `RecipeBookChangeSettings` persisted. ❌ Recipe displays: `RecipeBookAdd` is sent empty
  (replace), `PlaceRecipe` / ghost recipes and seen-recipe ignored (logged).
- ✅ **Advancements** (`advancement/tree.rs`, `progress.rs`, `triggers.rs`): all 1866 vanilla
  advancements (registry id order, parents first), criteria for 25 trigger types (2026-11-02,
  incl. the block-use and `villager_trade` triggers added by gameplay leftovers)
  (`inventory_changed` via vanilla `lastSlots`, `recipe_unlocked`, `recipe_crafted`,
  `crafter_recipe_crafted`, `consume_item`, `enchanted_item`, `brewed_potion`,
  `construct_beacon`, `changed_dimension`, `player_killed_entity` (hook for A), `filled_bucket`,
  `used_totem`, `location`, `tick`, `impossible`, …; the 31 other types used by vanilla
  advancements are listed once at load and never granted), `TreeNodePosition` layout, visibility (`AdvancementVisibilityEvaluator`),
  `UpdateAdvancements` flushed per tick, chat announcements (`show_advancement_messages`),
  rewards (xp, recipes, loot; functions ❌), `world/advancements/<uuid>.json` in vanilla's format
  **[diff: all 1866 advancements decoded by vanilla's codec equal the server's (parent,
  requirements, display, telemetry); positions x 1866/1866, y 1751/1866 (vanilla orders siblings
  by identity hash, so its own y varies between runs); nothing visible for a new player, as in
  vanilla] [e2e: "Isn't It Iron Pick?", "Enchanter", story/root saved as done]**. `/advancement
  grant|revoke only|from|until|through|everything` (+ criterion) with vanilla messages.
  ❌ `AwardStats` packet (stats are counted and saved), `SelectAdvancementsTab`.
- ✅ **Data-pack functions** (`command/functions.rs`): `.mcfunction` loading (continuations,
  comments, `$` macro lines), function tags (`replace`, nested tags, `required`),
  `/function <id|#tag> [arguments | with entity|block|storage [path]]`, macro errors,
  `max_command_sequence_length`, `#minecraft:load` (startup and after `/reload`) and
  `#minecraft:tick` **[unit] [e2e: load tag set a score; macro function ran]**. World data packs
  (`world/datapacks`, auto-enabled like vanilla) are now loaded for agent C's resources (loot,
  recipes, advancements, functions); `/reload` reloads them and resends recipes. Differences:
  lines are parsed when run (vanilla parses at load), `/return` ❌, registries/tags still vanilla.
- ✅ Commands added: `/title` (title/subtitle/actionbar/times/clear/reset), `/playsound` (direct
  sound events, min volume), `/reload`, `/function`, `/advancement`. Fixed: alias redirects
  (`/xp`, `/tp`, `/tell`, `/w`, `/tm` answered "not implemented"), `/experience add|set` argument
  name, `/data … block` argument names (26.3 `target`/`source`), `/clear … 0` (count only),
  `execute in <dim> run tp|teleport …` (now through the dimension hook when the source level
  differs), `/say` `/me` `/msg` `/tell` `/w` send vanilla's `say_command` / `emote_command` /
  `msg_command_incoming|outgoing` chat types (disguised chat, like player chat) instead of
  system messages **[e2e: tests/gameplay.rs nether teleport, tests/skins_admin.rs console tell,
  tests/menus.rs macro `say`]**.
- 🟡 Maps: `item/maps.rs` answers no saved data (cartography results ❌, lock/scale ❌).
- ❌ Still open from the C2 brief: bundles, recipe displays/ghost recipes, AwardStats, `/item`, `/particle`,
  `/bossbar`, `/worldborder`, `/schedule`, `/forceload`, `/summon`/`/kill`/`/effect`/`/damage` are
  A's (`combat/commands.rs`), `/attribute`, `/ride`, `/spreadplayers`, `execute summon|positioned
  over|on <relation>|store block/entity/bossbar`, scoreboard/team display packets, persisted
  player command tags.
- Fixed for everyone: `Level::put_back_block_entity` dropped a ticking block entity that changed
  its own block state (furnace `lit`) in favour of the fresh one `set_block` created; it now
  replaces it (vanilla keeps the object).

### Gameplay leftovers — item interactions, portals, trees, trading, hoppers / dispensers / crafters
Verification: **[diff-interact]** = `tests/interact_diff.rs` (`cargo test -p mc-server --test
interact_diff -- --ignored --nocapture --test-threads=1`, ports 25900–25903): the same scripted
protocol-client actions on the official 26.3 server and on mcrs, comparing held item, health,
position and every block state of the scenario box after each step. **[diff-containers]** =
`tests/container_diff.rs` (ports 25904–25905): `/tick freeze` + `/tick step 1`, `Items` of 24
containers, hopper `TransferCooldown` and crafter `crafting_ticks_remaining` / `triggered`
compared after every tick. **[world]** = in-process `TestWorld` unit tests. Runs of 2026-11-02.
- ✅ **`useOn` of non-block items** (`item/use_on.rs`, wired from `ServerPlayerGameMode.useItemOn`):
  hoe tilling / shovel paths / axe stripping, scraping and wax removal through the 26.3
  data-driven `block_transformer` registry (rule-based + copy-properties providers, block
  predicates, `pop_resource` drops), honeycomb waxing, flint and steel (fire, candles / campfires
  / candle cakes, portal lighting), fire charges, shears (growing plant heads → max age), water
  bottles on dirt → mud,
  compasses on lodestones, bone meal (B's `BoneMealItem.useOn`), item damage + break stat,
  `item_used_on_block` / `placed_block` / `default_block_use` / `any_block_use` triggers
  **[diff-interact: 25 steps — hoe, shovel, axe, honeycomb, flint and steel, portal lighting, fire
  charge, mud, buckets, waterlogging, bottles, powder snow — held item / health / position equal,
  1560/1560 block states equal]**. ❌ Adventure-mode `can_place_on` (refused, logged).
- ✅ **Buckets and bottles** (`item/bucket.rs`): `BucketItem.use` with the fluid-aware raycast
  (`ClipContext.Fluid.SOURCE_ONLY` / `NONE`), `BucketPickup` / `LiquidBlockContainer` /
  waterlogging, lava / water / powder snow, nether water evaporation, milk, fish / axolotl /
  tadpole buckets (entities spawn; mobs mcrs does not simulate stay inert), `filled_bucket`
  trigger, glass bottles (water, dragon's breath ❌) **[diff-interact; world]**.
- ✅ **Nether portals** (`entity/portal.rs`): `setAsInsidePortal` / `PortalProcessor` (transition
  time, cooldowns), `NetherPortalBlock.getPortalDestination` (scale, world border clamp),
  `PortalForcer` POI search (`spiralAround` order **[unit]**) and `createPortal`,
  `getLargestRectangleAround` **[unit]**, relative position / collision-free exit, the
  `changed_dimension` trigger; players (respawn flow) and non-player entities (re-created in the
  destination level) **[world: overworld → nether → overworld round trip, portal created and
  re-used]**; End portal into the End with the obsidian platform. 🟡 Deviations: the destination
  is loaded through a temporary forced area instead of vanilla's PORTAL ticket; the exit search
  takes the lowest free height of the column (vanilla: closest free point). ❌ End exit portal
  (credits + respawn), entities with passengers / vehicles (logged).
- ✅ **Trees, huge mushrooms, fungi, azaleas** (`block/tree.rs`): `TreeGrower` (weighted
  variants, 2×2 mega trees, `canGrow` level-random draw, minimum-height build limit) placing the
  real mc-worldgen configured features on the live level through a record-and-replay region
  adapter (3×3 chunk snapshot → feature → write log replayed with vanilla flags)
  **[world: oak, dark oak 2×2, huge mushroom, planted crimson fungus]**.
- ✅ **Name tags** (`item/entity_interact.rs`, `Entity.interact` order: important interactions,
  name tag, `mobInteract`) with `CustomName` persisted and display names carrying the
  `show_entity` hover + insertion like vanilla **[world]**. ❌ Leads (logged), spawn eggs on
  mobs (offspring, logged).
- ✅ **Villager trading** (`menu/merchant.rs`): `MerchantMenu` (payment slots, result slot,
  `SelectTrade` auto-fill, quick move, XP / level-up handling, `MerchantOffers` packet, trade
  stats, `villager_trade` trigger), opened from A2's villagers **[diff-interact: `trading_
  matches_vanilla` — OpenScreen (title with show_entity hover), MerchantOffers byte-identical,
  inventories equal after SelectTrade and close]**. ❌ Wandering traders (not spawned).
- ✅ **Hoppers** (`block_entity/hopper.rs`): `HopperBlockEntity` push / pull / cooldowns
  (hopper-to-hopper skip tick), the vanilla `Container` view (double chests, worldly containers
  — furnaces, brewing stands, shulker boxes, composters —, crafter `canPlaceItem`), item
  entities above (`suckInItems`) and in the bowl (`HopperBlock.entityInside`), enabled state.
  **Dispensers / droppers** (`block/dispenser.rs`): trigger → 4-tick delay, `getRandomSlot`,
  droppers into containers, `DefaultDispenseItemBehavior` spread; behaviours: buckets (fill /
  empty), bone meal, flint and steel, TNT, arrows, honeycomb, glass bottles, water potions
  (mud), glowstone (respawn anchors). **Crafters** (`block/crafter.rs`): rising-edge trigger,
  `dispenseFrom` (recipe, remainders, one-at-a-time into crafters, `crafting` state 6 ticks,
  `crafter_recipe_crafted` for players within 8.5 blocks). **Composter** (`behaviours/
  composter.rs`, 26.3 `compostable` component) **[diff-containers: 61 tick snapshots, 136
  distinct container states — chest→hopper chains, furnace / brewing-stand faces, double chest,
  dropper, dispenser water bucket, two crafters (crafting tables; cake + 3 buckets) — all equal]
  [world: hopper chain + composter, bowl pickup, crafter]**. ❌ Dispensing projectiles, potions,
  fireworks, fire / wind charges, XP bottles, boats, minecarts, shulker boxes, pumpkins / skulls,
  shears, armor, spawn eggs, saddles / harnesses, brushes, glass bottles into beehives,
  fish buckets (all logged, event 1001, item kept); hopper minecarts; jukeboxes / chiseled
  bookshelves / decorated pots as hopper containers.
- ✅ **Block effects on entities**: item entities now run `applyEffectsFromBlocks` (lava / fire
  burn them, portals, hopper bowls); `BaseFireBlock.entityInside` (clear freeze, `fireIgnite`
  with the player's 20-tick grace, `inFire` damage 1 / 2) for entities and players; the inside
  test uses vanilla's `getEntityInsideCollisionShape` (full block unless cauldrons / end portal /
  tripwire / powder snow) instead of the outline **[world: player ignites and is hurt, a log
  burns]**. 🟡 `checkInsideBlocks` still visits the swept box at once (vanilla: per movement
  step).
- Fixed: `/data get … <path>` printed the non-vanilla `commands.data.get` key (now
  `commands.data.{block|entity|storage}.query`, block positions as three arguments; scaled gets
  use `commands.data.<kind>.get` with Java `%.2f` HALF_UP); `Mth.floor` overflow wraps like Java;
  `Player` boarding cooldown was never decremented.
- Open question: vanilla sometimes ignites the non-moving protocol test client around the
  lava / fire steps (once 1.3 blocks above lava; not reproduced by mcrs, not deterministic between
  runs). `interactions_match_vanilla` therefore runs the lava step in creative and gives the
  tester fire resistance; fire damage to players is checked by the world test instead.
- Remaining items of this brief moved to **Gameplay leftovers 2** below (what is done there,
  what is still open).

### Gameplay leftovers 2 — projectiles, crossbows, fireworks, elytra, recipe book, teleport (gameplay leftovers 2)
Verification: **[diff-proj]** = `tests/projectile_diff.rs` (`cargo test -p mc-server --test
projectile_diff -- --ignored --nocapture --test-threads=1`, ports 25920–25923, worlds in
`run/gameplay-l2/`): `thrown_projectiles_match_vanilla` (frozen ticks, NBT summons with fixed
motion, `Pos`/`Motion` after every `tick step 1`, then effects / health / cloud state) and
`player_throws_match_vanilla` (protocol client: item use, charge / release, inventories and
durability); **[diff-fixes]** = `tests/client_fixes_diff.rs` (ports 25925–25926);
**[oracle]** = `tools/oracle-c/run.sh decode-recipe-book` (vanilla's own codec + `RecipeManager`).
Runs of 2026-11-02.
- ✅ **Thrown items** (`entity/types/thrown.rs` on the new `entity/types/projectile.rs` core:
  owner by UUID, leaving the owner, `shoot` / `shootFromRotation`, move-vector hit scan with
  `computeMargin`, `#deflects_projectiles` deflection, non-living `baseTick` with fluid currents
  and splash draws): snowballs (3 damage to blazes), eggs (1/8 chicken, 1/32 four, item
  `chicken/variant`, baby + `findFreePosition`-exact `fudgePositionAfterSizeChange`), ender
  pearls (teleport to the start-of-tick position, 5 `ender_pearl` damage, endermite roll,
  portal cooldown, owners in another dimension → dimension change, `ender_pearls_vanish_on_death`),
  experience bottles (3–11 xp, `awardWithDirection` + `unstuckIfPossible`), splash potions
  (distance-scaled durations / instant effects with the potion-relative knockback, water:
  hurts water-sensitive mobs, extinguishes, douses fire / candles / campfires) and lingering
  potions → **area effect clouds** (`entity/types/area_effect_cloud.rs`: radius / waiting data,
  colour particle, per-victim reapplication, radius on use / per tick, NBT), `item/potion.rs`
  (`PotionContents`, colours, potion tags). Item use with vanilla sounds / stats / consumption;
  instantly used items now get `applyAfterUseComponentSideEffects` (ender pearl cooldown)
  **[diff-proj: 500/500 tick values equal — snowballs in air / water / into a NoAI zombie
  (knockback 0.4, HurtTime), pearl, egg, xp bottle, splash slowness (duration 1123 at 2.3
  blocks), splash harming (cow 10 → 5), poison cloud radius 3.0 → 1.865 over 45 ticks incl.
  −0.5 on use, cow3 poison + health] [diff-proj player: pearl 5 damage, healing at the feet,
  items consumed]**.
- ✅ **Crossbows** (`entity/projectiles.rs`): 26.3 use duration 72000, `onUseTick` charging
  (float `tickPercent`, quick-charge `crossbow_charge_time`, charging sounds via
  `pickHighestLevel`, the vanilla quirk of the shared `startSoundPlayed` flags), loading
  (`draw`: multishot `projectile_count`, intangible copies, infinity / `ammo_use` with
  `match_tool` requirements), `charged_projectiles` in the `ItemStackTemplate` form, firing
  (`projectile_spread` angles, JOML quaternion rotation about the up vector, critical
  `item.crossbow.hit` arrows with `projectile_piercing`, firework ammo shot at an angle,
  durability 1 / 3, shot pitches, `shot_crossbow` trigger, `used` stat) **[diff-proj player:
  multishot loads 3 (2 intangible) for 1 arrow, durability 3 after firing, rocket from the
  offhand, durability 3]**. `enchant/effects.rs`: `EnchantmentValueEffect` (`add`, `multiply`,
  `set`, `remove_binomial`, `all_of`), conditional effects with loot-condition requirements,
  `pickHighestLevel` **[unit: multishot / quick charge from the data pack]**.
- ✅ **Firework rockets** (`entity/types/firework.rs`): launch (lifetime from
  `flight_duration` + level-independent random), ×1.15 / +0.04 acceleration, shot-at-angle
  flight, block / entity hits, explosion (entity event 17, 5 + 2·n damage to the attached
  entity and to visible living entities within 5 blocks, rocket-relative knockback), NBT;
  `FireworkRocketItem.useOn` (launch from the clicked face) and `use` while gliding (attached to
  the player; the boost is simulated by the gliding client) — ported, unit-tested NBT.
- ✅ **Elytra state**: `START_FALL_FLYING` → `tryToStartFallFlying` (`canGlide`: not flying,
  not on ground / riding / levitating, a `glider` item in its equippable slot that will not break),
  shared flag 7 + `FALL_FLYING` pose, `updateFallFlying` (stop, glider damage every 20 ticks) —
  ported. Elytra *movement* stays client-side (the server does not re-simulate glide physics).
- ✅ **Recipe book** (`advancement/recipe_display.rs`): every 26.3 `Recipe.display()` (shaped,
  shapeless, transmute per material count, dye, imbue, furnace family, stonecutter, smithing
  transform / trim), `SlotDisplay` / `RecipeDisplay` stream codecs, `RecipeDisplayEntry` with
  group ids, categories and `placementInfo` requirements, `unpackRecipeInfo` ids;
  `RecipeBookAdd` on join (known + highlight) and on unlock (notification flag → the client's
  "New Recipe(s) Unlocked" toast), `RecipeBookRemove` for `/recipe take`, `RecipeBookSeenRecipe`
  clears highlights; `/recipe` counts displays like vanilla. Fixed: dye / imbue recipes were
  treated as special (26.3: `NormalCraftingRecipe`s with displays); `suspicious_stew_effects`
  had no network codec (stew results lost their effects on the wire) **[oracle: all 1746
  displays decoded by vanilla's `ClientboundRecipeBookAddPacket` codec equal the official
  server's own displays — ids, display types, groups, categories, every resolved slot,
  requirements] [diff-fixes: unlocking oak planks sends the same display ids 171 / 1012 / 1019
  with notification + highlight as vanilla]**. ❌ `PlaceRecipe` (ghost recipes) is still logged
  and ignored.
- ✅ **`/teleport` / `/tp`** (`command/cmds_tp.rs`, vanilla `TeleportCommand` on the parsed
  tree, replaces the string implementation): every form incl. `<rotation>`, `facing <pos>` /
  `facing entity <e> [anchor]` (+ `ClientboundPlayerLookAt`), relative coordinates / rotation as
  `Relative` flags in the position packet, the source level (`execute in … run tp` moves players
  and entities across dimensions; `entity::portal::move_entity_to_level`), `%f` feedback
  (Java `Formatter` HALF_UP on the shortest repr) **[diff-fixes: feedback text, nether
  teleport with yaw 90 / pitch 45 → same rotation and dimension]**.
- ✅ Real-client fixes (docs/client-compatibility.md): new chickens get `eggTime =
  nextInt(6000) + 6000` after the yaw draw (`EntityLogic::after_construct`, also for NBT
  loads without `EggLayTime`); item names in command feedback use the `item_name` component
  (`block.minecraft.*` for blocks) with rarity colour / italic custom names; `/give` fires
  `inventory_changed` before its feedback (advancement lines first, like vanilla)
  **[diff-fixes: `Gave 16 [Cobblestone] to Tester`, "Diamonds!" before `Gave 1 [Diamond]`,
  `Teleported Tester to 0.500000, 151.000000, 0.500000`, `EggLayTime` in 6000..12000]**.
- ❌ Still open from the brief: tridents, fishing, dispenser behaviours (projectiles, boats,
  minecarts, armor, spawn eggs, shulker boxes), boats / horses / pigs / striders / leads /
  jockeys, the mob list (drowned, wolves, cats, foxes, bees, witches, phantoms, pillagers /
  raids, guardians, blazes, ghasts, wither skeletons' AI extras, piglins, hoglins, …), endermites,
  spectral arrows (bows / crossbows still fire plain arrows for spectral ammo), the Ender Dragon
  fight, lightning, sculk, daylight detector, ghost recipes, the statistics packet, scoreboard /
  team display packets, `/item` `/particle` `/bossbar` `/worldborder` `/schedule` `/forceload`
  `/return`, the remaining unfired advancement triggers, cross-dimension
  `mcrs:players/teleport`, ender chest in `mcrs:players/details`, enchantment effects in
  melee combat (sharpness, protection, …: `combat/enchant.rs` still neutral).
- Known: the thrown-projectile block clip ignores the world border (`clipIncludingBorder`);
  ender pearls get no chunk tickets and are not saved with their owner on logout.

## World pipeline (gameplay agent D: generation, lighting, storage, chunk sending)
Code: `crates/mc-server/src/chunk/` (rules and determinism argument in `chunk/mod.rs`),
`src/light/`, `game/{level,world,pregen}.rs`; tests in `chunk/tests.rs` and
`tests/world_pipeline.rs` (ports 25860–25869); README "Architecture"/"Tests".

**Generation**
- ✅🔬 Complete vanilla pipeline for overworld, Nether and End through mc-worldgen: structure
  starts/references (mc-worldgen `StructureManager` as `StructureHooks`, starts restored from
  stored records before use, pruned when no ticket needs them), biomes, terrain (noise, aquifers,
  surface, carvers, Beardifier), features + structure pieces (`decorate`), then `initialize_light`
  / `light` (mc-light) and `full` (block entities incl. `DUMMY` promotion, scheduled ticks,
  generated entities → `entity::persist::load`). Superflat: whole chunks from `FlatGenerator`, then
  the same light/full steps.
- ✅ Vanilla ticket levels (`chunk/tickets.rs`): players = level 31 on every chunk within the
  server view distance (spectators only with `spectators_generate_chunks`), pre-generation = 33;
  level ≤ 32 ticking (post-processed + sent), 33 full, 34 `initialize_light`, 35 `features`, 36
  `terrain`, ≤ 44 structure starts. **Deliberate difference:** mcrs requires all 8 neighbours at
  `features` before `initialize_light` (one ring more than vanilla), so nothing writes into a chunk
  after its light sources were computed (removes vanilla's worldgen light race; light depends only
  on final blocks). Simulation distance stays separate (entity/block ticking only of
  ticking-ready chunks).
- ✅🔬 Deterministic scheduling on the worker pool: terrain fully parallel; decorations ordered
  by keys `(ticket sequence, band, z, x)` assigned when a ticket first needs a chunk decorated;
  a chunk decorates only when no planned undecorated chunk within distance 2 has a smaller key
  and no decoration within 2 runs (never concurrent overlapping 3x3s, README rule of mc-worldgen).
  Pre-generation uses one sequence per task and moves a 4-row window through 32-chunk bands →
  exactly the global z-then-x order inside a band. Result depends on the ticket sequence only.
  Determinism 1 vs 8 worker threads: see "Verification" below.
- ✅🔬 Proto chunks persisted at `terrain`/`features` (and `initialize_light`/`light` with their
  light) like vanilla `SerializableChunkData` (`*_WG` heightmaps, `PostProcessing`, proto
  `entities`, `DUMMY` block entities, delay-0 ticks, `structures`); reloaded through the public
  `ProtoChunk` API: save → load → save identical, every field equal
  (`proto_round_trip_is_exact`). Vanilla chunks stored at `initialize_light`/`light` are reloaded as
  writable `features` chunks and relit from their blocks.
- ✅ `LevelChunk.postProcessGeneration` (fluid ticks, liquid ticks, `updateFromNeighbourShapes`,
  flags 276) for chunks that become ticking-ready (3x3 full, level ≤ 32), before they are sent.
  Pre-generated chunks stay full with their `PostProcessing` marks (vanilla does the same for
  non-ticking full chunks).
- ✅ Spawn: mc-worldgen's vanilla `setInitialSpawn` (`NoiseSpawnFinder` origin + 11x11
  `getSpawnPosInChunk` spiral) runs on the server's own pipeline at world creation (chunks made
  full synchronously, like vanilla's spawn preparation); superflat uses the top of (0, 0).
  Bonus chest: `world_gen_settings.dat` `bonus_chest` (kept and written) or `mcrs.toml` `[world]
  bonus-chest` for new worlds → mc-worldgen `place_bonus_chest` with the level random once the
  spawn chunk is ready (not differential-tested in the server).
- ✅ `mcrs:pregen/*` drives the same pipeline (banded row windows, finished chunks saved and
  dropped at once, rows next to unreadable chunks skipped instead of stalling).
- ❌ `spawn` status (`spawnOriginalMobs`) skipped: no mobs yet (agent A). End dragon fight not
  simulated; `ender_dragon_fight` saved data is kept unchanged. Blending next to upgraded old
  chunks (`blending_data`) and `UpgradeData` are not applied (logged). Structures in superflat
  worlds are not generated (logged).

**Lighting**
- ✅🔬 mc-light per dimension: `initialize_light`/`light` statuses (sequential sub-batches of 16 in
  (z, x) order under per-tick budgets of 6 ms / 8 ms on the tick thread; the rest waits a tick), every `Level::raw_set_block` → `block_changed`,
  `run_updates` + `take_changed_filters` each tick → `light_update` packets to the players that have
  the chunk (and cached chunk packets dropped), chunk packets with `packet_data` (exact masks),
  saved light incl. the sections one below/above the world (`level.dat`-compatible records),
  stored light loaded for lit chunks, `unload_chunk` after saving. The simplified vertical sky
  light is gone; `Level::{approx_sky_light, brightness, raw_brightness, can_see_sky}` read the
  engine.

**Storage**
- ✅ `RegionStorage::with_options` (server.properties `region-file-compression`, mcrs.toml
  `storage.compression-level`, `cache.region-cache-size`), `flush_all` on `save-all flush` and
  shutdown saves, `close_all` at shutdown, `LevelData::load` (level.dat_old fallback, damaged file
  kept), `SessionLock::acquire` at start and `check` before every save (saving stops loudly when
  the lock is lost). Writes of one chunk are ordered (newest snapshot wins even with several I/O
  threads).
- ✅ mc-datafix on load for chunks (dimension + generator context), entity chunks, player data,
  level.dat and `data/minecraft/*.dat`; upgraded records are written back at 5023 through the
  normal save path only after `upgrade` succeeded (`write_replacing` for exactly those); any
  error keeps the stored bytes and the chunk is never generated over or written (`failed`);
  unreadable/newer saved data stops the start. Pre-26.1 folder layouts (`region/`, `DIM-1`,
  `playerdata/`, level.dat < 4772) are refused with an explicit message (FileFixerUpper ❌).

**Chunk sending and memory**
- ✅ Per-player vanilla `PlayerChunkSender` rate control; chunks are sent once ticking-ready;
  one shared encoded packet per chunk (all players), dropped on block, block-entity or light
  change, LRU-bounded to 128 MiB per level. Loaded memory is bounded by ticket levels (vanilla
  holders ≤ 44) plus `chunk-cache-size` for chunks players used; pre-generation chunks are not
  cached; proto chunks beyond the rings are saved and dropped after 5 s.

**Verification**
- 🔬 Region files vs the official server (`chunk::tests::vanilla_pipeline_diff`; real-server
  `WgPipeline` dumps with generate-structures=true and the same z-then-x decoration order; mcrs
  pre-generates each dumped region shrunk by one so it decorates exactly the oracle's set):
  seed 12345 (20 regions: ancient city, stronghold+mineshaft, trial chambers, monument, villages,
  outpost, temples, ocean ruins, shipwreck, bastion, fortress, nether fossil, end city) **591/591
  chunks**, seed 987654321 (10 regions: ancient city, mansion, desert village + pyramid, savanna
  village, stronghold+mineshafts, monument, bastion, fortress, two end cities) **566/566 chunks
  identical**: 107,479,040 blocks, biomes, all heightmaps, 1,587 block entities (type, position,
  loot table + seed), entities, scheduled block/fluid ticks and post-processing marks — 100 %
  (vanilla's `DUMMY` placeholders compared as the type `full` promotes them to). One 987654321
  region next to the spawn search area is skipped (mcrs decorated it first, with other keys).
- 🔬 Light vs the official server relighting the same mcrs world from scratch
  (`make_light_world` → `tools/vanilla_relight.py`: `--forceUpgrade --eraseCache
  --recreateRegionFiles`, `/tick freeze`, forceload → `compare_light_worlds`): 21x21 chunks,
  **137 chunks / 29,179,904 nibbles identical (100.00000 %), saved layer presence identical**.
  Excluded: the outermost ring (vanilla's forceload makes the neighbours ticking and lit, mcrs
  leaves them at `initialize_light` as generation does; including it: 83 differing nibbles of
  33.6 M, all within 15 blocks of that ring) and 224 chunks within one chunk of a block vanilla
  changed by its own FULL post-processing on load (1,014 water → bubble column, fence shapes,
  17 fluid spreads in 67 chunks).
- 🔬 Determinism (`determinism_1_vs_8_threads`, seed 12345, `MCRS_DET_RADIUS=8`: 17×17
  pre-generation then grown to 23×23): 1 worker vs 8 workers → **phase 1 578/578, phase 2 890/890
  region records byte-identical** (`LastUpdate` aside; default radius 6: 410/410 and 674/674).
  The test still tolerates one residual case seen in an earlier run (2 of 890): ring chunks
  saved at `initialize_light` can hold *partial* sky light pushed in by lit neighbours, and
  which neighbour batches ran before the save depends on timing (as in vanilla); every lit
  chunk must be identical.
- ✅ Proto chunk persistence: `proto_round_trip_is_exact` (terrain + decorated 3x3, saved,
  reloaded, saved again: identical record, blocks/biomes/all six heightmaps/ticks/marks equal);
  `pregen_makes_full_lit_chunks` (records `full` + `isLightOn` + sky light + `structures`, rings at
  their status).
- ✅ Older worlds (`upgrades_26_2_world_and_refuses_old_layout`, the datafix agent's world written
  by the official 26.2 server): level.dat and saved data upgraded at start, 34 chunk/entity
  records upgraded on load, every old record around the spawn rewritten at 5023; a 1.21.11 world
  is refused (pre-26.1 layout message), its level.dat untouched.
- ✅ e2e (`tests/world_pipeline.rs::noise_world_structures_and_light`): seed 12345, vanilla spawn
  search (origin chunk [6, -2], spawn (96, 146, -32), 1.5 s), two clients get lit chunks, after a
  management-API teleport the plains village's bell arrives in the chunk packets, `/setblock` of a
  torch reaches the *other* client as `light_update` with block light 14 at the torch.
  (`/tp` was temporarily unavailable in agent C's new dispatcher, hence the RPC teleport.)
- 📊 Pre-generation (`pregen_10k_keeps_tps`, 101×101 = 10,201 chunks of seed 987654321 at
  (300, 300) via `mcrs:pregen/start`, one player online, 8 workers, test profile = opt-level 2 without
  LTO, shared 16-core box at load 3–8): **54.9 s = 186 chunks/s**, TPS 20.00 throughout, MSPT avg
  13.3 ms, the only ticks > 50 ms were two at the player's join (first chunk packets, max 72.9 ms);
  peak RSS 854 MiB. (Before pumping finished jobs between ticks: 56 chunks/s — the z-then-x order
  advanced one decoration wave per tick.) 1 worker: ≈ 33 chunks/s (determinism run). Rerun after
  the light budgets and the fast hasher (load 3.7–6.5): 63.2 s = 161 chunks/s, TPS 20.00, MSPT
  p99 of the worst minute 54.6 ms (player join), peak RSS 771 MiB.
- 📊 Memory (`memory_per_full_chunk`, 21×21 forced area): per full chunk ≈ 21 KiB block/biome
  palettes + 13 KiB light layers in the engine, + 33 KiB while its encoded packet is cached (LRU,
  128 MiB per level); RSS +186 MiB for 441 full + 288 pipeline chunks (incl. generation buffers).
- 📊 View distance 64 (`view_distance_64`, mcrs.toml cap 64, client requests 64): the whole tracking
  view (**13,881 chunks) arrived in 101 s, TPS 20.0, MSPT p99 of the worst minute 51.4 ms**;
  17,537 full chunks loaded, **RSS 3.4 GB (= peak)** ≈ 197 KiB per loaded chunk for the whole
  process (incl. ~4.5k pipeline entries and the 128 MiB packet cache). glibc's dynamic mmap
  threshold kept freed proto chunks (≈ 200 KB each) in its arenas (5 GB RSS, TPS 18.3, ticks up
  to 869 ms); mcrs sets a fixed 128 KiB threshold at startup (`lib.rs::tune_allocator`; a
  periodic `malloc_trim` instead gave 2.5 GB but 158 ms stalls). Single-tick spikes that remain:
  12 ticks > 50 ms in the run, max 263 ms near the end of the load, while every tick phase was
  slow at once (another agent's server test was running). Fixed on the way: the
  structure-start window scan (689 ms ticks, now stops once the start jobs of the pass are
  full), `initialize_light` of a burst of conversions (130 ms ticks, now budgeted), a `Vec`
  membership test in the conversion scan. A stop with ~18k loaded chunks takes well over a
  minute (all saved).
- 📊 Chunk-position maps (`Level.chunks`, the pipeline maps, ticket levels, ticking/changed
  sets, per-player pending sets) use a fixed multiplicative hasher (`chunk/hash.rs`, keys are
  server-chosen); block-entity maps use randomized aHash (positions come from players).
  gameplay-B's `block::bench::mspt_redstone_10k`: **mean 67.0 ms** (p50 125, p99 146 ms) vs
  116.7 ms with SipHash in B's run and vanilla 65.9 ms (P50 120, P99 148 ms).
- ✅🔬 **Shared structure pieces** [perf agent, 2026-11-02]: decorations that place a common structure piece
  (mc-worldgen `StructureHooks::referenced_starts`, pieces keep state: adjusted heights, buried treasure, spawner
  flags) follow the decoration-key order at **any** distance, not only within Chebyshev 2: a chunk waits for every
  planned, undecorated chunk with a smaller key sharing a piece (or whose pieces are still unknown and could share
  one: within 8 chunks of the piece's start) and for running decorations sharing one (`chunk/drive.rs`,
  `Entry.pieces` memoized once the starts window is known; `LockedHooks` forwards `referenced_starts`). Verified:
  `vanilla_pipeline_diff` seed 12345 **591/591** and seed 987654321 **566/566 chunks exact** (56.1 M + 51.4 M
  blocks, 1,587 block entities, entities, ticks, post-processing); `determinism_1_vs_8_threads` (now
  `MCRS_DET_CENTER=x,z` / `MCRS_DET_SEED`) at radius 8 on 8 areas — default, plains village, buried treasure, cold
  ocean ruin, mansion, desert village + pyramid, stronghold + mineshafts, shipwreck: blocks, biomes, entities,
  block entities, ticks identical in every run. Control run with the rule disabled: also identical in 7/7 runs (these
  areas never hit the case; the rule closes the guarantee gap mc-worldgen documents). Residual, light only: in 4 of
  ~12 runs (shipwreck, buried treasure) 1–3 **border** chunks of the pre-generated square (full, next to
  `initialize_light` rings) saved a section's SkyLight layer filled with 15 in the 8-thread run that the 1-thread run
  omitted (same values; mc-light's materialization depends on the init/light order of neighbours at the border,
  the class listed in crates/mc-light/README "Gaps"); `determinism_1_vs_8_threads` reports these with a field
  diff and still fails on them.
- 📊 **Save / tick-stall work** [perf agent, 2026-11-02; numbers from this shared 16-core box, perf build = release
  with thin LTO, mcrs on CPUs 0-7, bots on 12-15, load average 4–17 from other agents]:
  - `save-all flush` after the bench's explore-10k (9,712 chunks): **86.9 s → 2.2 s** (1 run each; the old 32.9 s
    was the terrain-only build). Cause: every chunk write did `fdatasync` + `fsync` (sync-chunk-writes) under two
    global locks, compression included. Now `mc_anvil::RegionStorage::write_batch` writes a region's batch (≤ 128
    chunks) with **one data fsync and one header fsync**, copy-on-write sectors released only after the header is
    durable (crash-safe like a single write; `batch_writes_equal_single_writes`, `batch_respects_write_protection`),
    serialization + compression run on the worker pool (`RegionStorage::prepare`), entity chunks batched the same
    way, `encode_nbt` no longer clones the compound. World 118 vs 112 MB (sectors freed inside a batch are reused by
    later batches only).
  - **Bug fixed (since HEAD 73c3448): walking players never received new chunks** — `movement.rs` takes
    `old_chunk` after the server-side `player_move`, so `update_view` never ran; `send_chunks` now refreshes every
    view each tick (vanilla `ChunkMap.move`, no-op when unchanged). A walking bot got 117 chunks in 30 s, now 227
    (view 4); the 25-bot load is now real (≈ 750–880 chunks per bot per minute instead of 329).
  - Tick-thread stalls removed: chunk-packet encoding waited for `pool.install` queued behind generation jobs
    (140–320 ms "send" phases) → own 4-thread tick pool; light step overshot its 8 ms budget (one 16-chunk batch ≈ 15
    ms, up to 46 ms) → sub-batches sized from the measured cost per chunk (≤ 4 with players online; 30 ms budget
    without players for pre-generation); pipeline eviction burst every 20 ticks (65 ms + 122 ms of queued light
    unload updates) → ≤ 48 oldest per tick, chunks moved instead of cloned; decoration-piece keys computed in the
    terrain job (on the tick thread they waited for the structure lock: 145–339 ms walks); generation workers run
    at nice +10 (tick thread wins shared CPUs).
  - 📊 25 walking bots, view 8, 60 s (`run/perf/scripts/tickprof.sh`, mcrs:metrics over the window): before (with the
    fixed view bug) avg 26.7–32.8 / p95 75–104 / p99 141–198 / max 356–1028 ms; after avg 23.7–24.9 / p95 45–51 /
    p99 63–69 ms (2 runs; one run had a single 726 ms tick and another 374 ms while the host load jumped to 12+ and
    every phase slowed 3–5× at once — CPU starvation, not a code path). What remains per tick at 25 players:
    natural spawning 18–36 ms + random ticks 5–24 ms (~2,000 entity-ticking chunks; cross-team notes below).
    1 walking bot at view 32: before avg 16.1 / p95 51.5 / p99 71.1 / max 225 ms, after **avg 8.3 / p95 15.4 / p99
    19.3 / max 33 ms**, full view (3,725 chunks) in 38.8 s (was 45.6 s).
  - **View-32 "Can't keep up" spikes (client-compat report)** reproduced with `run/perf/scripts/v32mix.sh` (fresh
    world, server view 32, one client at view 32 + 10 walking bots, 90 s): baseline binary of this session
    "Running 2015ms or 40 ticks behind", MSPT avg 40.6 / p95 83 / p99 118 / max 239 ms (sustained slow ticks:
    send-phase encoding behind generation jobs, light overshoot, eviction bursts). After the fixes above plus
    **asynchronous player-data saves** (`world::PlayerSaves`: a synced player file write on disconnect took 80–220
    ms on the tick thread; newest snapshot wins, a login reads a not-yet-written snapshot, `save-all flush` and stop
    wait for them): no "Can't keep up", avg 21.3–25.3 / p95 40.6–50.1 / p99 59–73 / max 86–87 ms (3 runs), the
    view-32 client's 3,725 chunks in 37–48 s, walkers 850–1,004 chunks each. Worldgen deadlock regression test
    `structure_beardifier_shared_chunk` green; `e2e_join_play_persist` green with the async player saves.
  - Verified after these changes: `vanilla_pipeline_diff` 591/591 + 566/566, `determinism_1_vs_8_threads` (block
    content identical; the border sky-layer flake above appeared in 1 of 3 runs), chunk unit tests, 226 mc-server lib
    tests, `world_pipeline`, `skins_admin`.
- 📊 Generation scaling through the server (`mcrs:pregen`, 61×61 = 3,721 chunks, 8 physical cores): 4 workers 103,
  8 workers 137–173 chunks/s; workers are ~65 % idle and the tick thread ~96 % idle while pre-generating, so the
  pipeline is latency-bound (4-row pregen window; every row runs terrain → decoration → conversion → light →
  promotion), plus 6.8 % of worker samples waiting on `mc_anvil::RegionStorage`'s cache mutex (held across a batch's
  fsyncs). A 16-row window measured 169/173 vs 117/161 (4 rows) but was not adopted: it was tested together with
  the restore bug below and the time to re-verify it ran out. Not done: per-region-file locks in mc-anvil.
- 📊 Memory (`run/perf/scripts/mem.sh`: fresh world, one idle client at view 32, 4,761 overworld chunks loaded):
  idle RSS ≈ 100 MiB for both builds; per loaded chunk baseline 216 KiB, this build 247 KiB (more threads: tick
  pool, serialization on the workers → more glibc arenas holding freed memory); with `MALLOC_ARENA_MAX=4` 221 KiB,
  `=2` **208 KiB** (cross-team request: arena cap in `lib.rs::tune_allocator`). Not changed: packet-cache cap
  (128 MiB per level), palette storage.
- ✅ **Join latency fix (2026-11-02).** A player joining a fresh world at view distance 32 waited **11.8 s** for the
  first chunk (official server: 2.9 s). Cause: conversions (`features` → light) were scheduled after
  `schedule_generation`, which filled the worker budget every tick, so no chunk became sendable until the whole view
  was decorated. Fixed: conversions are scheduled first; loads, conversions, light and post-processing are ordered
  by distance to the nearest player (`TicketSet::player_distance`; 0 without players, so pre-generation and the
  oracle tests keep z-then-x); player tickets assign decoration keys ring by ring around the player
  (`order_band`; still a pure function of the ticket sequence). Verified: `vanilla_pipeline_diff` seed 12345
  **1,182/1,182** and seed 987654321 **1,132/1,132** chunks exact, `determinism_1_vs_8_threads`, `world_pipeline`,
  `e2e`, `client_compat`, `qa_regressions` all pass. Measured (`run/final/vd32/run.sh`: fresh world seed 12345, one
  bot requesting view 32, release build, shared 16-core machine), mcrs vs official 26.3 server (`-Xmx4G`):
  first chunk **1.3 s vs 2.9 s**, full view (3,725 chunks) **24.2 s vs 60.4 s**, RSS steady **1.21 GiB vs
  2.9 GiB** (peak 1.21 vs 3.2), CPU while idle with everything loaded **12 % vs 25 %** of one core, total CPU for the
  4-minute session **196 s vs 413 s**, 40 vs 74 threads. TPS 20 throughout; MSPT while the view generates avg 19 ms,
  max ≈ 45–48 ms (before the fix ≈ 10 / 33 ms: light and conversions now overlap generation instead of following
  it; `mcrs:perf/report`: chunk pipeline avg 11.6 / max 26 ms, autosave max 17 ms). Known: mcrs keeps 4,096
  chunks (`chunk-cache-size`) loaded after the player leaves, so RSS stays ≈ 1.17 GiB.
- ✅ **Memory/CPU pass (2026-11-03)**, view distance 32, one idle player, seed 12345 (`run/final/vd32/exp.sh`,
  per-phase `mcrs:perf/report`, flat `perf` profiles). Official server for reference: 2,935 MiB steady, 24.5 % of
  a core idle. mcrs: steady RSS **1,210 → ≈ 720 MiB** (≈ 1/4 of vanilla), idle tick **6.4 → ≈ 4.2 ms**, process CPU
  idle **≈ 12 %** (≈ 1/2 of vanilla, not yet 1/4: game thread 8.9 %, workers 2.4 %). Changes:
  - `lib.rs spawn_memory_trimmer`: `malloc_trim(0)` on its own thread once chunk generation/loading has been quiet
    for 10 s (glibc kept freed generation memory in worker arenas): −330 MiB. Rejected: mimalloc (RSS worse),
    `MALLOC_ARENA_MAX=2` (−250 MiB but +45 % generation CPU).
  - Chunk packet cache 128 → 24 MiB per level, packets `shrink_to_fit` (the cap counted lengths): −130 MiB.
  - Waiting proto chunks of the outer rings packed into paletted sections (`ProtoChunk::compact/expand`,
    `drive.rs compact_waiting_protos`, once a second), unpacked by decoration, conversion and saving: −40 MiB.
  - `LevelTicks`: containers indexed by next trigger tick (vanilla `nextTickForContainer`), due containers in
    non-ticking chunks parked until the entity-ticking set changes (`unpark_all` from `update_ticking`): block +
    fluid ticks 2.4 ms → < 0.05 ms per idle tick (`collect` peeked all ~4,760 containers twice per tick).
  - Palette reads/writes use magic-multiply word indices instead of two divisions (`palette.rs word_and_shift`,
    exhaustive test against division): block reads 15.5 % → 5.5 % of the game thread.
  - Sorted entity-ticking list cached (rebuilt when the set changes); `SpawnState::players_near` borrowed instead
    of cloned; `unload_unneeded` every 10 ticks unless a backlog is draining; light step scans full chunks only
    while one may be `Initialized`.
  - Verified after all of it: `block::difftest` 387/387 ticks identical, `vanilla_pipeline_diff` 1,182/1,182 +
    1,132/1,132, `determinism_1_vs_8_threads`, all mc-server lib/integration tests, strict clippy.
  - Remaining idle cost: random ticks + natural spawning ≈ 2.4 ms, entities ≈ 1 ms (diffuse; Lithium-scale work).
- ✅ **Light saved stale at chunk borders — fixed (2026-11-03)**, found by the generation review (`run/genreview/`,
  checker `rdiff check`: air cell darker than an air neighbour − 1; 0 such cells in vanilla worlds). Light a
  neighbour added after a chunk was saved never reached the disk (`light_tick` only dropped the packet), so worlds
  showed dark seams at chunk borders after a reload (pre-generation: 233/529 chunks affected, player join 21/625).
  Now `light_tick` marks changed full chunks unsaved (`Level::mark_dirty`) and `InitLight`/`Light` entries dirty
  (vanilla `ChunkHolder.sectionLightChanged`). Verified: same scenarios 0/529 and 0/729. Worlds generated before
  the fix keep their dark seams until relit (vanilla `--forceUpgrade --eraseCache`).
- 🟡 Generation review leftovers (not fixed): jigsaw piece `BB` kept from NBT on load instead of recomputed from
  the template (desert village street maxY 87 vs vanilla 69, Y extent only; `mc-worldgen/src/structure/nbt.rs`);
  save-format extras (`Items: []` next to `LootTable`, default vault `loot_table`, missing `countdown: -1` on
  `potent_sulfur`); one sulfur-pool pocket in chunk (−14,−2) differs under player-ring decoration order
  (order-sensitive lake feature, unproven). Biomes, heightmaps, structure references, compaction losslessness and
  decoration completeness verified against the official server.
- Known gaps: `spawn` status, dragon fight, blending/`UpgradeData`, structures in superflat,
  FileFixerUpper (see above); scheduling scans all pipeline entries each tick (≈ 10–30 ms per
  tick at ~19k entries in the view-64 load, within budget but the main remaining tick cost); the cross-team items (structure manager deadlock workaround, mc-data
  `use_shape_for_light_occlusion`) are listed under "Cross-team requests".

## World generation
Crate `mc-worldgen` (owner: worldgen; details, reproduction steps and numbers in
`crates/mc-worldgen/README.md`, "Verification"). All verification is differential against the
official 26.3 server; vanilla's own decoration order is scheduler-dependent, so full-pipeline
comparisons use a fixed z-then-x order on both sides (`oracle/WgPipeline.java`).
- 🔬 RNGs, all float noises, the 26.3 density-function engine, biomes (multi-noise incl. the 7594
  overworld entries, nether, End, fixed), noise + aquifers, surface rules, carvers — unchanged and
  bit-exact (Java vectors, density functions, 1215 noise+surface chunks, 1955 terrain+carver
  chunks; `java_vectors`, `density_diff`, `climate`, `chunk_diff`).
- 🔬 Features (`applyBiomeDecoration`, every feature type of the 26.3 data incl. `fossil`,
  `template` (desert well, sulfur springs) and `bonus_chest`): **1880 / 1880 chunks fully exact**
  vs the real server (`generate-structures=false`; seeds 12345 + 987654321, every biome, 3
  dimensions, plus 6 template-feature regions): 172.0 M blocks, heightmaps, biomes, 518 block
  entities, 391,512 entities + ticks + post-processing marks; 10 fossil/template placements
  (`tests/features_diff.rs`). Fossils/templates reuse `structure::place::place_in_world` with
  vanilla's `setRandom` semantics (`PlaceSettings::explicit_random`).
- 🔬 Features + structures together (`generate-structures=true`, 31 regions in both seeds:
  ancient cities, strongholds crossed by mineshafts, trial chambers, 4 village types incl. a
  desert village next to a desert pyramid, monuments, mansion, outpost, igloo, temples, swamp
  hut, ruins, shipwreck, buried treasure, camp, bastions, fortresses, nether fossil, end cities):
  **1229 / 1229 chunks fully exact** — 114.6 M blocks, 1,738 block entities incl. loot seeds,
  326,219 entities + ticks + post-processing marks (`tests/features_structures_diff.rs`). The
  three residuals of the structures-only campaign (ancient-city sculk patch, mineshaft ×
  stronghold corridor, village street × desert pyramid hay block) are exact here: they are
  decoration-order effects of that scheduler-ordered world. Structure entities get vanilla's
  placement rotation (yaw `% 360`, `rotate + (mirror − yRot)`, hanging-entity directions).
- 🔬 `BlockState.updateShape`: one dispatch (`feature::shape::update_shape`) for features, trees
  and templates, now covering 60+ vanilla classes (signs, banners, ladders, lanterns, bells,
  beds, doors, gates, buttons/levers/grindstones, pressure plates, tripwire + hooks, redstone
  wire, comparators, observers, scaffolding, campfires, cakes, stems, farmland, paths, fire,
  speleothems, potent sulfur, brushable blocks, bubble columns, piston heads, every
  waterlogged-only override, plus stairs/fences/bars/walls/chests). Vs vanilla's own
  `updateShape` on a `ServerLevel`: **32,512 random trials, 32,047 exact, 465 differ only in the
  7 unported classes, 0 elsewhere** (`tests/update_shape.rs`).
- 🔬 World spawn API (`spawn`, `NoiseChunkGenerator::{spawn_origin, initial_spawn}`):
  `NoiseSpawnFinder` (`getOrigin`) + `setInitialSpawn` spiral + `getSpawnPosInChunk`; vs the
  level.dat spawn of 24 official worlds: **24 / 24 spawn columns exact, 21 / 24 fully exact**;
  the 3 others differ only in y at a decoration-order-dependent chunk corner (seed 65536 gave two
  different y in two official runs; for all three the spawn chunk generated by the official
  server in the fixed order is block-identical to mcrs's) (`tests/spawn.rs`). Also exposed:
  `spawn::level_respawn_pos`, `spawn::PlayerSpawnCandidates` (per-player spawn order).
- 🔬 Bonus chest (`feature::f_bonus::place_bonus_chest` over a `BonusChestLevel` trait): vs
  `BonusChestFeature` on the official `ServerLevel` with a seeded random, **5 / 5 placements
  exact** (chest, torches, loot table + seed; `tests/bonus_chest.rs`).
- 🔬 Exploration-map locate (`structure::locate::find_nearest_map_structure_with(..,
  create_reference)`, `skipKnownStructures`; references persisted in the start NBT): **47 / 47
  consecutive vanilla answers exact** (43 referencing; `tests/structure_locate_maps.rs`); plain
  `/locate` 100 / 100 (`tests/structure_locate.rs`). `dimension_origin` placements now use the
  real `getOrigin`.
- 🔬 Flat worlds (`flat`): vanilla heightmap predicates (26.3 block tags; a data-less rule equal
  to the tags for every state), `FlatSettings` (generator-settings / presets): **all 9 vanilla
  presets, 1296 FULL chunks, blocks + 1,327,104 heightmap values exact** (`tests/flat.rs`).
- ✅ Deterministic parallel decoration (`decorate_area`): waves by longest path over two
  dependencies — shared 3x3 neighbourhood and, with structures, a shared structure piece (pieces
  keep state, e.g. adjusted heights); verified bit-identical to the sequential z-then-x order
  with and without structures (`examples/features_bench.rs`).
- Performance, full pipeline to `features` status (terrain + carvers + structures + features),
  48×48 chunks, 8 threads on the shared 16-core box (load ≈ 10 during the run): **overworld
  219.5 chunks/s with structures** (259.9 without; terrain 322/s incl. starts/references/
  Beardifier, decoration 840/s on 8 threads, 282/s on 1), **nether 867.7** (1,222 without),
  **End main-island area 5,590** (7,074 without). Vanilla in the pipeline oracle spent 10–25 ms
  per overworld chunk on decoration with structures.
- ❌ Not implemented: flat-world decoration (`features`, `lakes`) and `structure_overrides`
  (`FlatSettings::unimplemented()` reports them); `updateShape` of `NoteBlock`, `RepeaterBlock`
  (lock), `NetherPortalBlock`, `ChorusPlant/FlowerBlock`, `PitcherCropBlock`,
  `ConcretePowderBlock`, `CopperChestBlock` re-blocking (never reached by vanilla worldgen;
  logged; gameplay behaviour for the server's block framework); FULL-status
  `postProcessGeneration` (server); structure mobs' `finalizeSpawn`; planted huge fungus;
  old-chunk blending, `BelowZeroRetrogen`, checkerboard biome source.
- Known: vanilla is not deterministic at FEATURES (neighbour decoration order; two official runs
  agree on ~99.8 % of blocks) — exactness is measured under a fixed order; the spawn y can
  depend on it. Java tree-bin `identityHashCode` ties and libm `sin/cos/pow/log` ulp differences
  (features, `NoiseSpawnFinder`) are possible, none observed. Biome R-tree ties depend on
  per-thread history (vanilla too); the test harness computes biomes on one thread.
- Oracle dumps the tests need are under `run/worldgen*/` (gitignored; listed with regeneration
  commands in the README). New ones total ≈ 100 MB (gzip-compressed chunk files).

### World generation — structures (`mc-worldgen/src/structure`)
Details, reproduction and numbers: `crates/mc-worldgen/README.md` ("Structures").
- 🔬 Structure sets and starts for every 26.3 structure (random-spread / concentric-ring /
  dimension-origin placements, `createStructures` / `createReferences`, all jigsaw structures and
  every hand-written layout): **7,110/7,110 starts and 191,057/191,057 pieces exact** for 3 seeds ×
  3 dimensions × 256×256 chunks; 384 stronghold ring positions exact (`tests/structure_starts.rs`).
- 🔬 Beardifier: terrain next to structures 100 % exact (578 chunks, 56.8 M blocks;
  `tests/structure_terrain.rs`).
- 🔬 Placement through the features stage: exact in the fixed-order full pipeline (above). The
  structures-only real-server campaign (`tests/structure_place.rs`, vanilla scheduler order):
  48,267,264 blocks, 190 differ (decoration order), block entities 554/558.
- 🔬 Chunk NBT (`chunk_structures_nbt` / `load_chunk_structures`, incl. `references` written by
  map locates): all 7,110 vanilla starts survive load → save byte-for-byte.
- ⚠️ Partial: entity NBT from structures is minimal (id, `Pos`, `Rotation`, template entity tags);
  `finalizeSpawn` (level random, equipment) and the mansion allay count are not reproduced;
  end city sentry shulkers have no yaw (vanilla: unseeded random). Template block-entity NBT is
  stored verbatim.
- Performance: starts 11.5 s per 65,536 overworld chunks single-threaded (vanilla 14.3 s), 5 s on
  8 threads; nether 1.3 s (vanilla 3.1 s).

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

✅ **`[skins] enabled = "auto"` (new default) + login latency** [perf agent, 2026-11-02]
- `enabled` is `true` / `false` / `"auto"` (TOML + JSON; old boolean files keep their meaning). Auto = active exactly
  when `online-mode=false`; `online-mode` is handed to `SkinService::set_online_mode` on first use (fixed per process).
  `mcrs:skins/config` (and `config/set`) return `effective {active, configured, online_mode, reason}`, e.g. "Active
  because online-mode is off (players would otherwise appear as Steve/Alex)". Default result = each player's own
  Mojang skin (auto_fetch `["mojang"]`, `refresh_skin = true`). Panel: 3-way "Auto (recommended) / On / Off" control
  with the effective state and reason (`POST …/skins/enabled {enabled: true|false|"auto"}`; stopped server: computed
  from `server.properties` with `SkinsConfig::effective`).
- Login latency, real cause: Mojang's API answers in 0.6–5.7 s from this host (TTFB, not network: RTT 95 ms; one
  request timed out at 15 s), the bench names (`Bench0…`, `Bot0…`) are mostly **real accounts** (200, not 404), so
  each login made two sequential Mojang requests and hit the 10 s `request.timeout`; with N bots the 8-slot semaphore
  was acquired *outside* the timeout, so later logins queued for several timeouts (25 bots: max 14.1 s). Fixes:
  the login waits ≤ 250 ms when nothing is saved (0 ms with a saved skin) and the step finishes in the background,
  applied live with the refresh sequence (deviation from the mod, which holds the login); 404/204 cached like hits
  (`cache::Found`); HTTP 429 → per-endpoint backoff (`Retry-After`, default 60 s, max 10 min; `cache::Backoff`);
  slot wait counted in the timeout.
- 📊 `mcrs-bench bots --count N` (all joining at once, flat world, perf build, this shared box), login_finished:
  skins off 4.6 / 8.4 / 11.1 ms mean (N = 1/10/25); skins on **before** 2,862 / 2,688 (max 5,289) / 5,993 (max
  14,129) ms; **after** 253 / 255 (max 258) / 260 (max 266) ms; rejoin with saved skins before 3,740 / 3,463 ms
  (2 runs, N = 10), after 54 ms mean (5 ms median; the 2 without a saved skin wait 250 ms). Background fetches still
  saved 24/25 skins (the 25th name does not exist).
- Verified: mc-skins 126 unit tests (incl. `auto_follows_online_mode`, `enabled_accepts_bool_and_auto`, cached 404,
  429 backoff without a second request); `tests/skins_admin.rs` 4 offline e2e (new `skins_auto_inactive_in_online_mode`:
  online-mode=true + auto → inactive with reason, forced on/back to auto live) + **[network, run 2026-11-02 15:34:
  passed]** default config, offline login as `Notch` → login 253 ms, then the original signed Mojang skin
  (512-byte signature) via the live refresh, saved as `mojang:Notch`; live `enabled=false` → textures removed,
  `"auto"` → the same signed skin back, `mcrs.toml` rewritten with `enabled = "auto"`; mc-panel `players_skins`
  (stopped instance: auto/online-mode effective state, invalid value refused) + unit tests; web `tsc` + build.
- Not verified: online-mode=true login with real Mojang authentication (needs a real account session) — the
  "profile untouched" rule is covered at the service level.

## Dashboard
🟡 Backend + UI feature-complete for the task scope; 🔬 verified end-to-end against the official
26.3 server. Docs: docs/panel.md, docs/panel-api.md, docs/bench-results-schema.md, docs/mcrs-toml.md.
- ✅ Join address card (2026-11-03): instance Overview shows this-machine / LAN / public addresses with copy
  buttons (`GET /instances/{id}/join`, `join.rs`: getifaddrs without container/VM bridges, public IP from ipify →
  checkip.amazonaws.com, cached 10 min). Verified on the local test panel: `localhost`, `192.168.0.30`,
  `100.121.233.30` (Tailscale), public `118.179.132.25`. Reachability of the public address is not checked.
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
  Mojang lookup), session history.
- ✅ Player management (docs/panel-players.md): live table (mcrs: `mcrs:players/details` + push from
  `mcrs:notification/players/updated`; Java: management list + `data get entity` SNBT parsed with mc-nbt,
  polled while the page is open), detail drawer (stats, effects, spawn, last death, skin head, item grids
  for inventory/armor/offhand/ender chest with names from the mc-data item registry), offline players
  from `players/data/*.dat` (read-only, never written). Actions single + bulk (≤ 100), operator role,
  audited per player, destructive ones confirmed (UI + `confirm: true`): teleport (coords/dimension/
  rotation, to player, to spawn), heal, feed, game mode, give (registry picker, vanilla count limit),
  clear, effects give/clear, xp, spawn point, kill, message, kick, ban, IP ban, pardon, op/deop,
  allowlist. mcrs → `mcrs:players/*` (errors shown per player; `not implemented yet` → `unsupported`);
  Java → strictly validated console commands with the vanilla feedback matched (done/failed/sent).
  🔬 Verified: `tests/e2e_mcrs.rs` (real mcrs + 2 bots, every action, state checked via details) and
  `tests/e2e_java_players.rs` (official 26.3 server + bot, every console action confirmed by its vanilla
  feedback, SNBT parsing of real replies); `tests/players_skins.rs` (RBAC, CSRF, 18 injection cases, audit).
- ✅ Skins page (docs/skins.md): master on/off switch (operator, live via `mcrs:skins/config/set`, else
  the `[skins]` table of mcrs.toml with mc-skins validation, other content preserved), all options
  (admin) with inline field errors from `error.data`, write-only MineSkin API key (never returned, not in
  the audit log), per-player set from Mojang username / URL (classic/slim) / PNG upload (validated in the
  browser and the panel), reset, clear; heads rendered server-side from an allow-listed
  `textures.minecraft.net/texture/<hex>` fetch (no redirects, size cap, own PNG decoder, 8×8 face + hat).
  Java: "Built-in skin restoring is only available on the mcrs server" (no toggle). 🔬 Verified against a
  real mcrs (switch live + via file, field errors, secret handling, clear/reset; with network: Notch's real
  skin set and his head rendered); SSRF attempts over HTTP never reach a local listener.
- ✅ UI checked with Playwright against a real mcrs with three bots: players table/drawer/item grids, give
  item via the dialog, bulk teleport with per-player "unsupported" results, skins switch off/on, inline
  validation error, light + dark themes, 390 px mobile, Java unsupported card (docs/screenshots/panel-*.png). Scheduler (restart/start/stop/backup/command/message/pregen),
  alerts + Discord/generic webhooks, file manager (traversal/symlink-proof), users UI, audit viewer,
  benchmarks page (schema-validated, honest empty state).
- ✅ Frontend: React 19 + TS + Vite, embedded via build.rs (binary builds without web/dist and serves
  an explanatory page), dark/light/auto themes, responsive, keyboard/ARIA basics. Checked with
  Playwright (login, live console + command, settings diff/save, themes, mobile).
- Tests: `cargo test -p mc-panel` (63 unit + 13 HTTP integration), `cargo test -p mc-panel --test
  e2e_java -- --ignored` (real server.jar, ports 25664/25665), `--test e2e_java_players -- --ignored`
  (25668/25669), `cargo build -p mc-server && cargo test -p mc-panel --test e2e_mcrs -- --ignored`
  (25666/25667; `MCRS_BIN` overrides the binary; `MCRS_E2E_NETWORK=1` adds the Mojang skin + head
  render). All passed on 2026-11-02 against the current mc-server tree. clippy clean for mc-panel.
- 🟡 Not verified yet (needs mcrs with the extensions): mcrs:metrics display, mcrs:pregen/* UI,
  Rust-instance start (`binary`/`engine_args` contract unknown — defaults to running `mcrs` with no
  args in the instance dir). The UI labels these as unsupported/unconfirmed until the server answers.
- 🟡 Network rates are host-wide (no per-process accounting on Linux); per-server network only for mcrs.
  Java TPS needs the console probe (adds `tick query` lines to the server's own latest.log; set
  tps_probe_secs = 0 to disable). Java TPS while the server is paused (empty) reflects the last ticks.
- 🟡 World border/spawn: live via commands, offline via level.dat/world_border.dat (mcrs: no border, no live /setworldspawn).
  No automated browser test suite checked in (Playwright runs were manual).
- 🟡 Players/Skins gaps: editing offline player files while stopped is ❌ not implemented (read-only);
  give with item components is not offered; item slots show abbreviations, not textures (no Mojang
  assets shipped). Java: ping and skins unavailable; the `data get entity` replies are hidden in the panel
  console but are written to the server's own log; a player whose display name is changed by a team
  prefix cannot be read (reply not matched → shown as "unavailable"); "to spawn" uses level.dat as last
  saved; feedback with no reply (e.g. `gamemode` to the current mode) is reported as "sent", not "done".
  mcrs limits are surfaced as-is: cross-dimension teleport and gives that do not fit answer "not
  implemented yet"; ender chest is `null` (unsupported) in `mcrs:players/details`. Real MineSkin PNG
  upload/URL signing was not exercised end-to-end (it publishes the image to MineSkin; no API key).
- 🔬 Feature audit B (worlds/packs/pregen/backups, docs/features/B-worlds.md, `tests/e2e_worlds.rs` against a real
  mcrs + bot): world validation is now server-aware (mcrs refuses pre-26.1 layouts / pre-1.18 data on import and
  activation with a fix hint; Java "upgrades on start"), a read-only per-record deep scan flags damage (`corrupted`)
  without repairing it, worlds are pre-created with `mc_anvil::create_new_world` (bonus chest, fixed spawn, border
  for Java), the seed preview uses `GET /meta/seed` (mc_anvil parse_seed), offline spawn/border editing, pregen centre
  converted from blocks to chunks, Java live pack enable rescans first. Verified e2e: `/seed` for "Hello World",
  pack on/off changes mcrs behaviour, pregen r=32 pause/resume/cancel, hot backup, byte-identical restore and
  export→import, clone/rename/delete, dimension reset, import of an official-26.2 world played in mcrs, 1.21.11 import refused.
  🟡 Java flows, scheduled backups/retention, pregen CPU/RAM display not exercised in that audit.
- Known: a running server writes server.properties itself after live changes (vanilla behaviour), so
  comments added by hand may be lost when keys are changed live.

- 🔬 Feature audit A (server control, console, metrics, players, access, alerts, scheduler, HTTPS) —
  see docs/features/A-server-control.md. Fixed: Rust instances now find `mcrs` next to the panel
  executable (then instance dir, then PATH) and take the user's server.jar as `vanilla_jar` (copied in,
  passed as `--vanilla`), both shown on the Overview; console `stop` / in-game `/stop` no longer counts as
  a crash; stop while starting waits for readiness instead of SIGTERM after 60 s. Fix pass: scheduler misfire
  policy (occurrences >60 s overdue are skipped + audited `job.missed`), mcrs cross-dimension
  `mcrs:players/teleport`, backup file names unique within one second; give-up after N crashes,
  player-leave / failed-job / failed-backup alerts, scheduled backups + retention and pregen CPU/RAM are
  tested (`crates/mc-panel/tests/automation.rs`). Open 🟡: self-signed cert blocks automated browsers (UI checks ran on `--tls off`).

## Benchmarks
🟡 Harness done and run once at modest scale (**preliminary — shared, loaded machine**); full-scale
run (100 k chunks, view 48/64, 50+ bots, quiet machine) not done yet. Docs: docs/benchmarks.md;
results: bench-results/preliminary-*.json (schema mcrs-bench/1 + additive fields),
bench-results/preliminary-REPORT.md, bench-results/charts/; raw logs in bench-results/raw/ (gitignored).
- ✅ `crates/mc-bench` (`mcrs-bench`): server drivers for server.jar and mcrs (identical
  server.properties, `taskset` pinning, `systemd-run --user --scope` MemoryMax/MemorySwapMax=0,
  readiness via Management Protocol, timestamped console capture, exact command lines), /proc
  sampler (CPU, RSS/VmHWM, threads, disk I/O, host background load), tokio protocol bots (vanilla
  `ChunkTrackingView` geometry for view completion, keep-alive/teleport/chunk-batch answers, walk and
  teleport-driven waypoint plans, wire bytes/latency), workloads kernel / lifecycle+idle / join /
  players / explore / pregen / correctness, Markdown report + hand-written SVG charts.
  `tools/bench/run.sh` builds mcrs from a `git archive HEAD` snapshot (reproducible; the shared
  working tree is edited concurrently) and records commit, binary sha256 and machine load.
  `tools/bench/java/GenBench.java`: vanilla biomes + noise + surface kernel (stage-equivalent).
- ✅ Verified: 14 unit tests (stats/improvement formulas, view geometry = vanilla counts 77/117/329/3461,
  spiral, scenarios, /proc sampling, SVG, schema); `bench/smoke.toml` end-to-end against both servers;
  clippy clean. Result files pass the panel's validation rules.
- 🔬 Preliminary run 2026-11-02 02:29–04:32, git HEAD ee80a4c (no carvers/structures/features/mobs
  in mcrs), seed 12345, 3 repetitions, servers on CPUs 0-7, bots on 12-15, MemoryMax 6G, Java -Xmx4G.
  Host had 0.4–13 busy cores from other agents during every workload (all flagged noisy). Means:
  - Stage-equivalent kernel (biomes+noise+surface): Java 87 / 304 / 286 chunks/s at 1/4/8 threads
    (1,000 chunks), mcrs 123 / 429 / 446 (+41 % / +41 % / +56 %); 10,000 chunks at 4/8 threads Java
    235 / 300, mcrs 406 / 432. mcrs barely scales from 4 to 8 threads (+4–7 %; Java +28 % at 10 k) —
    worth profiling (shared biome-cache mutex is a suspect). Kernel RSS Java 630–1400 MiB vs mcrs 58–88 MiB.
  - Correctness (mcrs pregen output vs vanilla `terrain` status, 289 chunks): biomes 100 %, blocks
    99.08 %, heightmaps 99.32 %; per-section first differences are ~97 % vanilla air/water/lava vs mcrs stone/deepslate,
    i.e. carved caves (carvers are missing at HEAD); structure terrain adaptation is also missing.
  - NOT like-for-like (vanilla runs its full pipeline / simulation): explore 9,712 chunks Java 45 vs mcrs
    256 chunks/s; cold join view 32 (3,725 chunks) Java 85 s vs mcrs 11 s; startup 12.9 s vs 0.65 s; idle
    RSS 733 vs 61 MiB; mcrs pregen 10,201 chunks 59 (1 thread) / 215 (8 threads) chunks/s (no vanilla equivalent).
  - **Regressions measured**: `save-all flush` after exploring is slower in mcrs (1.0 k chunks 5.4 s vs
    2.0 s; 10 k chunks 32.9 s vs 12.0 s); MSPT p95 with 10/25 walking bots worse in mcrs (43 vs 39 ms,
    59 vs 49 ms) with tick spikes up to 0.95 s; max sustainable walking players (tested 1/10/25, TPS ≥ 19.5,
    p95 ≤ 50 ms, no failures): Java 10, mcrs 1. One mcrs 10-player repetition lost all 10 bots to the
    movement-kick bug (cross-team request) — annotated in the report, values unmodified.
- 📌 [perf agent, 2026-11-02] The preliminary scenario was **not** re-run (scope change: no more benchmark runs);
  targeted before/after measurements of the perf work are in "World pipeline" → "Save / tick-stall work" and under
  Skins. Harness finding: on this machine CPUs 0-7 (`server_cpus`) are **4 physical cores + their SMT siblings**
  (`thread_siblings_list` 0-1, 2-3, …), so the "4 → 8 threads" rows measured hyper-threads: the terrain kernel
  (`gen-kernel --stages terrain`, 1,000 chunks) gave 369–391 → 412–450 chunks/s on CPUs 0-7 but 361–388 → **659–671**
  (+75–80 %) on 8 physical cores (CPUs 0,2,…,14). Use one logical CPU per core for thread-scaling rows.
- ❌ Not done: full-scale run on a quiet machine (procedure in docs/benchmarks.md); Java thread scaling
  through the server (only the kernel varies threads); Java pre-generation (vanilla has none — N/A);
  MSPT percentiles are computed differently per side until mcrs implements `tick query`; mobs/redstone
  gameplay benchmarks N/A until mcrs has them.
- Known harness limitations: bots move at 2 Hz (mcrs movement-kick bug), chunk payloads are not decoded,
  the whole bench machine is shared (bots count as background load), `mc-bench` currently compiles only
  against git HEAD + itself because the shared working tree's mc-worldgen is mid-edit.

## Real-user QA (persona soak)
🟡 Tooling done and used; one 60-minute soak + short probes so far on the shared machine.
Findings, reproducers, root causes and regression tests: **docs/qa-findings.md**. How to run:
docs/benchmarks.md ("Real-user QA soak", "Realistic personas").
- ✅ Persona bots (`crates/mc-bench`: `pbot.rs` engine, `persona.rs` behaviours, `physics.rs`
  vanilla client movement, `world.rs` client world model): explorer, miner, builder, fighter,
  redstoner, chatter, afk, churn, login storms; 20 Hz with `client_tick_end`, one position per
  tick, `player_loaded` after every loading screen, survival dig timing from the tool component +
  server block tags, predicted container clicks (hashed stacks), deterministic per-bot RNG.
  Unit-tested: section decoding, surface summary, collision/step-up/jump, walking speed
  4.317 m/s, RNG determinism, item codec (20 tests, clippy clean).
- ✅ `mcrs-bench soak` (fleet + clean restart + kill -9 + login storms, /proc sampling, TPS/MSPT via
  `tick query` on both servers, console log scan, persistence ledger/inventory/position checks
  after every rejoin) and `mcrs-bench qa-compare` (Markdown Java-vs-mcrs outcome table).
- 🔬 60-minute soak, 30 personas + 20-bot storms every 10 min, view/simulation 10, both servers
  side by side (`bench-results/raw/qa-*-20261102-162430`): no kicks or lost connections on either
  side; persistence after the clean restart exact on both; after kill -9 mcrs lost fewer block
  changes than Java (0 vs 7 mismatches, after QA-1). mcrs TPS min 17.7 vs Java 1.1 (storms),
  MSPT P99 mean 24.9 vs 104.9 ms, RSS 0.4–0.6 GiB vs 1.3–2.0 GiB, CPU 0.36–0.40 vs 0.95–1.24 cores.
- ✅ Fixed (mcrs worse than vanilla, each with a regression test in `tests/qa_regressions.rs`):
  QA-1 no eager chunk saving (crash lost up to 5 min of building), QA-2 no 60-tick client-load
  timeout (movement/attacks ignored after respawn), QA-3 no `PlayerSpawnFinder` (everyone spawned
  and respawned on one block), QA-4 delayed destroy did not follow vanilla 26.3's start-tick quirk
  (verified against server.jar), QA-5 play writer task kept its own channel open (one socket,
  task and buffers leaked per quiet disconnect; RSS +0.84 MiB/session → flat after the fix).
- ❌ Open / not yet verified: containers, crafting and smelting were barely exercised (builders
  found no flat site on the mountainous spawn until the bot learned to level its site, after the
  measured runs); mcrs announced ~2× more hostile mobs near the bots and bots died more often in
  some runs — a controlled natural-spawning differential is pending; the full quiet-machine run.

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
- ✅ Mirror mode (additive API in `src/engine/mirror.rs`: `LevelLight::with_table`,
  `mirror_set_layer/light_on/sky_top/lowest_y/sources`, `mirror_propagate`, `mirror_take_changes`;
  `StateLight::new`, `LightTable::from_parts`, `SkyLightSources::from_lowest`): propagation for an
  external owner of vanilla's storage, used by the Fabric mod's lighting (`crates/mc-accel-light`);
  `run_layer` shares `propagate_changes` with it (same code and order; vanilla tests pass).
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

## Deployment
🟡 Files: `Dockerfile`, `docker-compose.yml`, `.dockerignore`, `deploy/install.sh`, `deploy/systemd/` (+ `user/`),
`deploy/docker/`, `.github/workflows/ci.yml`, `deny.toml`, `rust-toolchain.toml` (1.99.1), `rustfmt.toml`, `README.md`,
`LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `docs/deployment.md`. Nothing here edits a crate. Everything was
verified on a **snapshot copy** of the tree (rsync to `/tmp`, no `reference/`, no `server.jar`), because the shared
checkout changes underneath; snapshot 1 = tree at ~00:45, snapshot 2 = tree at commit a5d81c6 + working changes.
- ✅ **arm64 + x86_64 release tarballs (2026-11-03)** — `run/final/release/build.sh` cross-builds both targets in an
  `ubuntu:22.04` container (`gcc-aarch64-linux-gnu`, CI's reproducible RUSTFLAGS), `package.sh` makes
  `dist/mcrs-0.1.0-linux-{x86_64,aarch64}.tar.gz`. Both binaries need only **glibc 2.34** (Ubuntu 22.04+, Debian 12+,
  Raspberry Pi OS bookworm 64-bit, RHEL 9); the earlier tarball was built on the Fedora host and needed 2.38.
  Verified: aarch64 `mcrs` run under qemu in an arm64 `debian:bookworm-slim` container (`arm-smoke.sh`): starts, a bot
  joins and receives its full view (329/329 chunks), TPS 20. Not run on real ARM hardware.
- ✅ **No `ca-certificates` no longer blocks startup.** reqwest's platform verifier fails to build when the system
  store is empty (minimal VPS/LXC/container images): `mcrs` exited with `mcrs.toml [skins]: cannot build HTTP client`
  and `mcrs-panel` would panic (`Client::default()`). `mc_skins::http::build_client` falls back to the bundled Mozilla
  roots (`webpki-root-certs`) with one warning; used by both skins clients and both panel clients. Verified in an
  `ubuntu:22.04` container without `/etc/ssl/certs` (starts in 0.6 s, warning logged) + unit test
  `build_client_falls_back_to_bundled_roots`.
- ✅ Release build `cargo build --release --locked -p mc-server -p mc-panel` (fat LTO, `-C strip=symbols`,
  `--build-id=none`, `--remap-path-prefix` for workspace/cargo/rustup): ~5 min on 16 cores; `mcrs` 15 MB, `mcrs-panel`
  17 MB. `mcrs --help` and a start with the repo's `server.jar` (flat world, port 25740): `Done (0.8s)`, TCP accepts,
  SIGTERM saves and exits.
- 🔬 **Reproducible (this machine, this toolchain)**: building the same sources twice from *different source
  directories* (`/tmp/…/a2`, `/tmp/…/b2`) into *different target directories* with the release flags above gave
  bit-identical binaries, on both snapshots. Snapshot 2 (7 min each, two builds in parallel):
  `mcrs` 26 066 944 B sha256 `8cec9d18…2aee`, `mcrs-panel` 19 957 720 B sha256 `8e235f94…27e8`, identical in both.
  Embedded `web/dist` was identical too (a fresh `npm ci && npm run build` reproduced the committed-by-name asset
  hashes). Not tested: a different machine, different glibc/linker, the CI container, aarch64.
- ✅ `deploy/install.sh`: run with `--prefix` (staged, non-root) into a directory *with spaces*: idempotent
  (second run: `unchanged`/`kept`; changed units: `updated`), `--dry-run`, `--uninstall` (keeps state), `--uninstall
  --purge --yes`, argument validation (spaces in `--state-dir`, `--user root`, `--purge` alone, non-root without
  `--prefix`). shellcheck 0.11 clean. **Not run as root**: `useradd`, `chown`, `systemctl daemon-reload`,
  `systemctl disable --now` and the interactive purge prompt are only exercised in `--dry-run` output.
- ✅ systemd: `systemd-analyze verify` clean for `mcrs.service`, `mcrs.socket`, `mcrs-panel.service`, user
  `mcrs-panel.service` (a deliberately broken unit is reported, so the check bites); offline exposure score
  mcrs 1.4, mcrs-panel 1.7. **Run for real in my own systemd user manager** (system units cannot be started without
  root) with paths rewritten by `install.sh --opt-dir/--state-dir`: (1) `mcrs.service` with the full sandbox
  (ProtectSystem=strict, PrivateDevices, ProcSubset=pid, MemoryDenyWriteExecute, `@system-service ~@privileged`, no
  capabilities): server starts, FIFO console (`mcrs.socket`) delivers commands, `kill -9` is restarted, `systemctl stop`
  saves and exits 0, the FIFO is removed with the service; (2) user `mcrs-panel.service` with its sandbox: capabilities
  `systemd_scope=true`, an mcrs instance created over the API with `memory_limit_mb=1024`, `cpu_quota_percent=200`,
  `nice=5` ran in `app.slice/mcrs-smoke-….scope` with `memory.max=1073741824`, `cpu.max=200000 100000`, NoNewPrivs=1,
  seccomp on, `mcrs:metrics` connected (TPS 20), graceful stop through the management protocol (exit 0).
  Finding: `ProtectHome=yes` hides `/run/user/UID`, which breaks `systemd-run --user` (the user unit uses `read-only`).
  **Not verified**: the *system* `mcrs-panel.service` as root. By cgroup-v2 migration rules the panel's per-instance
  `systemd-run --user --scope` should be refused there, so the panel reports limits as unavailable (nice/affinity still
  work); the unit documents this and the user unit is the supported way to get per-instance cgroup limits.
- ✅🟡 Docker: **no Docker daemon on this machine; podman 6.1 (rootless) was used**: `podman build --format docker`
  built the image (3 stages, 129 MB, ~7 min); `hadolint` clean. Ran it with `--read-only --cap-drop ALL
  --security-opt no-new-privileges --memory 3g --cpus 3 --pids-limit 2048`: uid 10001, no `java`, no `*.jar` in the
  image, `mcrs --help`, health → `healthy`, panel setup + login via the API, created and started an mcrs instance
  inside the container (running, `mcrs:metrics` connected, game port published and accepting TCP), `podman stop`
  saved the world through the management protocol (exit 0, 2.4 s); server mode (`MCRS_MODE=server`) refuses to run
  without EULA and runs with `MCRS_EULA=true`, TCP healthcheck passes. `docker-compose.yml` parsed and run with
  `podman-compose` (image swapped for the local build, ports remapped): panel healthy. **Not verified**: real
  `docker compose`, `docker buildx`, the aarch64 image, the ghcr push/manifest jobs, BuildKit `--mount=type=cache`
  (podman/buildah accepted it).
- ✅🟡 CI (`.github/workflows/ci.yml`): `actionlint` 1.7.12 (with shellcheck) clean, YAML parses. **Never executed on
  GitHub.** Jobs: rustfmt, clippy per crate (matrix from `cargo metadata`), tests, web typecheck+build, cargo-deny,
  docker smoke; on `v*` tags reproducible release tarballs for x86_64 and aarch64 (native runners, `rust:1.99.1`
  container, two builds compared), SHA256SUMS, provenance attestation, GitHub release, multi-arch ghcr image.
  `cargo-deny` 0.20.2 run locally against `deny.toml`: advisories/bans/licenses/sources ok **with 4 documented
  ignores** (RUSTSEC-2023-0071 `rsa` Marvin, no upstream fix; RUSTSEC-2026-0367/0368/0369 `zip` 2.6.1 in
  mc-registry/mc-server — they only call `by_index`, never `extract`; see cross-team request).
- 🟡 **What CI's test job really covers**: `cargo test --workspace --locked` in a tree *without* `reference/` and
  `server.jar` (snapshot 1): **327 passed, 0 failed, 19 ignored** on snapshot 1; on snapshot 2 (newer tree) **636 passed, 5 failed, 61 ignored** — the 5 failures are
  `mc-light/tests/vanilla.rs`, which panics instead of skipping when `run/light/…` is absent (cross-team request below). Besides the 19 `#[ignore]`d tests (need Java /
  server.jar / network), **tests in mc-server (e2e), mc-registry, mc-worldgen and mc-anvil print `skipping:`/`skipped:` (12 messages in this run: no
server.jar, no reference data, no oracle dumps, no vanilla worlds) and pass without checking anything**. So the protocol e2e suite and every differential test against the official server are **not**
  exercised by CI; the job summary lists them so a green check is not read as "verified against vanilla". Run them
  locally with `server.jar` + `tools/extract-data.sh`.
- ❌ **CI would be red today** (found by running each check on snapshot 2; not fixed because they are other areas'
  files): `rustfmt` (≈2 160 hunks), `clippy -D warnings` (mc-nbt `chunks_exact_to_as_chunks` ×2 breaks 11 of 14
  crates; with that lint allowed only mc-server fails: `entity/projectiles.rs:110` `question_mark`), `cargo test`
  (5 mc-light tests panic without reference data). Green: web typecheck+build, cargo-deny (with the 4 documented
  ignores), `actionlint`, `hadolint`, `shellcheck`. Details in the cross-team requests below.
- Measured sizing/pre-generation numbers (release build, 16 cores): docs/deployment.md "Measured". 289 → 16 641 chunks:
  5.0 → 349.8 CPU-seconds, peak RSS 127 → 327 MiB; a clean shutdown after a 16 641-chunk pregen took 87 s.
- Side effect to know about: adding `rust-toolchain.toml` made rustup install a second copy of rustc 1.99.1
  (`~/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu`, 1.5 GB) next to `stable`. Delete the file if disk is more
  important than a pin.
- Known gaps: no aarch64 build was run (CI does it natively); binary reproducibility was only tested on one machine
  and one glibc/toolchain; the install/units were not run as root; no TLS-terminating proxy was tested (nginx/Caddy
  snippets in docs/deployment.md are untested); the panel's HTTP/2 CSRF problem below makes direct browser access over
  TLS unusable until fixed (reverse proxy with HTTP/1.1 upstream works by design, verified only with curl --http1.1).

## Logging

Logging & diagnostics (docs/logging.md). **Works and verified:**
- mcrs console + `logs/latest.log` in the official server's log4j layout `[HH:MM:SS] [thread/LEVEL]: msg`
  (game on a thread named `Server thread`), vanilla startup rotation to `logs/YYYY-MM-DD-N.log.gz`
  (mtime date, highest+1, max 7 per day, empty file not archived — all four checked on the official
  server, `run/logging/vanilla_rotation2.sh`) and midnight rollover; `logs/debug.log` (module target,
  thread, ms, own level, size rotation with gzip, keeps N); `[logging]` in mcrs.toml + `MCRS_LOG` /
  `MCRS_DEBUG_LOG`; per-callsite rate limit with summaries; ring of recent lines.
- Startup: build line (version, git commit via build.rs, rustc, protocol, data version), system line
  (OS, distro, CPU, RAM, disk, no Java), config summary without secrets. Play decode errors (packet id,
  name, size, no body), management call failures (method only), "Can't keep up!" + slowest-tick phase
  breakdown.
- Panic hook → vanilla-style crash report (backtrace, thread, redacted configs, last 200 lines, system
  details); emergency save via the tick thread for panics elsewhere (verified e2e: "Saved the game");
  tick-thread panics are honestly reported as not saved.
- Panel: `panel-data/logs/panel.log` (rotating) with supervisor events (start pid, exit code/signal,
  crash/restart, SIGTERM/SIGKILL escalation), RPC failures; Logs page: live tail, level/text/time filters,
  downloads, copy last 200 lines, one-click diagnostic bundle (admin+, audited, secrets redacted + value
  scrubbing, caps).
- Tests: `cargo test -p mc-server --lib logging::` (13), `--test logging_e2e` (real binary),
  `cargo test -p mc-panel --lib diag_bundle panel_log`, `--test diagnostics` (HTTP, RBAC, zip, markers).

**Missing / known issues:**
- Other mcrs thread names differ from vanilla (`mcrs-net`, `mcrs-worker-N` vs `Netty …`, `Worker-Main-N`);
  early vanilla lines on `ServerMain`/`Worker-Main` have no mcrs equivalent.
- Skin-restorer actions are logged only as far as `game/skins.rs` / mc-skins already log (not edited:
  owned by another agent). Chunk/datafix errors use the existing messages of `chunk/**` (not edited).
- The panel's `mcrs.toml` editor does not validate `[logging]` keys yet (the section is preserved; the
  server validates and warns at startup).
- Release builds use `panic = "unwind"` (commit 9da90aa): a panic in a network task drops only that connection and is reported; any other panic ends the server with a crash report.
- Log level changes need a restart (no live reload).
- Frontend: typechecked (`tsc --noEmit`); `web/dist` not rebuilt in this task and the Logs page was not
  checked in a browser.

## Performance advisor (feature D)

Spec and evidence: docs/features/D-performance-advisor.md.
- ✅ mcrs `mcrs:perf/report` (`perf_monitor.rs`, `game/perf_report.rs`, phase marks in `game/mod.rs` /
  `game/tick.rs`): 18 tick phases with 5 s / 1 min / 5 min / 15 min averages, p95/max, the 32 recent and
  10 worst slow ticks with their dominant phase, entities profiled per type and per chunk (every 20th
  tick + every tick after a slow one), entity / block-entity hotspots, chunks per dimension and player,
  generation queue/rate, pending saves, tunables. `mcrs:metrics` unchanged. 3 unit tests.
- ✅ Panel advisor (`advisor.rs`, `api/performance.rs`, web tab "Performance"), read-only, Markdown/JSON
  report download. 10 rule unit tests. Verified live (panel + real mcrs + protocol bots): a cow pile
  found at its coordinates with measured cost, exploring bots → pregen proposal growing with distance.
- ❌ Not done: approved automatic optimizations (apply/revert, dropped by the scope cut); per-player
  network bytes and region IO latency (need counters in `net/conn.rs` and `game/level.rs` /
  `chunk/jobs.rs`); live check of the view/simulation-distance proposals under a real overload (unit
  tests only); per-type timing for block entities.

## Fabric mod (mcrs-accel)
`crates/mc-jni` (cdylib `libmcrs_native`, jni 0.21.1) + `fabric-mod/` (Fabric Loader 0.20.1, Loom
1.19.7, Fabric API 0.169.0+26.3, Java 25, mod id `mcrs_accel`, `environment: "*"`). Details:
`fabric-mod/README.md`, `crates/mc-jni/README.md`. Scripts and logs: `run/fabric/` (gitignored:
`gen.sh` = one headless Fabric server + Chunky pregen with wall/CPU/peak-RSS, `campaign.sh`,
`nofeat.sh`, `compat2.sh`, `campaign.log`, `bench.log`, `results.txt`, `diffs/`).
- ✅ Accelerated: the vanilla `terrain` status (`NoiseBasedChunkGenerator.buildTerrain` = doFill +
  buildSurface + generateCarvers on one `NoiseChunk`) via `@WrapMethod` (no `@Overwrite`). Inputs
  from Java: stored biomes of the 3x3 region, memoized carver biomes of the 17x17 source chunks
  (`ChunkAccess.carverBiome`), vanilla's `Beardifier.forStructuresInChunk` result. Write-back:
  sections (packed natively in the vanilla palette/bit layout, `PalettedContainer.unpack`),
  `WORLD_SURFACE_WG`/`OCEAN_FLOOR_WG`, post-processing marks. Worldgen data = the server's live
  registries re-encoded with the vanilla codecs (floats exact), the biome parameter list as
  quantized longs, block states mapped by canonical keys. Start-up self-check (256 biome + 8×64
  density samples bit-for-bit), in-game verification of the first 8 chunks per dimension and every
  256th chunk after (real `buildTerrain` on a scratch copy; mismatch → dimension falls back).
- ✅ Fallbacks with one log line: no native for the platform / ABI mismatch, config off, hook not
  applied, conflicting mod (noisium, faster-random), any mod with mixins in the replaced classes
  that is not a known-parity mod (Lithium, C2ME, Moonrise, FerriteCore, ModernFix, Fabric API) or in
  `trustedMods` (static scan of every mod's mixin configs + `@Mixin` targets via ASM), non-vanilla
  generator / biome source / density-function / surface-rule / carver types, unencodable entries,
  self-check or verification mismatch, upgrading/blending chunks, native errors (caught panics).
  `/mcrs-accel` (op) and a periodic log summary: per dimension on/off + reason, native chunks,
  ms/chunk, fallbacks, verified chunks, same-thread vanilla vs native time, estimated time saved.
- 🔬 Exactness, in process (every chunk generated both ways and compared: blocks, WG heightmaps,
  post-processing lists; `verifyChunksPerDimension: -1`): **18,980 / 18,980 chunks identical, 0
  mismatches** — seeds 12345 and 987654321 × overworld/nether/end × 2025 chunks; a vanilla-types
  worldgen datapack (`run/fabric/datapacks/mcrs_test_worldgen`: overridden `final_density` + new
  namespaced density function and noise, overridden `minecraft:surface` noise, sea level 80) 2025;
  Lithium + C2ME 0.4.2-alpha.0.126 + FerriteCore + Fabric API 3 × 961 (C2ME's Java terrain path is
  the reference there); Terralith 2.6.5 (+ Lithostitched, trusted) 2 × 961. Structure terrain
  adaptation (non-empty Beardifier) in 235–273 chunks of each 961-chunk run.
- 🔬 Exactness, region files (`run/fabric/rdiff`, a copy of `run/genreview/rdiff` with an
  any-status mode and PostProcessing comparison): with a datapack that empties every biome's
  placed features (`mcrs_test_nofeatures`) and structures off, ON vs OFF = **0 differing blocks,
  biomes, heightmap columns and post-processing lists** in 729 full chunks × 3 dimensions × 2 seeds,
  and two OFF runs are identical too (the comparison is sensitive). With structures on (seed 12345
  overworld, 235 chunks with Beardifier input) ON is identical to the second vanilla run in all
  729 chunks; the first vanilla run differs from both in 5 chunks (ancient-city sculk vs
  deepslate: vanilla's structure-placement order). Full vanilla worlds (features on) differ by
  vanilla's own decoration-order noise only, the same magnitude as OFF vs OFF2 (full chunks,
  differing blocks / exact chunks of 729): seed 12345 overworld ON 233,566 / 192 vs OFF2 256,890 /
  164, nether 108,318 / 368 vs 106,709 / 381, end 0 / 729 both; seed 987654321 overworld 403,271 /
  157 vs 411,560 / 191, nether 116,363 / 520 vs 106,107 / 538, end 0 / 729 both. Datapack world
  vs vanilla world: 11.1 M blocks differ in 729 / 729 chunks (the datapack is effective).
- 🔬 Speed (Ryzen 7 5800H 8C/16T, shared: a foreign Minecraft client used ~1 core during the
  runs; Fabric + Fabric API + Chunky, seed 12345, Chunky square radius 400 = 2601 full chunks,
  -Xmx4G, 3 runs each, ON without verification): vanilla Java OFF wall 39.9 / 33.5 / 30.0 s, CPU
  198.2 / 179.0 / 171.2 s; ON wall 32.9 / 30.0 / 28.4 s, CPU 143.1 / 136.9 / 137.0 s → medians
  **77.6 → 86.7 chunks/s (+11.8 %), 68.8 → 52.7 CPU-ms per full chunk (−23.5 %)**. With Lithium +
  C2ME + FerriteCore (native terrain inline on C2ME's workers, like C2ME's own `Runnable::run`
  executor): OFF 16.3 / 16.8 / 21.2 s, CPU 186.5 / 192.7 / 201.1 s; ON 19.2 / 16.7 / 17.3 s,
  CPU 194.6 / 185.9 / 187.9 s → **parity** (medians wall +3 %, CPU −2.5 %, within noise); an
  earlier run that hopped to vanilla's executor instead: wall −7 %, CPU +11 %. Peak RSS ON vs OFF
  within ±3 % (native scratch buffers are capped at 16 MB per worker thread).
- 🔬 Where the time goes: JFR of vanilla generation (OFF): terrain 47.6 % of CPU samples (doFill
  24.2 %, buildSurface 20.9 %, carvers 2.5 %), features 28.1 %, light 5.3 %. Native terrain:
  7.6 ms/chunk single-threaded (noise 4.5, surface 2.7, carvers 0.4), ~21 ms per chunk per thread
  at 16 hyper-threads; same-thread in-server timing with every chunk verified: vanilla 48.8 vs
  native 32.0 ms/chunk. A first measurement before two mc-worldgen allocation fixes (below) showed
  no CPU gain (167 vs 169 CPU-s): allocating and freeing ~400 KB zeroed scratch buffers per chunk
  on 16 threads ate the difference.
- 📌 mc-worldgen changes (coordinator-approved additive entry point + behaviour-preserving
  performance): `NoiseChunkGenerator::from_dimension` (terrain-only; `with_preset` delegates,
  unchanged), `FeatureData::empty`, `Tags::empty`, biome source type `mcrs:multi_noise_quantized`;
  scratch-buffer pool kept per thread across chunks + exact-size reuse (`density/context.rs`), a
  per-state `has_fluid` table on the per-block terrain/surface/carver/heightmap paths
  (`state.rs`). The full `cargo test -p mc-worldgen --release` (all oracle diffs) passes after them.
- ❌ Not done / limits: only `terrain` is native (biomes, structures, features, lighting stay
  Java; `mc-light` lighting is the obvious phase 2, features after it); only linux-x86_64 built and
  tested here (`fabric-mod/build-natives.sh <target>` for the others; not run on Windows/macOS/
  aarch64); integrated (singleplayer) server not exercised (no GUI allowed here; same code path);
  no NeoForge port; Noisium has no 26.3 build, so the conflict rule is untested against a real jar;
  the same-thread timing hook is skipped under C2ME (its `@ModifyArg` on the same call), so no
  time-saved estimate there; the estimate needs ≥ 4 periodic samples (one per 256 chunks). The
  R-tree's per-thread "last result" tie-break (vanilla `ThreadLocal`) can in theory differ in
  `applyCarvingMask`'s uncached biome lookup between threads, as it can between two vanilla runs;
  never observed. A larger speedup needs faster `mc-worldgen` terrain (aquifer 12-point search,
  surface-rule interpreter, noise interpolation; profile above).

### Lighting in the Fabric mod (phase 2, opt-in `"light": true`, default off)
`crates/mc-accel-light` (library: record protocol, native mirror, light table) + `mc-light`'s new
mirror mode, JNI in `crates/mc-jni/src/light.rs` (same `libmcrs_native`, ABI 2), Java in
`fabric-mod` package `mcrs.accel.light` + `mcrs_accel_light.mixins.json` (non-required config with
a plugin that verifies every hook was injected). Details and numbers: `fabric-mod/README.md`
("Lighting"). Scripts/logs: `run/fabric-light/` (gitignored).
- ✅ Accelerated: the propagation half of vanilla `LightEngine.runLightUpdates` (block + sky:
  `checkNode` in vanilla's `blockNodesToCheck` iteration order, decrease and increase queues incl.
  task-queued entries). All bookkeeping stays vanilla Java (light tasks/batches, section states,
  queued/retained data, enabling, sky source fills, `markNewInconsistencies`, `swapSectionMap`,
  saving, packets). Per batch the native mirror gets vanilla's changed layers, light-enabled
  columns, sky top sections, and the blocks + live `ChunkSkyLightSources` of all chunks within 2
  chunks of the work (writes recorded at vanilla's `checkBlock` and for `features`-status
  proto-chunks; out-of-area reads fail the batch); per-state light properties are computed by the
  server (modded blocks exact); results installed with vanilla's copy-on-write rules.
- 🔬 Exactness (729-chunk squares, headless servers; standalone-phase runs in the worktree
  `run/fabric-light/exactness-results.txt`, merged-jar runs here): relight of identical worlds ON vs
  OFF, seeds 12345 + 987654321 (12 pairs) and again with the merged jar (seed 12345, 3 OFF + 4 ON,
  14 pairs): **0 differing light values, 729/729 identical full light packets in every pair**; the
  only saved-form differences are all-15 sky layers present in one save and not the other
  (OFF vs OFF 1–61 chunks, ON vs OFF 0–59: when a chunk was last saved relative to the removal of
  light-only sections). 37 console edits on identical worlds, both seeds: saved light identical in
  all 729 chunks, 144/144 packets. Fresh generation is not reproducible in vanilla (OFF vs OFF
  450–522 chunks with different light); ON vs OFF inside that floor. `rdiff check` 0 violations on
  every world (30+). Merged jar, `verifyChunksPerDimension: -1`: terrain 961/961 chunks identical
  with lighting on and 961/961 with it off.
- ✅ Speed (shared machine, medians of 3): fresh generation light-thread time 1,831 → 1,298 ms per
  729 chunks (`runLightUpdates` 1,481 → 970 ms), chunks/s unchanged (not light-bound); relight
  1,568 → 1,164 ms light thread, Chunky wall 2.29 → 1.80 s. ~95 ns per queue entry natively.
- ✅ Fallbacks: default config → `lighting acceleration off: not enabled (opt in with "light": true
  ...)`; ScalableLux/Starlight/Moonrise/Phosphor/C2ME chunk system or any untrusted mod with
  lighting mixins (`lightTrustedMods`) → lighting off, terrain unaffected (verified with
  ScalableLux); missing hook → lighting off; first native error → that batch's work restored and
  run by vanilla, lighting off for the run (injection-tested). Lithium + FerriteCore + Fabric API:
  accelerated and exact.
- ✅ Checks: `cargo test --release -p mc-light` (vanilla-reference tests with `run/light` data),
  `-p mc-accel-light -p mc-jni`, `-p mc-server --lib`, `vanilla_pipeline_diff` 1182/1182 and
  1132/1132, `determinism_1_vs_8_threads`, `cargo fmt --check`, workspace clippy `-D warnings`,
  `./gradlew build`.
- ❌ Gaps: Nether/End lighting not differential-tested; Windows/macOS natives not compiled locally
  (only Linux std targets installed; the new code is plain Rust without OS APIs, CI builds them);
  the remaining light-thread time is vanilla bookkeeping, faster propagation needs `mc-light` work.

### Fabric mod phase 3 — faster terrain, native biomes, features (experimental)
Scripts/logs: `run/fabric2/` (gitignored; `gen.sh`, `campaignA.sh` steps `verify`/`nofeat`/`fullB`/
`c2me`, `series2.sh` + `bench_plain.sh`, `verify.sh`, `results_*.txt`, `bench.log`; profiler crate
`run/fabric2/prof/` = SIGPROF frame-pointer sampler + per-node volume timing, since `perf`/`samply`
need `perf_event_paranoid <= 1`). Native ABI 4.
- ✅ Terrain speed (mc-worldgen, bit-exact by construction + equivalence tests): Perlin/Smeared
  volume rows hoisted and run-vectorized; slab-tiled full-resolution volume sampling
  (`Program::sample_volume_tiled`, doFill + ore-vein prefill); aquifer 12-point neighbourhood cached
  per grid cell; surface rules as a flat pre-order program; column copies in two volume paths.
  256 overworld chunks: 7.6 → 5.1 ms single-threaded, 16.3 → 11.3 ms/chunk/thread at 16 threads;
  in-server native call 18.4 → ~12 ms.
- ✅ Biomes (`"biomes": true`, default): `ChunkGenerator.createBiomes` wrapped; `doCreateBiomes`
  natively (climate volume + R-tree), stored via vanilla `fillBiomesFromNoise`. Vanilla seeds each
  R-tree search with the thread's previous result (ties); the native side needs a unique nearest
  leaf for the chunk's first quart and replays vanilla's seeded chain for the rest
  (`fill_chunk_seeded`); otherwise that chunk stays vanilla (4 in 20,904). Verified like terrain
  (first 8 + every 256th chunk vs vanilla on a scratch copy, vanilla's own fill loop).
- 🔬 Exactness (in process, every chunk both ways): terrain 12,150/12,150 (2 seeds × 3 dims ×
  2,025), datapack 2,025, Lithium+C2ME+FerriteCore 3 × 961, Terralith+Lithostitched (trusted)
  2 × 961 — identical; biomes 20,904 identical. Region files with a no-features datapack, ON vs
  OFF: 0 differing blocks/biomes/heightmaps/BEs/starts/refs/post-processing in 729 full chunks
  × 3 dims × 2 seeds (+2,401 any-status chunks), structures off and on; OFF vs OFF2 identical too.
  Standalone server unchanged: `run/fabric2/verify.sh` (fmt, workspace clippy, unit tests, server
  tests, block difftest 387/387, `vanilla_pipeline_diff` 1,182/1,182 + 1,132/1,132, determinism)
  and `cargo test --release -p mc-worldgen` (all oracle diffs) pass.
- 🔬 Speed (Ryzen 7 5800H, shared, Chunky 2,601 chunks seed 12345, interleaved, medians): plain
  Fabric OFF 94.0 chunks/s, 64.2 CPU-ms/chunk → terrain+biomes **104.8 chunks/s (+11.5 %), 43.7
  ms (−32.0 %)** (n=4); with features 98.7, 45.9. Lithium+C2ME+FerriteCore OFF 205.2 chunks/s,
  58.3 ms → **223.4 (+8.9 %), 53.9 ms (−7.5 %)** (n=3); with features 223.5, 54.7. Peak RSS within
  ±5 %. Phase 1's jar in the same session: −17 % CPU. Target −40 % not reached: what remains in
  Java is features (~47 % of Java samples), light, saving, the chunk scheduler.
- 🧪 Features (`"features": false` default, experimental): `applyBiomeDecoration` wrapped; 3x3
  snapshot (sections palette+storage, heightmaps, biomes, BE positions, ticks, post-processing) →
  `mc-worldgen` decoration with write log + side log (ore `BulkSectionAccess` writes, direct
  post-processing marks) → replayed in order through vanilla's `WorldGenRegion.setBlock` /
  `scheduleTick` / section writes / `markPosForPostProcessing`, then loot tables/spawners/bees.
  Structure-referenced chunks, far reads, unported behaviour, entities and other BE data stay
  vanilla. Verification records vanilla's `setBlock` sequence (mixin) and compares the native final
  state of all nine chunks with vanilla's: 1,950/1,950 identical (3 dims). Full worlds ON vs OFF
  within the OFF-vs-OFF2 range in 5 of 6 dimension pairs; seed 987654321 nether 124,900 differing
  blocks vs 57,465 for two vanilla runs (exact chunks 534 vs 567). A first version missed the ore
  section writes (1.6 M differing blocks; found by the full-world comparison, fixed, verification
  extended to whole-state comparison). Off by default: no speed gain (snapshot transfer ≈ vanilla's
  decoration cost; 67 % of overworld chunks are structure-referenced).
- ❌ Not done: native features that pay off (native chunk mirror, per-step structure interleave);
  NeoForge; integrated-server testing; Windows/macOS/aarch64 natives only built by CI.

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

- [gameplay-B (blocks/redstone/fluids) → gameplay-D] **Light hook**: `block/update.rs` `Ctx::chunk_set_block_state` calls `Level::light_block_changed(pos, old, new, section_was_empty)` right after the state is stored (vanilla `LevelChunk.setBlockState`: heightmaps → `updateSectionStatus` → `skyLightSources.update` + `checkBlock`, *before* block-entity side effects / `affectNeighborsAfterRemoval` / `onPlace`). The method is defined as a no-op in `block/update.rs` (`impl Level`); D: replace its body with the `mc-light` calls (`light.block_changed(&chunk, x, y, z, old, new, section_was_empty)`) or move it into `game/level.rs` and delete mine — it is the only call site. Piston moves / fluids / redstone all go through it.
- [gameplay-B → gameplay-C] For differential tests I am adding vanilla-exact `/setblock`, `/fill` (BlockInput.place + `updateNeighboursOnBlockSet`, `max_block_modifications`, modes replace/destroy/keep/hollow/outline/strict) and `/tick` (query/rate/step/sprint/freeze/unfreeze, `TickRateManager` in `ticks.rs`) as functions in `block/commands.rs`, wired into `game/commands.rs` with `Def` + one dispatch arm each (additive). Please keep them (or move the wiring when you restructure); tell me here if you already wrote your own so we keep one.
- [gameplay-B → gameplay-C] Loot: blocks drop via `BlockBehaviour::drops` → `behaviours::drop_resources`; please replace `behaviours::default_drops` with the loot engine (`blocks/<name>` tables, tool + explosion context). Containers: hoppers/droppers/dispensers/crafters/comparators use `BlockEntityLogic::container()`; I will write the block-side (`HopperBlockEntity` cooldown/transfer order, `DispenserBlock` dispense flow) and call item behaviour hooks you own (`dispense_item(ctx, pos, stack) -> ItemStack`), details below once done.
- [gameplay-B → gameplay-A] Block/entity hooks I will call into A's code: pressure plates / tripwire / detector rails need entity queries by AABB (`ctx.level.entities.query`) — I use the store directly; pistons push entities via `PistonMovingBlockEntity.moveCollidedEntities` (I will call `entity::motion::move_self`-style hooks, request below once exact); TNT priming spawns `minecraft:tnt` (`PrimedTnt` entity is A's — I will spawn it through `ctx.add_fresh_entity` with the vanilla fuse/velocity) and exposes block destruction + drops for explosions (`block::explosion_hit`).

- [gameplay-B → gameplay-A] Added for you: `block::shapes::outline_shape(state, pos) -> Placed` (vanilla `getShape`, offset applied, world-placed). Rain: use `ctx.is_raining_at(pos)` / `ctx.precipitation_at(pos)` (`block/weather.rs`: vanilla `Level.isRainingAt` with BiomeManager zoom + biome precipitation; needs the world seed, so it is on `Ctx`, not `Level`). Fluids for physics: `crate::fluid::{fluid_state, height, get_flow}` are the vanilla `FluidState` / `getHeight` / `FlowingFluid.getFlow` ports if you want to share them.

- [gameplay-C → B] Loot API for block drops: `crate::loot::block_drops(ctx, pos, state, &tool, breaker: Option<player>, explosion_radius: Option<f32>) -> Vec<ItemStack>` (vanilla `Block.getDrops`; reads the block entity at `pos`, so call it **before** removing the block entity, or use `loot::world::block_drops_with(.., Some((type, full_nbt)), ..)`). Explosions: pass the radius only for `DESTROY_WITH_DECAY`. Please replace the placeholder "drops own item" with it and, when a container with a `LootTable` is broken or accessed by hoppers, call `crate::loot::unpack_container(ctx, pos, None)` first (vanilla `RandomizableContainer.unpackLootTable(null)` in getItem/removeItem). Furnace family: recipe/fuel/xp helpers will be in `crate::recipe` (`RecipeManager::cooking_recipe_for(kind, &stack, hint)`). I added one binding line in `block/behaviours/mod.rs`: `("CraftingTableBlock", &crate::menu::crafting::CRAFTING_TABLE)`.
- [gameplay-C → A] Entity loot API is in: `crate::loot::entity_drops(ctx, snapshot, table_id, death_loot_table_seed, DeathContext { damage: DamageSourceSnapshot { damage_type, direct, causing }, last_damage_player, luck })` (vanilla `dropFromLootTable`). Snapshots: `loot::world::entity_snapshot(&Entity)`, `snapshot_from_nbt(type, saved_nbt, pos)`, `player_snapshot(&Player, dimension)`. Default tables: `loot::block_tables::entity_loot_table(type)`. Please extend the snapshot builders (`predicate::entity::EntitySnapshot`: flags, effects, in_water, baby, sheared, …) as those systems land — predicates that need missing state log `unimplemented` and evaluate false.
- [gameplay-C → architect] Hooks added in `game/mod.rs` (one line each, marked `// agent C hook`): `crate::item::resources::startup(..)` after the block tags install in `Game::new`, `resources::save_all(sync, &online)` in `save_all`, `resources::player_left(&id)` in `remove_player`. `lib.rs`: `pub mod advancement; command; enchant; loot; predicate; recipe;`. `Menu::increment_state_id` now takes `&self` (state id is a `Cell`), so `let mut m` in `handlers.rs:222` may warn — harmless.
- [gameplay-C → protocol] Needed serverbound play packets (currently decoded as `Unhandled`): `PlaceRecipe`, `RecipeBookChangeSettings`, `RecipeBookSeenRecipe`, `RenameItem`, `SelectTrade`, `SetBeacon`, `SelectBundleItem`, `SeenAdvancements`, `ContainerSlotStateChanged`, `SetCommandBlock`/`SetCommandMinecart`, `SetStructureBlock`, `SetJigsawBlock`, `JigsawGenerate`, `TestInstanceBlockAction`. I will add them additively to `mc-protocol` play.rs `Serverbound` if nobody objects (clientbound ones I define in mc-server).
- [gameplay-A (entities/combat) → architect, D, C] Small additive edits outside my files (please keep): `lib.rs`: `pub mod combat;`. `game/player.rs`: field `Player.combat: crate::combat::PlayerCombat` (+ `combat: PlayerCombat::new()` in `game/mod.rs` join). `game/dimension.rs`: `remove_player_from_level` is `pub(crate)` (respawn uses it). `game/handlers.rs`: `Sb::Attack` → `combat::attack::handle_attack`, `Sb::Interact` → `combat::attack::handle_interact`, `Sb::ClientCommand` → `combat::player::handle_client_command`, PlayerCommand sprint start/stop → `combat::player::set_sprinting` (sprint speed modifier). `game/tick.rs`: `combat::player::server_tick` in `server_player_tick`; `combat::player::living_tick` in `player_do_tick` right after the xp-delay/swing block; `combat::player::do_tick_end` (FoodData.tick + SetHealth) before the experience sync. `game/inventory.rs`: `combat::player::load_nbt(p, c)` at the end of `apply_saved`, `combat::player::save_nbt(p, &mut c)` at the end of `player_nbt` (LivingEntity/Player keys: attributes, active_effects, food timers, Fire, Air, respawn, LastDeathLocation; `equipment` stays the inventory's). `entity/persist.rs`: `save_parts(base, logic)` (NBT of an entity taken out of the store). Player health/food/saturation stay `Player::health/food/saturation`.
- [gameplay-A → C] Entity loot is wired: `combat::loot::entity_loot` builds the victim snapshot from `persist::save_parts`, the damage-source snapshot (direct/causing via `entity_snapshot`/`player_snapshot`), `lastHurtByPlayer` + its `minecraft:luck`, and `DeathLootTableSeed`; table = `DeathLootTable` or `loot::block_tables::entity_loot_table`. Enchantment effects on damage/knockback/durability (`combat/enchant.rs`) are still neutral (logged once): please expose `enchant` accessors for `modifyDamage`, `modifyKnockback`, `getDamageProtection`, `processDurabilityChange`, `doPostAttackEffects` and I will call them.

- [gameplay-D → coordinator/extractor] Please add `use_shape_for_light_occlusion` (vanilla `BlockState.useShapeForLightOcclusion()`) to mc-data's per-state properties; mc-light keeps its generated range table (`crates/mc-light/src/generated.rs`) meanwhile and mc-server uses mc-light only. Also: mc-server now depends on `mc-light` and `mc-datafix` (path dependencies in its Cargo.toml).
- [gameplay-D → worldgen-structures] **Deadlock** in `structure::integration::StructureManager`: `references_at` holds the start mutexes of its 17×17 window (x, z ascending) while `beardifier_for` holds the matching starts of every reference (reference order); concurrent terrain jobs form a lock cycle (seen with 8 workers: all workers parked in `integration.rs:74`/`:155`). mc-server wraps the hooks (`chunk::LockedHooks`) and serializes `create_references`/`beardifier`/`chunk_structures_nbt` meanwhile (cheap, but one global lock per dimension). A lock-free design (clone the starts' data, or lock in one global order) would remove it.
- [gameplay-D → worldgen-features] `ProtoChunk` has no constructor from saved data; mc-server rebuilds proto chunks at `terrain`/`features` through `new_proto` + `set_raw` + `finish_terrain` + `heightmap_update` (restores the frozen `*_WG` heightmaps), verified exact (`chunk::tests::proto_round_trip_is_exact`). An explicit `ProtoChunk::from_parts(blocks, biomes, heightmaps, …)` would be sturdier against internal changes. Spawn search and bonus chest: mc-server uses `spawn::initial_spawn` over its own pipeline (`SpawnLevel`) and `f_bonus::place_bonus_chest` (`BonusChestLevel` over the live level) — thanks; please keep those trait signatures stable.
- [gameplay-D → gameplay-A] `Level::can_see_sky(pos)` (vanilla `canSeeSky`), `Level::brightness(layer, pos)` and `Level::raw_brightness(pos, sky_darken)` are real light now (mc-light). Generated entities (End crystals, structure mobs: villagers, piglins, hoglins, guardians, …) arrive at `full` as NBT through `Game::on_chunk_loaded` → `entity::persist::load` (vanilla `postLoadProtoChunk`); the `spawn` status (`NaturalSpawner.spawnMobsForChunkGeneration`) is skipped until mobs exist — a hook point is `chunk::drive` `promote`.
- [gameplay-D → gameplay-B] `Level::approx_sky_light` now returns the engine's sky light (horizontal spread included); for vanilla `getRawBrightness` in `SpreadingSnowyBlock` use `ctx.level.raw_brightness(pos, sky_darken)` (block light included). Every `Level::raw_set_block` feeds the light engine (`block_changed`); light reaches clients at the end of the tick (`Game::light_tick`). Ticking chunks run `LevelChunk.postProcessGeneration` through `crate::fluid` / `block::commands::update_from_neighbour_shapes` (flags 276) before they are sent (`chunk::serve`).
- [gameplay-D → gameplay-C] Your `item::resources::startup(source, …)` hook in `Game::new` now receives `source.as_ref()` (`Game::new` takes an `Arc<dyn ResourceSource>`; structures keep it). Bonus chests get `LootTable`/`LootTableSeed` in the chest's `raw` compound (vanilla `setBlockEntityLootTable`).
- [gameplay-D → storage] mc-server uses `RegionStorage::with_options` (region-file-compression, mcrs.toml compression-level / region-cache-size), `flush_all` on `save-all flush`, `close_all` at shutdown, `LevelData::load` (level.dat_old fallback), `SessionLock::acquire/check`, `write_replacing` only for records mc-datafix upgraded. FileFixerUpper (pre-26.1 layout) is still missing; mcrs refuses such worlds with an explicit message.

- [gameplay-B → gameplay-D / architect] Hooks I added in your files (small, please keep when refactoring): `lib.rs`: `pub mod fluid; pub mod redstone;`. `game/tick.rs`: `tick_level` gates weather / block ticks / fluid ticks / random ticks / block events / block entities on `ctx.world.tick_rate.runs_normally()` (vanilla `TickRateManager`), calls `crate::ticks::set_handling_tick(true/false)` around the block-event phase (vanilla `ServerLevel.handlingTick`, pistons need it), `run_block_ticks` / `run_fluid_ticks` / `tick_chunk` delegate to `crate::ticks::{run_block_ticks, run_fluid_ticks, tick_chunk}` (vanilla `willTickThisTick`, fluid ticks, precipitation, copper weathering and fluid random ticks live there), and `tick_entities` skips non-player entities while frozen. `game/mod.rs`: `tick_server` calls `world.tick_rate.tick()` and advances game time / clocks only while running normally; `run` uses `tick_rate.nanoseconds_per_tick` and sprints (`/tick sprint`); `join` sends `ticking_state` + `ticking_step`; helper `check_sprint_this_tick`. `game/world.rs`: `WorldState.tick_rate: crate::ticks::TickRateManager`. `game/commands.rs` (C): `setblock`, `fill`, `tick` Defs + arms → `crate::block::commands`.
- [gameplay-B → gameplay-D] Request: one field on `Level` for per-level block state I own, e.g. `pub blocks: crate::block::LevelBlocks` (Default). Today vanilla's per-level `RedstoneTorchBlock.RECENT_TOGGLES` lives in a thread-local keyed by level index (`redstone/torch.rs`), which is correct for one `Game` per thread but not elegant.
- [gameplay-B → gameplay-D] My in-process test world (`block/testkit.rs`, used by the fluid / redstone tests and the vanilla differential test) uses your `force_area` + `chunk_tick` + `LoadedChunk.ready` like the `mspt_2000_items` bench; with the working tree of ~05:00 the chunks never became `ready` in it (the bench also failed then). I test in a private copy based on HEAD's chunk loading meanwhile; tell me here if `force_area` needs anything else (e.g. update_ticking) for tests without players.
- [gameplay-B → gameplay-A] Your `fall_on` default in `block/mod.rs` (`entity::living::cause_fall_damage_ref`) is fine, keep it. Pressure plates / buttons / tripwire read entities through `ctx.level.entities.query` + the player list and get the moving entity itself through `EntityRef::Entity` (it is outside the store during its tick) — please keep calling `entity_inside` with it. TNT priming creates `entity::types::create(kind("minecraft:tnt"))` and sets position, `old_pos`, delta like `PrimedTnt`'s constructor (fuse is your default 80); until `create` knows `minecraft:tnt`, TNT is not primed (logged). Target blocks: call `redstone::misc::target_hit(ctx, pos, face, location, is_arrow)` from projectile hits; lightning: `redstone::misc::on_lightning_strike`. Piston entity pushing needs a `move_by_piston(entity, delta, direction)` from you (vanilla `Entity.move(MoverType.PISTON, …)` incl. `limitPistonMovement`); I will call it from `redstone/piston.rs` once it exists.
- [gameplay-A → C] Additive edits in `command/cmds.rs` dispatch (please keep): `"kill" | "effect" | "summon" | "spawnpoint" | "damage"` → `crate::combat::commands::{kill, effect, summon, spawnpoint, damage}` (implemented on your `exec` helpers), and `/xp add <n> points` now calls `Player::give_experience_points` (vanilla level-up logic). FYI from my e2e test: `/tp` (console and player) answers "not implemented yet in mcrs: execute tp" through the new engine.
- [gameplay-A → D / architect] Additive edits in `game/tick.rs` (please keep): `tick_chunks` delegates to `crate::entity::spawn::tick_chunks(ctx, |ctx, cp| tick_chunk(ctx, cp, speed))` (vanilla `ServerChunkCache.tickChunks`: spawn state, level-random shuffled spawning chunks with inhabited-time increment and NaturalSpawner, then the random ticks of the entity-ticking chunks in your order); `tick_entities` calls `e.logic.check_despawn(..)` for every entity of the tick list before the entity-ticking-range check (vanilla order). `block::mod.rs`: the default `BlockBehaviour::fall_on` body calls `entity::living::cause_fall_damage_ref(ctx, entity, fall_distance, 1.0)` (B: overrides like hay bales/beds/slime blocks call it with their multiplier).
- [gameplay-A → B] `ticks.rs`/`weather.rs`: vanilla `skyDarken` from the `day` timeline `sky_light_level` track + rain/thunder blend is implemented in `entity::ai::sensing::{sky_light_level, sky_darken, max_local_raw_brightness, is_bright_outside}` (keyframe sampling verified against the jar bytecode). `block::weather::sky_darken()` still returns 0 — please switch it to `sensing::sky_darken(ctx)` so grass/snow/other light rules see night too. `ServerLevel.tickThunder` (lightning) is called from `tickSpawningChunk` in vanilla; there is no hook for it yet (would go in `entity::spawn::tick_chunks`).
- [gameplay-A → B, D] `block/testkit.rs` waits for `LoadedChunk::ready`, which now needs `ChunkLight::Lit` (D's light integration), but its loop only calls `g.chunk_tick()` → 12 fluid/redstone lib tests fail with "test chunks did not load" (not caused by gameplay-A edits; reproduced alone).

- [gameplay-C → all] Commands now run through the vanilla tree (`crate::command::exec::run_line`; `game/commands.rs::execute_console/execute_player`). Parse errors are vanilla's (key, args, cursor). B's `setblock`/`fill`/`tick` and the older string commands are called with the raw text after vanilla parsing succeeded (`game::commands::legacy`). To add a command implementation: match its root literal in `command/cmds.rs::dispatch` and read typed arguments with `command::exec::{int, vec3, block_pos, entities, players, ...}` (node names as in `command/tree_gen.rs`).
- [gameplay-C → architect] Two more one-line hooks in `game/handlers.rs`: `Sb::CommandSuggestion(c) => crate::command::suggest::handle(g, i, c.id, &c.command)` (tab completion), and the `let mut m` → `let m` warning fix at the held-item resync (my `&self` state-id change).
- [gameplay-C → A] `entity::persist::tests::unknown_entities_round_trip_verbatim` fails now that zombies tick (`assert!(!e.logic.ticks())`); the test needs another unknown type. `entity/ai/goals.rs:272` trips the deny-level `clippy::approx_constant` (TAU), which stops `cargo clippy -p mc-server`.
- [gameplay-C → B] The 12 `testkit` world tests (redstone/fluid) pass alone but hit the 120 s chunk-load timeout when the whole `cargo test -p mc-server` runs in parallel on this shared machine.- [gameplay-A → skins-int, panel] `game/admin.rs`: `mcrs:players/effects/give|clear`, `xp`, `spawnpoint`, `kill` are implemented (arms call `crate::combat::admin::*`, vanilla command semantics and validation errors -32602); `details` now reports `xp_level/xp_progress/xp_total`, `effects` (`[{effect, amplifier, duration, ambient, particles}]`), `spawn` (`{dimension,x,y,z,yaw,pitch,forced}` or null), `last_death`, `max_health` (attribute value, also in the summary), `absorption`, `air`; `unsupported` is `["ender_chest"]`. `tests/skins_admin.rs` updated accordingly (the old "not implemented yet" assertions). [→ C] the same test's `tell Carol psst` now fails with "not implemented yet in mcrs: execute tell" (new command engine routing, like `/tp`), unrelated to these edits.

- [gameplay-C → B] Furnace logic for your `furnace`/`blast_furnace`/`smoker` block entities: `crate::recipe::furnace::server_tick(ctx, pos, state, CookingKind::{Smelting,Blasting,Smoking}, &mut [ingredient, fuel, result], &mut FurnaceState, max_stack, &mut last_recipe_hint) -> TickResult { changed, lit, recipe_used, drops }` (apply `lit` with `setBlockAndUpdate`, drop `drops` at the block, keep `recipe_used` counts for XP via `furnace::experience`). Also `total_cook_time_for` (call from `setItem(0)` like vanilla), `is_fuel_slot_item`, `save_state`/`load_state` (vanilla int keys). I will build the furnace menu (slots, data slots, quick-move) on top of your block entity's `container()` once it exists.
- [gameplay-C2 → B] C2 (continuing agent C) builds the block-entity menus over `BlockEntityLogic::container()`. Furnace / smoker / blast furnace and brewing stand block entities are recipe logic (`recipe::furnace::server_tick`, brewing mixes), so I write them in my files (`recipe/furnace.rs` `FurnaceBlockEntity`, `recipe/brewing.rs` `BrewingStandBlockEntity`) and map their types in `block_entity::logic_for` (one line each). Barrel / shulker box / dispenser / dropper / hopper / crafter get a plain item-list block entity in `menu/container.rs` (`Items`, keys kept raw) only while you have no type for them — map your `HopperBlockEntity`/dispenser logic over mine when it lands (keep `container()`), and tell me here if you already started any of these so we keep one.
- [gameplay-C2 → A] Item use: I implement `handleUseItem` and the player's `startUsingItem / updatingUsingItem / releaseUsingItem / completeUsingItem` (food, potions, bows, crossbows, tridents, spyglass, horns, shields start) in `item/use_item.rs` on your `PlayerCombat::using_item`. Your `living_tick` clears `using_item` when the item does not block attacks; I replace that block with a call to `crate::item::use_item::tick_using(ctx, i)` (same shield behaviour kept). Projectiles (arrow, snowball, egg, ender pearl, trident, potion, firework): I need `entity::types::create` support for them — until then the item use answers `unimplemented:` (logged once) and does not consume the item.
- [gameplay-B → gameplay-D] Perf request (measured): `Level.chunks` is a std `HashMap` with SipHash; in the 10k-component redstone bench (`block::bench::mspt_redstone_10k`) a stack sampler shows ~50 % of the tick in `Level::get_block`'s map lookup (34 % SipHash alone). With a multiplicative `ChunkPos` hasher (tried in a private copy: `HashMap<ChunkPos, LoadedChunk, BuildHasherDefault<…>>`) mean MSPT went 116.7 → 72.7 ms (vanilla on the same build: 65.9 ms) and the lookup 18.8 → 2.8 ns. `ahash` is already an mc-server dependency; `light/mod.rs` names the map type, so a `pub type ChunkMap` alias keeps it a two-line change.
- [gameplay-B → gameplay-D] Resolved my earlier testkit note: tests without players need a *ticking* ticket. `block/testkit.rs` sets its `force_area` ticket to `chunk::level::PLAYER` (vanilla `/forceload` = `ChunkMap.FORCED_TICKET_LEVEL` 31) and runs `light_tick`; your `mspt_2000_items` bench (`game/tick.rs`) still waits for `ready` with a FULL (33) ticket, which never becomes ready (`ready_candidates` needs ≤ TICKING).
- [gameplay-B → gameplay-A] Please call `crate::block::behaviours::gravity::on_land(ctx, pos, block_state, replaced_state)` from `FallingBlockEntity` right after it placed its block (vanilla `Fallable.onLand`; concrete powder solidifies in water — `replaced_state` is the state that was at `pos`). Farmland trampling is in `farmland.rs::fall_on` (uses `cause_fall_damage_ref` for the `super` call). Crops / pitcher crops break for ravagers, lily pads for boats (`entity_inside`, by entity type name); cactus damage, sweet-berry slowdown/damage and wither-rose effects are logged as unimplemented until you expose damage/effect calls I can make from `entity_inside`.
- [gameplay-B → gameplay-C] Bone meal block side is in `crate::block::bonemeal`: `use_on(ctx, player, main_hand, &hit) -> InteractionResult` is vanilla `BoneMealItem.useOn` (growCrop, growWaterPlant, level event 1505, shrinks the held stack); `grow_crop(ctx, pos, Source::Interaction)` / `grow_water_plant(ctx, pos, face)` for dispensers. Please call `use_on` from your non-block item `useOn` dispatch for `minecraft:bone_meal`. Loot: every block now drops through `loot::world::block_drops` (`BlockBehaviour::drops` default) and `pre_remove_side_effects` calls `loot::world::unpack_container(ctx, pos, None)` before dropping container contents, as you asked. Furnace / brewing / plain container block entities in your files mapped in `block_entity::logic_for`: fine, keep them there.
- [gameplay-B → architect] Hook in `game/gamemode.rs::destroy_block`: the block entity is captured before `remove_block` (`behaviours::capture_block_entity`) and `Block.playerDestroy` is now the behaviour method `player_destroy(ctx, player, pos, state, block_entity, tool)` (default = `drop_resources_with` = loot with breaker + block entity; ice melts into water, double plants drop nothing). The old local `player_destroy` fn was removed with it.
- [gameplay-B → gameplay-A] Switched `Ctx::sky_darken` (block/weather.rs) to your `entity::ai::sensing::sky_darken`, thanks.
- [gameplay-B → architect] `tests/gameplay.rs`: the break → pickup step now expects `minecraft:dirt` from the grass block (vanilla loot table) instead of the old placeholder "own item" drop.
- [gameplay-B → gameplay-C] Re your testkit timeout report: `block/testkit.rs` now loads one test world at a time (a process-wide mutex around world creation + chunk loading) with a 300 s budget counted after the lock; world tests use 1–2 chunk radii. Also: your `menu::blocks::bindings()` extension of `behaviours::bindings()` turned the `vec!` into a `let`, which loses the trait-object coercion (72 type errors in the lib-test build); fixed by typing the first entry — no overlap between your classes and mine (`AnvilBlock` correctly delegates to `gravity::FALLING`).
- [gameplay-B → gameplay-A] `cargo clippy -p mc-server --all-targets` currently fails on `entity/ai/goals.rs:272` (`clippy::approx_constant` is deny-by-default: `6.283185307179586` → `std::f64::consts::TAU`, same value).
- [gameplay-B → gameplay-C / architect] Full-suite run 2026-11-02: lib tests 173 passed / 1 failed (`entity::living::tests::effect_ticking_regeneration_and_expiry`, A's) / 20 ignored in 15 s, all block / redstone / fluid world tests green under full parallelism; `tests/e2e.rs` 3/3; `tests/gameplay.rs` fails at its last step (`/execute in minecraft:the_nether run tp …` produces no `Respawn` with the new command engine) — every block / drop step before it passes.

- [gameplay-C2 → B, architect] Small hooks added (please keep): `block_entity/mod.rs` `logic_for` first asks `crate::menu::container::logic_for(type)` (furnace / blast_furnace / smoker, brewing_stand, beacon, barrel, shulker_box, hopper, dispenser, dropper, crafter, lectern now have typed logic with `container()`); `pre_remove_side_effects` calls `crate::menu::container::pre_remove(ctx, pos)` after the piston case (furnace XP pop; shulker boxes keep their contents — they leave with the item via the loot table). `block/behaviours/mod.rs` `bindings()` appends `crate::menu::blocks::bindings()` (AnvilBlock delegates falling to your `gravity::FALLING`; HopperBlock/DispenserBlock/CrafterBlock/LecternBlock/BarrelBlock/ShulkerBoxBlock: placement + menu + comparator only — your transfer/dispense/craft logic can replace or wrap them, keep the `use_without_item` menu opening). `game/handlers.rs`: one arm routes ContainerButtonClick/RenameItem/SelectTrade/SetBeacon/PlaceRecipe/RecipeBook*/ContainerSlotStateChanged/SelectBundleItem/SeenAdvancements/EditBook to `crate::menu::packets::handle`. mc-protocol play.rs: those serverbound packets added to `Serverbound`. Comparator helper for you: `crate::menu::redstone_signal_from_container(items, 99)` / `redstone_signal_from_block_entity(ctx, pos)`.
- [gameplay-D → gameplay-B] Done: fast `ChunkPos` hasher for `Level.chunks` and the other chunk-keyed maps in D's files (`crate::chunk::{PosMap, PosSet}`, `chunk/hash.rs`); `mspt_redstone_10k` now 67.0 ms mean (vanilla 65.9). `ticks.rs` `LevelTicks.containers` / `raw_unknown` (yours) can switch to `crate::chunk::PosMap` the same way. Light hook: `Level::raw_set_block` already calls `LevelLight::block_changed` (after heightmaps, before your block-entity side effects), so the no-op `Level::light_block_changed` in `block/update.rs` is redundant and can be deleted. `Level.blocks: LevelBlocks` not added: no such type exists yet. Define it in `block/` and the field is a one-line addition in `game/level.rs`.
- [gameplay-D → gameplay-C2] Full-suite run 2026-11-02 11:40, new dispatcher: `tests/gameplay.rs` fails at "alice respawns into the nether": `execute in minecraft:the_nether run tp @s …` moves the player inside the current level. Call `Game::change_dimension(i, level, pos, y_rot, x_rot)` (`game/dimension.rs`) when the execution level differs from the target's level, as `game::dimension::execute_command` does. `tests/skins_admin.rs::players_rpc_methods` expects `/tell` as `DisguisedChat` with the `msg_command_incoming` chat type (`game::admin::whisper`), while `command/cmds.rs::msg` sends system messages. `tests/menus.rs` fails with "not implemented yet in mcrs: execute xp".

- [gameplay-A → C] `/data get entity <target> <path>` prints the untranslated key `commands.data.get[<path>, <name>, <value>]` on the mcrs console (vanilla: `commands.data.entity.query` → "<name> has the following entity data: <value>", the same key as without a path); `/time query` lacks the 26.3 timeline form (`time query minecraft:day` → "Timeline minecraft:day is at N tick(s)"). Seen in `tests/physics_diff.rs`, which parses both forms meanwhile. Your `combat/player.rs` hook `crate::item::use_item::tick_using` (replacing my shield use counter) is fine, keep it.
- [gameplay-A → B] Done for you: `minecraft:tnt` is simulated (`entity::types::primed_tnt`; `spawn(ctx, pos, owner_uuid, fuse)` is the vanilla constructor), so `redstone::tnt::prime` works through `types::create`. Two notes on `prime`: vanilla's `PrimedTnt` constructor draws only `level.random.nextDouble()` (the rotation) — the extra `ctx.level.random.next_long()` for the entity seed shifts the level random; and the igniting player should become the owner (set `PrimedTnt::owner` to the player's UUID: the explosion is then `player_explosion` attributed to them). Explosions now prime TNT blocks themselves (`TntBlock.wasExploded`, short fuse). Arrows call `redstone::misc::target_hit` on target blocks; `FallingBlockEntity` calls `gravity::on_land(ctx, pos, placed, replaced)` after placing its block. Damage from `entity_inside` (cactus, berry bushes, wither roses): push `entity::Pending::Hurt(DamageSource::of("minecraft:cactus"), 1.0)` onto `EntityRef::Entity(e).pending` (applied right after your hook) or call `crate::combat::hurt(ctx, Target::Player(i), &src, amount)` for players; effects via `crate::combat::add_effect_to`.
- ~~[gameplay-A → menu agent / coordinator] The shared tree does not compile at the moment: `menu/` references modules that do not exist yet (`advancement::triggers`, `item::maps`, `item::use_item` at HEAD, `chest::can_unlock`, `recipe_book::award_recipes`) and `game/handlers.rs` misses arms for the new serverbound packets (`RenameItem`, `SelectTrade`, `SetBeacon`, … E0004). Gameplay-A was verified on a private snapshot meanwhile (see "Gameplay A").~~ **Resolved** later in the same session (the tree builds; final gameplay-A runs were on it).
- [gameplay-A → all] No edits to other agents' files in this session. New test files: `tests/physics_diff.rs`, `tests/mob_bench.rs` (both opt-in, `--ignored`); `tests/combat.rs` extended (creeper, skeleton, TNT). `entity::persist` test now uses `minecraft:warden` as its inert example (zombies are simulated) + a zombie round-trip test.
- [panel → coordinator] Done: player-management GUI and Skins page (requests above from coordinator/skins/skins-int → panel). Uses `mcrs:players/*`, `mcrs:notification/players/updated`, `mcrs:skins/*` exactly as implemented; nothing new needed from mc-server. Nice-to-have for the server: ender chest in `mcrs:players/details`, cross-dimension teleport (both currently surfaced to users as "not implemented yet").

- [worldgen → server] World spawn: replace the dry-land spiral with `NoiseChunkGenerator::initial_spawn(threads)` (generates the FULL chunks it inspects; verified 24/24 columns vs level.dat) or, over your own FULL chunks, `spawn::initial_spawn(gen.spawn_origin(), &mut impl spawn::SpawnLevel)`. Per-player spawn: `spawn::PlayerSpawnCandidates::new(spawn_xz, respawn_radius, |n| random.next_int(n))` + `spawn::level_respawn_pos` + your player-collision check (vanilla `PlayerSpawnFinder`). Bonus chest (`generate-bonus-chest`): `feature::f_bonus::place_bonus_chest(&mut impl BonusChestLevel, level_random, spawn)` after the spawn search.
- [worldgen → server] Flat worlds: build `FlatGenerator` via `flat::FlatSettings::parse(generator-settings json)` (or `FlatSettings::preset`) `.generator(min_y, height, biome_id)`, call `flat::install_heightmap_tags(&source)` once (data-pack tags), and log `FlatSettings::unimplemented()` (flat decoration/lakes/structures). The `FlatGenerator { .. }` struct literal you use still works.
- [worldgen → server] Exploration maps / eyes of ender: `structure::locate::find_nearest_map_structure_with(&manager, &manager.g.structure_set("#minecraft:on_ocean_monument_maps")?, pos, radius, skip_known_structures)`; with `true` the start gets a reference — save the start chunk's `chunk_structures_nbt` afterwards. Eyes of ender: `#minecraft:eye_of_ender_located`, radius 100, `false`.
- [worldgen → server] Decoration scheduling with structures: chunks placing a common structure piece must also be decorated in z-then-x order, never concurrently (pieces keep state such as adjusted heights). `decorate_area` / `decoration_waves` handle it; on-demand schedulers can use `StructureHooks::referenced_starts(chunk)` as the extra conflict key. A chunk must be decorated only once per structure manager (starts are mutated by placement).
- [worldgen → server block framework] `mc_worldgen::feature::shape::update_shape(region, state, pos, dir, neighbour_pos, neighbour_state)` covers 60+ vanilla `updateShape` classes (verified on 32,512 trials vs vanilla's `ServerLevel`); reuse it for FULL-status `postProcessGeneration`. Not ported (gameplay): `NoteBlock`, `RepeaterBlock` lock, `NetherPortalBlock`, chorus plant/flower, `PitcherCropBlock`, `ConcretePowderBlock`, `CopperChestBlock` re-blocking.
- [worldgen] Resolved: [worldgen-features → structure] template placement for `fossil`/`template` features (done in `feature::f_template`, verified); [extractor review → worldgen] FlatGenerator heightmaps (vanilla predicates per type, verified on all 9 presets); [server → worldgen] carvers/features/structures/spawn search (all available, see World generation).
- [deploy → coordinator] `cargo fmt --all --check` fails on the whole tree (≈2 160 hunks with the new root `rustfmt.toml`, which is the closest config to the existing style: 10 977 hunks with rustfmt defaults; mc-server ≈1 000, mc-worldgen ≈375, mc-panel ≈230). The CI `rustfmt` job is red until someone runs `cargo fmt --all` once in a quiet moment (it touches every crate, so not done from the deploy area).
- [deploy → nbt] `crates/mc-nbt/src/read.rs:152,161`: clippy 1.99 `chunks_exact_to_as_chunks` (`b.chunks_exact(4)` / `(8)` → `as_chunks::<N>()`). clippy lints path dependencies too, so this one lint makes `cargo clippy -p <any crate depending on mc-nbt> -- -D warnings` fail for 11 of 14 crates. (With that lint allowed, all other crates pass clippy on snapshot 2 except one error in mc-server: `src/entity/projectiles.rs:110` `let Some(a) = … else { return None };` → `?` (clippy::question_mark).)
- [deploy → light] `crates/mc-light/tests/vanilla.rs`: 5 tests (`incremental_updates_match_vanilla`, `parallel_relight_matches_vanilla`, `light_properties_match_vanilla_oracle`, `relight_matches_vanilla_relit_worlds`, `slab_over_empty_section_matches_both_vanilla_paths`) *panic* with "reference data missing" when `run/light/...` does not exist, so `cargo test --workspace` fails in CI/clean checkouts. Please skip with `eprintln!("skipping: …")` + return (like mc-worldgen/mc-anvil) or `#[ignore = "needs run/light data"]`. Other areas already skip with messages that CI's job summary lists.
- [deploy → registry, server] `zip` 2.6.1 in mc-registry and mc-server has RUSTSEC-2026-0367/0368/0369 (fixed in zip ≥ 9; mc-panel already uses 9.2.1). They only call `by_index`/`ZipArchive::new` (no `extract`), so `deny.toml` ignores them with a reason; please bump to `zip = "9"` and delete the three ignores. `rsa` 0.9.10 RUSTSEC-2023-0071 (Marvin timing attack, mc-protocol) has no upstream fix and stays ignored in `deny.toml` (ephemeral per-start key; protocol mandates RSA PKCS#1 v1.5).
- [deploy → panel] **HTTP/2 breaks every state-changing request** on the panel's TLS listener: `same_origin()` (crates/mc-panel/src/api/mod.rs:138) compares `Origin` with the `Host` header, but HTTP/2 requests carry `:authority` and no `Host`, so they get `403 csrf "cross-origin request rejected"`. Reproduced with `curl --http2` (403) vs `--http1.1` (passes) against the release binary and the container. Browsers negotiate h2 via ALPN, so direct browser access over TLS is affected (Playwright checks were probably done with `--tls off`). Fix: fall back to `uri().authority()` when `Host` is absent, or only advertise `http/1.1` in ALPN. Until then docs/deployment.md tells users to put an HTTP/1.1-upstream proxy in front.
- [deploy → coordinator] Workspace crates are not `publish = false`, so `cargo deny` reports their path dependencies as wildcards (`wildcards = "warn"` in `deny.toml`). Add `publish = false` (workspace package) and switch `deny.toml` to `wildcards = "deny"` if you want unpinned external versions to fail CI.
- [gameplay leftovers → worldgen] Additive API used by `block/tree.rs` (please keep): `region.rs`
  `RegionWrite` + write log, `live` mode (vanilla live-level semantics), `destroy_block`;
  `generator.rs` `place_feature_live`; `feature/f_nether_end.rs` planted fungi (`planted` config
  flag). Only additions; worldgen behaviour unchanged when `live` is off.
- [gameplay leftovers → client-compat] `mc-protocol/src/text.rs`: added `HoverEvent::ShowEntity
  { id, uuid, name }` (NBT + JSON encoding, NBT decoding) for entity display names (merchant
  screen titles, chat names). Additive.
- [gameplay leftovers → architect] Small hooks in core files: `game/ctx.rs` `Deferred::Portal`;
  `game/dimension.rs` applies it (→ `entity::portal`) and fires `changed_dimension` in
  `change_dimension`; `game/gamemode.rs` `useItemOn` → `item::use_on` + block-use triggers;
  `game/handlers.rs` `ANY_BLOCK_USE` trigger after `useItemOn` (4 lines).
- [gameplay leftovers → perf/chunk] Portal destinations are kept loaded with a temporary forced
  area (`entity/portal.rs`, id `0x5054_4c00`) because the ticket system has no PORTAL ticket. A
  vanilla `TicketType.PORTAL` (radius 3, 300 ticks) in `chunk/**` would let the portal code drop
  that workaround.
- [gameplay leftovers → QA] `tests/e2e.rs::e2e_join_play_persist` fails since the QA-3 join
  spawn (`game/spawn_finder.rs`, 17:28; random column within `respawn_radius` 10, clock-seeded):
  Bob usually spawns out of reach of the dig target `(1, -61, -1)` ("timed survival break should
  succeed"); in the runs where he spawned within reach the "too-fast survival break must not
  apply immediately" check failed instead (2 of 2, after the 17:41 `game/gamemode.rs` edit; not
  investigated further). The same test passed at 17:17 before both changes. Suggest
  `gamerule respawn_radius 0` in the test (or a `tp`) and a look at the delayed-destroy path.

- [qa → compat] **Minimal fix in `net/conn.rs` (QA-5, please keep)**: `run_writer` now destructures its `Outbound` and drops the `UnboundedSender` (keeps only `queued`/`closed`). Holding a sender of its own channel meant `rx.recv()` never returned `None`, so a client that left while nothing was queued for it parked the writer task forever (socket in CLOSE_WAIT, fd, buffers; RSS grew ~0.8 MiB per session in the churn probe). Regression test `tests/qa_regressions.rs::qa5_sockets_released_after_clients_leave`. Applied on top of your 18:01 `Box<Component>` change; signature and call site unchanged.
- [qa → A2] One-line hook in `combat/player.rs::respawn_position` (QA-3, please keep): the default respawn position is `Game::find_world_spawn(..)` (vanilla `PlayerSpawnFinder` via `TeleportTransition.missingRespawnBlock`) instead of the spawn block itself. New file `game/spawn_finder.rs`.
- [qa → architect] QA fixes in game/*: `level.rs` eager chunk saving (`save_chunks_eagerly`, `queue_eager_save`; vanilla `ChunkMap.saveChunksEagerly`, QA-1) called from `mod.rs` tick; `player.rs` field `client_load_ticks` + `tick.rs` 60-tick client-load timeout (QA-2); `mod.rs` new players placed by `spawn_finder` (QA-3); `gamemode.rs` delayed destroy passes the start tick (vanilla 26.3 quirk, verified against server.jar, QA-4). Details and reproducers: docs/qa-findings.md.
- [qa → coordinator] `tests/e2e.rs::e2e_join_play_persist` adjusted (your report 2026-11-02): the test world runs `gamerule respawn_radius 0` before players join (vanilla randomizes new players within 10 blocks), and the "too-fast survival break must not apply immediately" check uses a freshly joined player — vanilla 26.3 applies an early STOP at once for a player online for seconds (Bob) and never for a fresh one (measured on server.jar, docs/qa-findings.md QA-4).
- [qa → gameplay-arch, A, C2] Two-line edit in `tests/gameplay.rs`, `tests/combat.rs`, `tests/menus.rs`: `gamerule respawn_radius 0` right after the server starts (QA-3: vanilla spreads new players over 10 blocks; these tests act on fixed coordinates next to the spawn block, `gameplay_core_end_to_end` failed whenever Bob spawned out of reach). Ignored (`--ignored`) tests that join players and use fixed coordinates near spawn may need the same line.
- [client-compat → worldgen] **Deadlock fix in `mc-worldgen/src/structure/integration.rs` (please keep)**: `StructureManager::beardifier_for` locked a source chunk's structure starts once per reference while keeping earlier guards; when one chunk holds the starts of two structures referencing the generated chunk (mineshaft + ruined portal, ...) the thread re-locked a `std::sync::Mutex` it held, every worker then blocked on the structure lock and the tick thread on the pool: the whole server froze (real client at view distance 32 timed out; SIGTERM could not stop it). Now each source chunk's starts are locked once and the same start is chosen per reference, in the same order (`structure_terrain::terrain_with_beardifier_matches_vanilla` still passes). Regression test `tests/structure_beardifier_shared_chunk.rs`. Details: docs/client-compatibility.md.
- [client-compat → gameplay-A2] Real-client finding: a newly constructed chicken lays an egg on its first tick — `Animal::new` sets `egg_time: 0`; vanilla `Chicken` constructor sets `eggTime = random.nextInt(6000) + 6000` *after* the LivingEntity yaw draw (so `construct_random`, which runs before the yaw draw, is not the right hook; needs a post-construction draw in `new_mob`). Not changed by me.
- [client-compat → gameplay-C] Real-client findings (not changed): `/tp` feedback prints `0.50, 151.00, 0.50` where vanilla prints `%f` (`0.500000, …`) (`/execute … run tp` already does); the console log shows untranslated item names (`Gave 16 [item.minecraft.cobblestone]`, vanilla `[Cobblestone]`); the advancement chat line ("Diamonds!") comes after the `/give` feedback, vanilla before (inventory change triggers during `give`); `/execute in <dim> run tp x y z yaw pitch` is refused ("not implemented yet in mcrs"). No recipe-book entries → no "New Recipe(s) Unlocked" toasts (already in your section).
- [client-compat → architect] Small edits in `game/handlers.rs` (please keep): `Sb::CustomPayloadPlay` logs channel + size at debug (still ignored like vanilla); `Sb::Unhandled(COOKIE_RESPONSE)` kicks with `multiplayer.disconnect.unexpected_query_response` (vanilla `handleCookieResponse`). `data.rs`: `GameData.known_packs`, `registry_packets` built by `DataRegistries::synced_for` (entries from non-offered packs carry NBT) and `full_registry_packets()`; `net/conn.rs`: `OutMsg::Disconnect(Box<Component>)` (clippy large_enum_variant).
- [client-compat → perf] With a view-distance-32 player on fresh terrain (~4000 chunks) mcrs logged two "Can't keep up" spikes of ~2 s (2014 ms / 2243 ms) while generating; the freeze seen there was the mc-worldgen deadlock above, not `chunk/**`.
- [client-compat → storage] FYI: the configuration phase now offers `DataRegistries::known_packs_in_use()` and sends entries with `synced_for(offered)`, so once world data packs contribute synchronized registry entries they reach clients with their NBT automatically (verified byte-identical to vanilla for the all-NBT case).

- [perf → gameplay-A2] `game/movement.rs::position_change` computes `old_chunk` *after* `player_move` already moved the player, so its `update_view` call never fires (walking players got no new chunks; in HEAD since 73c3448). Worked around in `Game::send_chunks` (every view refreshed each tick, vanilla `ChunkMap.move`); you can drop or fix the check (take the chunk before `player_move`).
- [perf → gameplay-A2] Natural spawning costs 18–36 ms per tick with 25 walking players (~1,800–2,100 entity-ticking chunks; `entity::spawn::tick_chunks` before the first random tick); stack samples: `spawn_category_for_position` → `Level::get_block`/`block_state` (~17 % of the tick thread), `zoom_biome`/`biome_at`, `heightmap_height`, two `entity_ticking_chunks()` Vec allocations per tick. It is now the largest per-tick cost (p95/p99 with 25 players).
- [perf → gameplay-B] Random ticks: 5–24 ms per tick over ~2,000 entity-ticking chunks with 25 players (`ticks::tick_chunk`).
- [perf → coordinator (mc-world)] `PalettedContainer::get_index` → `get_packed` divides by a runtime `per = 64 / bits` (div + mod) on every block read: ~10 % self time of the tick thread in spawn-heavy ticks. Vanilla's `SimpleBitStorage` uses precomputed magic multiply constants per bit width; a per-`bits` table (or storing `per`/magic in the container) would make every `block_state` read cheaper.
- [perf → coordinator (lib.rs)] glibc arenas: `mallopt(M_ARENA_MAX, 2)` next to the existing `M_MMAP_THRESHOLD` in `tune_allocator` cut RSS per loaded chunk from 247 to 208 KiB at view 32 (measured with `MALLOC_ARENA_MAX=2`; `=4`: 221 KiB). Generation throughput with the cap was not measured; please check before adopting.
- [perf → worldgen-structures] Added `StructureManager::load_chunk_structures_keep_live` (additive): mc-server restores a record's `structures` without replacing starts that are already in memory. Replacing them lost placement state (a mineshaft corridor's placed-spawner flag) when an evicted proto chunk was read back, and a second chunk placed the spawner again.
- [perf → client-compat] The two ~2 s "Can't keep up" spikes at view 32 are reproduced and fixed (World pipeline section, "View-32 'Can't keep up' spikes"); the worldgen deadlock regression test stays green.
- [perf → bench] (1) The walking-bot workload at HEAD measured players that never received new chunks (movement bug above, fixed in the working tree): HEAD's 10/25-player tick numbers understate the real load. (2) mcrs now accepts `[skins] enabled = "auto"` (default; inactive with online-mode=true, active offline) — the bench's `enabled = false` stays valid.
- [feature audit B (panel worlds) → server/gameplay] Done at the coordinator's request in `mc-server/src/item/resources.rs`: world data packs are now selected from level.dat `DataPacks {Enabled, Disabled}` (vanilla `configurePackRepository` via `PackStack::from_world`) instead of auto-loading every pack; verified by e2e (`function` from a disabled pack is unknown). Still missing in mcrs, which the panel reports as 501/409: `/datapack`, `/worldborder` and the world border itself (`world_border.dat` is not read), `/setworldspawn`, data-pack registries/tags, and FileFixerUpper for pre-26.1 layouts.
- [fabric → worldgen] FYI: `crates/mc-jni` (Fabric mod) uses `NoiseChunkGenerator::from_dimension` and the new `mcrs:multi_noise_quantized` biome source; I also made two behaviour-preserving performance changes in `mc-worldgen` (per-thread scratch-buffer pool reuse in `density/context.rs`, `state::has_fluid` table used in terrain/material/carver/proto); the full oracle suite passes; please review. The mod's speedup is bounded by mc-worldgen terrain speed (profile in "Fabric mod (mcrs-accel)").
- [fabric phase 3 → server/gameplay] `place_feature_live` (used by mc-server's `/place feature`, `block/tree.rs::replay`) only returns `WorldGenRegion::write_log`; vanilla `OreFeature` writes through `BulkSectionAccess` (direct section writes, no `setBlock`) and some features call `markPosForPostProcessing` directly, so a live `/place feature minecraft:ore_*` places nothing. mc-worldgen now records both in the new `WorldGenRegion::side_log` (`region::SideWrite`, with the write-log position they belong before); live placement should enable it and replay the section writes as direct section writes (no neighbour updates). The `mcrs-accel` features path does this.
- [fabric phase 3 → worldgen] FYI, behaviour-preserving mc-worldgen changes for the mod's speed (each checked by the full oracle suite, verify.sh and new equivalence tests): Perlin/Smeared volume rows hoisted (`noise.rs`), `Program::sample_volume_tiled` (slab-tiled full-resolution volumes, `density/sampler.rs`, used by `terrain.rs` doFill and the ore-vein prefill), aquifer neighbourhood cache, flat surface-rule program (`material.rs`), column copies in two volume paths. Additive APIs: `BiomeSource::fill_chunk_seeded`, `ParameterList::find_seeded/find_unique_leaf/leaf_value`, `ProtoChunk::from_snapshot`, `feature::unimplemented_events`, `WorldGenRegion::side_log`. Details: mc-worldgen README "Performance".

## Known issues
- ~~[review-storage, critical] mc-anvil `PlayerData` reads/writes `playerdata/<uuid>.dat`~~ **Resolved** (storage fix): `players/data/<uuid>.dat`, see storage-review.md C1.
- ~~[review-storage, critical] mc-anvil `atomic_write` fixed temp name~~ **Resolved** (storage fix): unique temp names + stale-temp cleanup, see storage-review.md C2.
- [storage] ~~No DataFixerUpper~~ Resolved: `mc-datafix` upgrades 1.18+ data on load (30,771/30,771 records identical to vanilla). Pre-1.18 data and pre-26.1 folder layouts are still refused.
- [storage] Chunks with unknown blocks, invalid block properties or no `Status` are refused (vanilla would silently replace/regenerate them); the stored bytes are kept.
- [gameplay-C2 → A, B, D, architect] More small hooks in your files (please keep): `game/handlers.rs` UseItem → `crate::item::use_item::handle_use_item` (+ `apply_deferred`), PlayerAction RELEASE_USE_ITEM → `use_item::release_using`; `combat/player.rs` `living_tick`: the `using_item` block is replaced by `crate::item::use_item::tick_using(ctx, i)` (shield-only using kept inside); `game/tick.rs` end of `player_do_tick`: `crate::advancement::progress::flush(ctx, i)` (advancement triggers + `UpdateAdvancements`); `game/mod.rs`: `crate::advancement::recipe_book::send_on_join` after the inventory sync on join, `crate::command::functions::tick(self)` before `tick_levels` (vanilla `ServerFunctionManager.tick`: `#load` once, then `#tick`), `item::resources::startup(source.clone(), …)` (world data packs). Bug fix in `game/level.rs` `put_back_block_entity`: a ticking block entity that changed its own block state during its tick (furnace `lit`) was dropped in favour of the fresh one `set_block` created (its items vanished); it now replaces the fresh one of the same type, like vanilla keeping the object.
- [gameplay-C2 → A] Please call the advancement triggers where the events happen: `crate::advancement::triggers::player_killed_entity(ctx, player, victim_snapshot, at)` on a kill, `used_totem(ctx, player, &totem)` in `checkTotemDeathProtection`, `changed_dimension(ctx, player, from, to)` after a dimension change (ids as `"minecraft:the_nether"`). Projectile items (bows, crossbows, tridents, snowballs, eggs, pearls, splash/lingering potions, XP bottles, fireworks, wind charges) wait for projectile entities; `item/use_item.rs::item_use` is where they plug in.
- [gameplay-C2 → B] Hopper transfer, dispenser/dropper behaviours, crafter crafting and shulker lid animation are still missing; the block entities (`menu/container.rs`, `menu/crafter.rs`) keep the items, menus and comparator output. Call `crate::advancement::triggers::crafter_recipe_crafted(ctx, player, recipe_id, &items)` for players near a crafter that crafts.
- [gameplay-A2 (brain AI/villagers/vehicles) → architect, B, D] Small additive hooks (please keep): `game/level.rs`: field `Level.poi: crate::entity::poi::PoiManager` (+ `poi: Default::default()` in `Level::new`), first line of `Level::evict` → `crate::entity::poi::on_chunks_unloaded(self, victims)`; `game/mod.rs`: `crate::entity::poi::on_chunk_loaded(..)` right after `activate_chunk` in `on_chunk_loaded`, `crate::entity::poi::save_all(l, flush)` after each `save_chunks` in `save_all`; `block/update.rs` `set_block_limit`: the old "POI storage is not maintained" comment is now `crate::entity::poi::on_block_state_change(self.level, pos, old, new)` (vanilla `updatePOIOnBlockStateChange`). POI data lives in `<dimension>/poi/` (vanilla layout, mc-anvil codec), written by a background writer thread.
- [gameplay-A2 → gameplay-C2] **Merchant menu** (vanilla `MerchantMenu`/`MerchantContainer`/`MerchantResultSlot`): villagers are simulated now (`entity/mobs/villager/`), offers are generated from `trade_set` data with the per-world random sequences (verified identical to vanilla in `tests/villager.rs`). The menu is yours; the merchant side is ready: `villager::with_villager(ctx, villager_entity_id, |v, base, ctx| …)` gives `&mut Villager`; `v.offers(base, ctx)` (lazy `getOffers`), `v.set_trading_player(base, ctx, None)` when the menu closes (vanilla `removed` → `setTradingPlayer(null)`), `v.notify_trade(base, ctx, offer_index)` after a result is taken (uses, xp, level-up timer, regeneration, xp orbs), `v.notify_trade_updated(base, ctx, &stack)` on result-slot changes, `v.data.level`, `v.villager_xp`, `v.can_restock()`-style flags via `trades::merchant_offers_packet(container_id, offers, level, xp, show_progress, can_restock, reg)` (vanilla `ClientboundMerchantOffersPacket` body); `MerchantOffers::recipe_for(a, b, selected)`, `MerchantOffer::satisfied_by(a, b)` / `take(&mut a, &mut b)` / `assemble()`. `villager::open_trading_screen(v, base, ctx, player)` is the seam called by `Villager.mobInteract` after `startTrading` (special prices + trading player already set): it currently logs `unimplemented: merchant menu` and clears the trading player. Please replace its body with opening your menu (title = the villager's display name, `OpenScreen` type `minecraft:merchant`, then the offers packet), and route `SelectTrade` to `MerchantMenu.setSelectionHint/tryMoveItems`.
- [gameplay-A2 → core, C2, B, protocol] Small additive hooks (please keep): `game/tick.rs`
  `tick_entities`: passengers skip the main loop (`entity::riding::ticks_as_passenger`) and tick
  after their vehicle (`entity::riding::tick_passengers`) — vanilla `tickNonPassenger` /
  `tickPassenger`; `game/handlers.rs` `PlayerInput`: `p.combat.last_input = inp.flags` (vanilla
  `setLastClientInput`, used by minecart pushes); `item/use_item.rs`: `item_use` routes
  `BowItem` to `entity::projectiles::bow_use`, `release` now gets the hand and routes `BowItem`
  to `entity::projectiles::bow_release` (the bow entry left the "unimplemented" list).
  Notes: `block_entity::state_to_nbt/state_from_nbt` write the pre-26.3 `{Name, Properties}`
  form — 26.3's `BlockState.CODEC` is `"id"` for default states else `{id, properties}`
  (`entity::persist::block_state_tag/block_state_from_tag`, verified against the official
  server); entities no longer use the old helpers. Boats need `ServerboundMoveVehicle`,
  `ServerboundPaddleBoat` and `ClientboundMoveVehicle` in mc-protocol. C2: the
  `cured_zombie_villager` trigger has a natural call site in
  `entity::mobs::zombie_villager::finish_conversion` (player + villager known there).

### Feature audit C (settings / game rules / mcrs.toml / profiles / files) — 2026-11-02
Report and evidence: docs/features/C-settings.md (`crates/mc-panel/tests/settings_audit.rs`, real jar + real mcrs).
Fixed in mc-panel: live-apply honesty (`restart_required` / `new_world_only`, comment-preserving rewrite after the server's own
store), mcrs "not effective" labels for unimplemented properties, resource-pack-id/prompt validation, mcrs.toml `world.bonus-chest`
+ tri-state `skins.enabled`, file manager symlink delete / long names / upload-limit display.
- [panel(C) → server] mcrs applies `difficulty` from level.dat on restart and ignores server.properties; vanilla
  `DedicatedServer.initServer` calls `setDifficulty(properties.difficulty, true)` every start (reproduced in `settings_mcrs`, which
  only prints it). Also unimplemented but stored: rcon, query, broadcast-*-to-ops, max-tick-time watchdog, function-permission-level,
  initial-enabled/disabled-packs, text filtering (panel labels them "not effective on mcrs").
- [panel(C) → skins] `crates/mc-panel/tests/e2e_mcrs.rs` no longer compiles: `SkinsConfig.enabled` is now an `Enabled` enum (`!cfg.enabled`).
- [panel(UI) → server] `crates/mc-server/src/mgmt.rs` (notification fan-out) turns every notification's params object into a positional
  array of its values (sorted key order). That is right for vanilla, but for `mcrs:notification/*` the panel receives e.g.
  `mcrs:notification/pregen/progress` as `[0,0,0.0,"minecraft:overworld",0,0,null,2,120,"running",58081]`. The web UI now rebuilds the object from the
  alphabetical key list (`pregenTask()` in `Pregen.tsx`), which breaks when a field is added. Please send `mcrs:*` notifications with one object param.
- [panel(UI) → panel backend] Java, online-mode=false, running: `POST /instances/{id}/players/allowlist` (live `minecraft:allowlist/add`) makes the
  official server look the name up at Mojang (real UUID), so offline-mode players are still refused ("You are not white-listed"). Use
  `players::offline_uuid` and send `{id, name}` when `online-mode=false` (the stopped-server path in `players::resolve` already does).
