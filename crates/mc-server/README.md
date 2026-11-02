# mc-server (`mcrs`)

A Rust dedicated server for Minecraft Java Edition **26.3** (protocol 777). It is meant as a
drop-in replacement for `java -jar server.jar nogui`: same directory layout, same
`server.properties`, same user-list files, same console commands (subset), same Management
Protocol endpoint.

## Usage

```sh
cargo build --release -p mc-server          # binary: target/release/mcrs
cd my-server-dir                             # contains (or will get) server.properties, eula.txt, world/
cp /path/to/your/official/server.jar .       # vanilla data is read from YOUR jar (never redistributed)
mcrs --nogui                                  # first run writes eula.txt; set eula=true and run again
```

Options: `--port N`, `--world NAME`, `--universe DIR` (server directory, default `.`),
`--vanilla <server.jar|extracted dir>` (default: `./server.jar`, then `$MCRS_VANILLA`),
`--threads N` (worker pool size, default = CPU count), `--version`. Logging (docs/logging.md): the
console and `logs/latest.log` use the official server's layout `[HH:MM:SS] [thread/LEVEL]: msg` and
its rotation (`logs/YYYY-MM-DD-N.log.gz`); `logs/debug.log` is the detailed log (module, ms,
size-rotated); levels in `mcrs.toml` `[logging]` or `MCRS_LOG` / `MCRS_DEBUG_LOG`. Panics write
`crash-reports/crash-<time>-server.txt` (src/logging/). Every stdin line is a console command;
`stop` (or SIGINT/SIGTERM) saves and shuts down.

### Connecting a real client

Start mcrs, then in the official 26.3 launcher: Multiplayer → Add Server → `localhost:<server-port>`.
With `online-mode=true` (default) the client must be logged in to a Microsoft account and the
server must reach `sessionserver.mojang.com`; for local testing set `online-mode=false`.
Note: vanilla 26.3 defaults `white-list=true`, so either add yourself (`whitelist add <name>` on
the console) or set `white-list=false`.
Real clients tested (vanilla 26.3, Fabric + Fabric API, Fabric + Sodium/Lithium/Iris/Mod Menu/
Xaero's Minimap/JourneyMap/AppleSkin/Jade), the feature matrix and the remaining differences:
docs/client-compatibility.md (scripts in `tools/compat/`).

## Configuration

`server.properties` is read with all 69 keys of `DedicatedServerProperties` and their vanilla
defaults, unknown keys preserved, and written back in `java.util.Properties` format. Keys that
change behaviour in mcrs today: online-mode, prevent-proxy-connections, server-ip/port, motd,
max-players, white-list, enforce-whitelist, network-compression-threshold, view-distance (2..64,
capped by `mcrs.toml` `limits.view-distance-cap`, default 32 like vanilla),
simulation-distance, gamemode, force-gamemode, difficulty, hardcore, level-name, level-seed,
level-type (`minecraft:normal` = the complete vanilla pipeline of mc-worldgen: structure
starts/references, biomes, noise terrain with aquifers, surface rules, carvers, Beardifier,
features, structure pieces, then mc-light lighting; `minecraft:flat` = superflat),
generator-settings (flat layers/biome), generate-structures, spawn-protection,
op-permission-level, allow-flight (reported), enable-status, hide-online-players,
entity-broadcast-range-percentage, player-idle-timeout, pause-when-empty-seconds,
accepts-transfers, rate-limit, chat/command-spam thresholds, sync-chunk-writes,
region-file-compression (deflate/lz4/none; invalid values fall back to deflate like vanilla), log-ips,
resource-pack(+sha1/id/prompt/require), enable-code-of-conduct (`codeofconduct/<lang>.txt`),
management-server-* (TLS not supported), status-heartbeat-interval.
Accepted but not implemented: rcon, query, JMX, text filtering, max-tick-time watchdog.

`mcrs.toml` (engine tuning, spec in docs/mcrs-toml.md): `[threads] worker-threads,
chunk-gen-threads, io-threads`, `[cache] chunk-cache-size, region-cache-size`, `[storage]
compression-level, network-compression-level`, `[limits] view-distance-cap, max-pregen-radius`,
`[metrics] enabled`, `[world] bonus-chest` (new worlds; dedicated servers have no property for it)
are honoured; `lighting-threads` is accepted without effect (lighting runs on the tick thread
with a time budget). Console messages use the `en_us.json` from your server.jar (vanilla wording).
`[skins]` configures the built-in skin restoring (on by default; all keys in crates/mc-skins/README.md);
it can be changed live with `skin config reload` (console / level-4 players) or `mcrs:skins/config/set`.

Files: `eula.txt`, `ops.json`, `whitelist.json`, `banned-players.json`, `banned-ips.json`,
`usercache.json` (vanilla JSON formats and date format), `server-icon.png` (64×64 PNG).

World (`world/`, vanilla 26.3 layout): `level.dat` (+ `level.dat_old` fallback), `data/minecraft/
{world_clocks,game_rules,world_gen_settings,weather}.dat`, `dimensions/minecraft/<dim>/{region,
entities}/*.mca` (via mc-anvil), `players/data/<uuid>.dat`, `session.lock` (held; checked before
every save). Chunks are saved like vanilla: `full` with light, the rings around generated areas at
their intermediate status (`terrain`/`features`/`initialize_light`/`light`, proto entities,
`DUMMY` block entities, `*_WG` heightmaps) so either server can continue them. Records from older
versions (1.18+, DataVersion ≥ 2852) are upgraded with mc-datafix on load and written back at 5023
only after a successful upgrade; pre-26.1 folder layouts are refused (vanilla's FileFixerUpper is
not implemented). Chunk, entity, player or saved-data files that cannot be read or upgraded are
never regenerated or overwritten: the chunk is not generated/sent (error logged), the player is
refused, the server does not start on an unreadable `data/*.dat`.

## Architecture

```
tokio runtime (net)                         tick thread (authoritative, 20 TPS)
 ├─ listener → per-connection task           ├─ drain GameMsg queue (packets, joins, console, RPC)
 │   handshake / status / legacy ping        ├─ time + clocks, keep-alive, teleport timeouts
 │   login (RSA+AES/CFB8, session server)    ├─ chunk pipeline: ticket levels → load/generate jobs,
 │                                           │    light (mc-light), full promotion, post-processing
 │   configuration (known packs, registries, ├─ chunk sending (vanilla PlayerChunkSender rate control,
 │     tags, code of conduct, resource pack) │    nearest first, packets encoded in parallel + cached)
 │   play: reader task decodes → GameMsg     ├─ entity tracking (players): spawn/remove, VecDelta moves,
 │         writer task: compress+encrypt     │    head rotation, position sync
 ├─ management WebSocket (JSON-RPC 2.0)      ├─ autosave every 6000 ticks, pregen driver
 └─ signal handler                           └─ metrics (MSPT history, TPS, counters)
rayon worker pool: chunk loading + upgrades, terrain, decoration (3x3 exclusion, fixed order),
                   proto → full conversion, chunk encoding
rayon I/O pool (io-threads): chunk NBT serialization + region writes (async, tracked in flight)
```

* `src/net/` — `conn.rs` (framing, crypto, compression, outbound queue with 64 MiB backlog cap),
  `login.rs`, `configuration.rs`, `mod.rs` (status, legacy ping).
* `src/game/` — `mod.rs` (tick loop with vanilla catch-up rules, join sequence, chunk views,
  entity tracking), `level.rs` (full chunks, light engine, saving, chunk packet encoding,
  heightmaps), `player.rs`, `handlers.rs` (packets), `commands.rs`,
  `inventory.rs`, `world.rs` (level.dat & data files, game rules), `rpc.rs`, `pregen.rs`,
  `skins.rs` (skin restoring hooks, `/skin`, refresh sequence, `mcrs:skins/*`), `admin.rs`
  (`mcrs:players/*`, tick-thread bridge for async work).
* `src/chunk/` — the chunk status pipeline (vanilla `ChunkMap`/`DistanceManager`/`ChunkPyramid`):
  `tickets.rs` (ticket levels: players 31 within the view distance, pre-generation 33), `drive.rs`
  (per-tick scheduling: loads, structure-start windows, terrain, decoration in deterministic key
  order, `initialize_light`/`light`, `full`, eviction), `jobs.rs` (pool jobs, mc-datafix
  upgrades), `proto_io.rs` (proto chunk ⇄ vanilla NBT), `serve.rs` (ticking-ready chunks,
  `postProcessGeneration`, light updates to clients), `bonus.rs` (vanilla spawn search and bonus
  chest on the pipeline), `hash.rs` (the fast hasher of every chunk-position map, `PosMap` /
  `PosSet`), `tests.rs` (differential and determinism tests). Rules and the determinism
  argument are in `src/chunk/mod.rs`; `initialize_light`/`light` and post-processing run on the
  tick thread under per-tick time budgets.
* `src/light/` — mc-light glue (chunk getter, saved light incl. the sections outside the world,
  packet form).
* `src/mgmt.rs` — Management Protocol server; `src/metrics.rs`; `src/data.rs` (vanilla data via
  mc-registry).
* Gameplay (entities, blocks, block entities, items, menus, physics, scheduled ticks,
  dimensions, the vanilla tick order): `src/{entity,block,block_entity,item,menu,physics}/`,
  `src/ticks.rs`, `src/game/{tick,ctx,tracking,gamemode,movement,dimension}.rs` — module map,
  ownership and how-tos in **docs/gameplay-architecture.md**.

## Management Protocol

Enable with `management-server-enabled=true`, `management-server-port=<port>`,
`management-server-tls-enabled=false`. Authenticate with `Authorization: Bearer <secret>` (or the
vanilla `Sec-WebSocket-Protocol: minecraft-v1,<secret>` + allowed Origin). All `minecraft:*`
methods of the 26.3 schema are served (allowlist, bans, ip_bans, players, operators,
server/status|save|stop|system_message, every serversettings get/set, gamerules), plus:

* `mcrs:metrics` → `{tps, mspt:{avg,p50,p95,p99,max}, players, loaded_chunks:{dim:n}, entities,
  memory_rss_bytes, chunk_gen:{queued, completed_total, per_second}, net:{bytes_in_per_sec,
  bytes_out_per_sec, ...}, uptime_s, ...}`
* `mcrs:pregen/start {dimension, center_x, center_z, radius_chunks}`, `mcrs:pregen/status [{id}]`,
  `mcrs:pregen/pause|resume|cancel {id}` → `{id, state, done, total, chunks_per_sec, eta_s, ...}`;
  notification `mcrs:notification/pregen/progress` (once per second while running).
* Player management (docs/panel-players.md; `player` = online name or UUID): `mcrs:players/details
  {player?}`, `mcrs:players/teleport {player, x,y,z, dimension?, yaw?, pitch?}` | `{player, to_player}`
  | `{player, spawn: true}`, `heal`, `feed`, `gamemode {mode}`, `give {item, count}`, `clear {item?,
  max_count?}`, `message {text}` → `{ok: true, ...}`; notification `mcrs:notification/players/updated`
  (≤ 1/s, on change). `effects/give`, `effects/clear`, `xp`, `spawnpoint`, `kill` and cross-dimension
  teleports return the error `not implemented yet: …` (mcrs has no such mechanics yet).
* Skins (`player` = name or UUID, offline players allowed): `mcrs:skins/config`, `mcrs:skins/config/set
  {config}` (validated; field errors in `error.data`; persisted to `mcrs.toml`; applied live),
  `mcrs:skins/get {player}`, `mcrs:skins/set {player, provider, argument, variant?}`,
  `mcrs:skins/upload {player, png: base64, variant?}`, `mcrs:skins/reset {player}`, `mcrs:skins/list`.

## Built-in skin restoring

Native equivalent of the SkinRestorer mod (docs/skins.md): in offline mode every player gets their
Mojang skin (looked up by name at login, saved to `world/skinrestorer/<uuid>.json`, compatible with
the mod's files); `/skin set mojang <name>`, `/skin set web [classic|slim] <url>`, `/skin clear`,
`/skin reset`, `/skin refresh` (level 0 by default; `[targets]` needs level 2) change skins live —
every client re-reads the profile (tab list remove/add, entity re-spawn, respawn packet for the
player). Skins are only rendered by clients when they carry Mojang's signature, so custom images go
through MineSkin (set `providers.mineskin.api_key`). Turn it off with `[skins] enabled = false`.

Notifications use vanilla names (`minecraft:notification/players/joined`, `.../server/saving`, ...)
with positional params.

## Tests

* `tests/gameplay.rs` — gameplay core against the real binary (survival break → drop → pickup,
  collision rollback, clicks/drag with state ids, chest open/put/take/persist, falling sand,
  two-client entity tracking, nether via `/execute in`). In-process MSPT benchmark:
  `cargo test -p mc-server --lib -- --ignored mspt_2000_items --nocapture`.
* `tests/client_compat.rs` — regressions found with real clients: full registry NBT for clients
  without the offered known packs, modded-client payloads, `server_links`, cookie responses;
  `-- --ignored` compares full registry data and `server_links` bytes with the official server.
  Ports 25752-25756. `MCRS_TEST_EXTRA_KNOWN_PACK=ns:id:version` (tests only) makes mcrs offer an
  extra known pack so a real client takes the full-NBT path.
* `tests/logging_e2e.rs` — latest.log/debug.log/rotation/no secrets and crash reports of the real binary
  (`MCRS_TEST_CRASH=tick|worker` test hook). Ports 25941-25942.
* `tests/skins_admin.rs` — skins (login auto-fetch, `/skin` live refresh seen by a second client,
  RPC, master switch) and every `mcrs:players/*` method; `-- --ignored` adds a real Mojang fetch.
* `cargo test -p mc-server` — unit tests + `tests/e2e.rs` (spawns `mcrs`, two protocol clients:
  join, chunks, visibility, op/gamemode, place/break, chat, /list, permissions, management API,
  pregen, keep-alive, duplicate login, restart persistence). Needs `server.jar` at the repo root.
* `tests/world_pipeline.rs` — noise world end to end (vanilla spawn search, lit chunks, a village
  bell in the chunk packets, a torch's light update reaching the second client); `--ignored`:
  10,201-chunk pre-generation and a view-distance-64 client (13,881 chunks), each reporting
  chunks/s, MSPT p99, TPS, RSS (`MCRS_LOG=info,mc_server=debug` logs per-phase times of slow
  ticks). Ports 25860–25869.
* `cargo test -p mc-server --lib chunk::` — proto chunk round trip, pre-generation through the
  real `Game`; `-- --ignored` adds `vanilla_pipeline_diff` (region files vs the official server's
  `WgPipeline` dumps, `MCRS_ORACLE_DUMPS=<absolute dump dir>`), `determinism_1_vs_8_threads`
  (`MCRS_DET_RADIUS`, default 6),
  `memory_per_full_chunk`, and the light comparison (`make_light_world`,
  `tools/vanilla_relight.py`, `compare_light_worlds`) — see docs/STATUS.md "World pipeline".
* Blocks / redstone / fluids (agent B): `cargo test -p mc-server --lib -- fluid:: redstone::
  block::` (world tests in an in-process flat world, `block/testkit.rs`);
  `-- --ignored block::difftest --nocapture` runs the vanilla differential scenarios
  (`block/difftest.rs`: the official `server.jar` on port 25820 in `run/gameplay-b/vanilla`,
  `/tick freeze` + `/tick step`, every block state compared per tick);
  `-- --ignored block::bench --nocapture` the redstone / fluid MSPT benches. Generated data:
  `tools/block_data_dump.sh` (`BlockDataDump.java` → `run/gameplay-b/block_data.json`) +
  `tools/gen_block_data.py` → `src/block/vanilla.rs`; `tools/gen_block_ids.py` →
  `src/block/ids.rs`; `tools/JavaHashOrder.java` prints the JDK `HashMap`/`HashSet` orders
  the `redstone/java.rs` tests compare against.
* `cargo run -p mc-protocol --example probe -- HOST PORT [secs] [name]` — joins any server and
  decodes everything it sends (use against the official server for differential checks).
* `cargo run -p mc-server --example chunkdiff -- vanillaHost:port mcrsHost:port` — compares chunk
  packets of two servers with the same superflat world.

See `docs/STATUS.md` ("Protocol & server core") for exactly what is verified and what is missing.
