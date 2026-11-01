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
`--threads N` (worker pool size, default = CPU count). `MCRS_LOG=debug` raises log verbosity.
Logs go to stdout and `logs/latest.log`. Every stdin line is a console command; `stop` (or
SIGINT/SIGTERM) saves and shuts down.

### Connecting a real client

Start mcrs, then in the official 26.3 launcher: Multiplayer → Add Server → `localhost:<server-port>`.
With `online-mode=true` (default) the client must be logged in to a Microsoft account and the
server must reach `sessionserver.mojang.com`; for local testing set `online-mode=false`.
Note: vanilla 26.3 defaults `white-list=true`, so either add yourself (`whitelist add <name>` on
the console) or set `white-list=false`.

## Configuration

`server.properties` is read with all 69 keys of `DedicatedServerProperties` and their vanilla
defaults, unknown keys preserved, and written back in `java.util.Properties` format. Keys that
change behaviour in mcrs today: online-mode, prevent-proxy-connections, server-ip/port, motd,
max-players, white-list, enforce-whitelist, network-compression-threshold, view-distance (2..64,
capped by `mcrs.toml` `limits.view-distance-cap`, default 32 like vanilla),
simulation-distance, gamemode, force-gamemode, difficulty, hardcore, level-name, level-seed,
level-type (`minecraft:normal` = mc-worldgen vanilla noise generator: biomes, terrain, aquifers,
surface rules, but no carvers/features/structures yet; `minecraft:flat` = superflat),
generator-settings (flat layers/biome), generate-structures (saved only), spawn-protection,
op-permission-level, allow-flight (reported), enable-status, hide-online-players,
entity-broadcast-range-percentage, player-idle-timeout, pause-when-empty-seconds,
accepts-transfers, rate-limit, chat/command-spam thresholds, sync-chunk-writes, log-ips,
resource-pack(+sha1/id/prompt/require), enable-code-of-conduct (`codeofconduct/<lang>.txt`),
management-server-* (TLS not supported), status-heartbeat-interval.
Accepted but not implemented: rcon, query, JMX, text filtering, max-tick-time watchdog,
region-file-compression other than the default.

`mcrs.toml` (engine tuning, spec in docs/mcrs-toml.md): `[threads] worker-threads,
chunk-gen-threads, io-threads`, `[cache] chunk-cache-size`, `[storage] network-compression-level`,
`[limits] view-distance-cap, max-pregen-radius`, `[metrics] enabled` are honoured;
`lighting-threads`, `region-cache-size`, `compression-level` are accepted but have no effect yet. Console messages use the `en_us.json` from your server.jar (vanilla wording).
`[skins]` configures the built-in skin restoring (on by default; all keys in crates/mc-skins/README.md);
it can be changed live with `skin config reload` (console / level-4 players) or `mcrs:skins/config/set`.

Files: `eula.txt`, `ops.json`, `whitelist.json`, `banned-players.json`, `banned-ips.json`,
`usercache.json` (vanilla JSON formats and date format), `server-icon.png` (64×64 PNG).

World (`world/`, vanilla 26.3 layout): `level.dat`, `data/minecraft/{world_clocks,game_rules,
world_gen_settings,weather}.dat`, `dimensions/minecraft/overworld/region/*.mca` (via mc-anvil),
`players/data/<uuid>.dat`. Noise-generated chunks are stored with status `minecraft:terrain` so
the official server can finish them. Chunk or player files that cannot be read are never
regenerated or overwritten: the chunk is not sent (error logged) and the player is refused.

## Architecture

```
tokio runtime (net)                         tick thread (authoritative, 20 TPS)
 ├─ listener → per-connection task           ├─ drain GameMsg queue (packets, joins, console, RPC)
 │   handshake / status / legacy ping        ├─ time + clocks, keep-alive, teleport timeouts
 │   login (RSA+AES/CFB8, session server)    ├─ chunk tickets → worker pool (load or generate)
 │   configuration (known packs, registries, ├─ chunk sending (vanilla PlayerChunkSender rate control,
 │     tags, code of conduct, resource pack) │    nearest first, packets encoded in parallel + cached)
 │   play: reader task decodes → GameMsg     ├─ entity tracking (players): spawn/remove, VecDelta moves,
 │         writer task: compress+encrypt     │    head rotation, position sync
 ├─ management WebSocket (JSON-RPC 2.0)      ├─ autosave every 6000 ticks, pregen driver
 └─ signal handler                           └─ metrics (MSPT history, TPS, counters)
rayon worker pool: chunk generation, chunk loading, chunk encoding
rayon I/O pool (io-threads): chunk NBT serialization + region writes (async, tracked in flight)
```

* `src/net/` — `conn.rs` (framing, crypto, compression, outbound queue with 64 MiB backlog cap),
  `login.rs`, `configuration.rs`, `mod.rs` (status, legacy ping).
* `src/game/` — `mod.rs` (tick loop with vanilla catch-up rules, join sequence, chunk views,
  entity tracking), `level.rs` (chunk map, async load/generate, saving, chunk packet encoding,
  heightmaps, simplified sky light), `player.rs`, `handlers.rs` (packets), `commands.rs`,
  `inventory.rs`, `world.rs` (level.dat & data files, game rules), `rpc.rs`, `pregen.rs`,
  `skins.rs` (skin restoring hooks, `/skin`, refresh sequence, `mcrs:skins/*`), `admin.rs`
  (`mcrs:players/*`, tick-thread bridge for async work).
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
* `tests/skins_admin.rs` — skins (login auto-fetch, `/skin` live refresh seen by a second client,
  RPC, master switch) and every `mcrs:players/*` method; `-- --ignored` adds a real Mojang fetch.
* `cargo test -p mc-server` — unit tests + `tests/e2e.rs` (spawns `mcrs`, two protocol clients:
  join, chunks, visibility, op/gamemode, place/break, chat, /list, permissions, management API,
  pregen, keep-alive, duplicate login, restart persistence). Needs `server.jar` at the repo root.
* `cargo run -p mc-protocol --example probe -- HOST PORT [secs] [name]` — joins any server and
  decodes everything it sends (use against the official server for differential checks).
* `cargo run -p mc-server --example chunkdiff -- vanillaHost:port mcrsHost:port` — compares chunk
  packets of two servers with the same superflat world.

See `docs/STATUS.md` ("Protocol & server core") for exactly what is verified and what is missing.
