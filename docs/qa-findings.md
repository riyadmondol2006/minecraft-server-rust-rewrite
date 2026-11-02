# Real-user QA findings (Java 26.3 server.jar vs mcrs)

Found by the persona soak (`mcrs-bench soak`, crates/mc-bench `qa.rs`/`pbot.rs`/`persona.rs`):
the same seeded bot fleet (explorers, miners, builders, fighters, redstoners, chatters, AFK,
churn, login storms) plays against the official server and against mcrs, with a clean restart
and a `kill -9` mid-session; `mcrs-bench qa-compare` puts both summaries side by side. A
difference where mcrs behaves worse than vanilla is a bug. How to run: docs/benchmarks.md
("Real-user QA soak"). Regression tests: `crates/mc-server/tests/qa_regressions.rs`
(`cargo test -p mc-server --test qa_regressions`, needs `server.jar` at the repo root).

Status legend: ✅ fixed + regression test · 📨 filed as cross-team request · ℹ️ not a server bug.

## QA-1 ✅ A crash lost up to 5 minutes of block changes (no eager chunk saving)

- **Symptom**: after `kill -9` (same as a crash, OOM kill or power cut of the process), a miner
  rejoined to find tunnels it had dug in the last minutes filled again; player-built blocks gone.
  Java lost at most a few seconds of changes in the same situation.
- **Reproducer**: soak with `--kill-at 0.75` (persistence ledger in `pbot.rs` compares every
  confirmed block change with the world after rejoin); minimal: place a block 12 s after a player
  joined, `kill -9` 3 s later, restart → block missing.
- **Root cause**: vanilla 26.3 `ChunkMap.saveChunksEagerly` (called from `processUnloads` every
  tick unless `save-off`) writes up to 20 unsaved full chunks per tick (≤ 128 writes in flight),
  each chunk at most once every 10 s (`nextChunkSaveTime`), queued by
  `LevelChunk.markUnsaved` → `setChunkUnsaved`. mcrs wrote dirty chunks only at the 5-minute
  autosave, on unload and on stop.
- **Fix**: `Level::save_chunks_eagerly` + `queue_eager_save` at every place a full chunk becomes
  dirty (`raw_set_block`, `mark_dirty`, block entity set/remove, `insert_full` of an unsaved
  chunk) in `crates/mc-server/src/game/level.rs`; called each tick from `game/mod.rs` while
  autosave is on (vanilla `noSave` = `save-off`) and the tick is within its 50 ms budget.
- **Regression test**: `qa1_block_changes_survive_kill9_within_seconds` (fails without the fix).

## QA-2 ✅ Movement and attacks ignored forever for a client that does not send `player_loaded`

- **Symptom**: after dying and respawning, a player's movement was silently ignored by mcrs: the
  server kept them at the respawn point (they were killed there by mobs while the client was
  elsewhere), their lever/button clicks were out of reach ("did not change state"), and after a
  clean restart they rejoined at the respawn point instead of where they had walked.
- **Reproducer**: a client that answers teleports but never sends `ServerboundPlayerLoadedPacket`
  (the soak's bots did not resend it after respawn); move after 4 s; the server still has the
  old position.
- **Root cause**: vanilla treats a client as loaded once `clientLoadedTimeoutTimer` (60 ticks,
  restarted on join and respawn by `restartClientLoadTimerAfterRespawn`) runs out, even without
  `player_loaded` (`ServerPlayer.tick` → `tickClientLoadTimeout`, `hasClientLoaded`). mcrs only
  set `client_loaded` on the packet.
- **Fix**: `Player::client_load_ticks` + the 60-tick timeout at the start of
  `server_player_tick` (`game/tick.rs`, `CLIENT_LOAD_TIMEOUT_TICKS`).
- **Regression test**: `qa2_movement_accepted_after_client_load_timeout` (fails without the fix).

## QA-3 ✅ Every new player (and every respawn without a bed) appeared on the same block

- **Symptom**: all players of a fresh session logged in at exactly (96.5, 146, −31.5) — stacked
  inside each other — while the official server spread them over ~20×20 blocks. In the soak, two
  bots that respawned there were killed by mobs camping the spawn block 92 and 81 times in an hour
  on mcrs (6 and 13 on Java).
- **Reproducer**: join several players on a fresh world and compare the "logged in … at" lines;
  `qa3_new_players_spread_within_respawn_radius`.
- **Root cause**: vanilla `PlayerSpawnFinder.findSpawn` (`PrepareSpawnTask` for players without a
  saved position, `TeleportTransition.missingRespawnBlock` → `adjustSpawnLocation` on respawn)
  tries the `(2r+1)²` columns around the world spawn (r = game rule `respawn_radius`, default 10,
  clamped to the border) in the order `(offset + 17·i) mod n` from a random offset, taking the
  first `getLevelRespawnPos` column whose player box is free of blocks and fluids. mcrs used the
  spawn block itself (the game rule existed but was unused).
- **Fix**: `crates/mc-server/src/game/spawn_finder.rs` (port) + `Game::find_world_spawn`; used at
  join for new players (`game/mod.rs`) and in `combat::player::respawn_position` (one-line hook in
  agent A2's file). Documented difference: candidates in unloaded chunks are skipped instead of
  being loaded with a `SPAWN_SEARCH` ticket (the first player on a cold world can still land on
  the fixed-up spawn block, like vanilla's last-resort candidate).
- **Regression tests**: `qa3_new_players_spread_within_respawn_radius`; unit test
  `game::spawn_finder::tests::candidate_order_visits_every_cell_once`.
- **Side effect on an existing test** (coordinator report 2026-11-02): `e2e_join_play_persist`
  assumed every player stands on (0.5, −60, 0.5) for its reach checks. The test world now runs
  `gamerule respawn_radius 0` before anyone joins (vanilla-supported; makes the spawn deterministic).
  The same line was added to `tests/gameplay.rs`, `tests/combat.rs` and `tests/menus.rs`
  (`gameplay_core_end_to_end` failed whenever Bob spawned out of reach of its dig target).

## QA-4 ✅ Early STOP_DESTROY_BLOCK: mcrs did not follow vanilla 26.3's delayed-destroy quirk

- **Symptom**: Java rejected 300 of 4061 survival digs in the soak (block still there 2 s after
  `STOP_DESTROY_BLOCK`), mcrs none.
- **Root cause**: in 26.3 `ServerPlayerGameMode.incrementDestroyProgress` takes the *ticks spent*
  (`progress = speed × (ticks + 1)`), but `tick()` still passes `delayedTickStart` (the absolute
  game-mode tick of the START) for the delayed destroy. So an early STOP completes on the next
  tick for a player whose game-mode tick count is high (online for a few seconds) and never for a
  freshly joined or respawned one. mcrs passed the ticks spent (pre-26.3 semantics).
- **Verified against server.jar** (`qa_regressions::vanilla_probe_delayed_destroy`, run with
  `--ignored --nocapture`; same flat world, START + STOP at once on grass, bare hand):

  | early STOP | broken ≤ 400 ms | broken after 3 s |
  |---|---|---|
  | official server, player online ~4 s | **yes** | yes |
  | official server, freshly joined player | no | **no** |
  | mcrs after the fix, both cases | identical | identical |

- **Fix**: `game/gamemode.rs` passes the start tick, marked `vanilla quirk:`.
- **Regression test**: `qa4_delayed_destroy_uses_vanilla_start_tick_quirk` (fresh player: never).
- **Side effect on an existing test** (coordinator report): `e2e_join_play_persist` asserted "a
  too-fast survival break must not apply immediately" for Bob, who had been online ~5 s — exactly
  the case where vanilla 26.3 *does* apply it (table above). The check now uses a freshly joined
  player (Carol), for whom vanilla never applies an early STOP, so it still guards against
  instant fast-breaking with vanilla-correct expectations. Timed survival digging (≥ 0.7 of the
  required progress at STOP) is unchanged and still covered by the same test.

## QA-5 ✅ Sockets, writer tasks and buffers leaked when clients left (memory grew per session)

- **Symptom**: a 15-minute churn probe (20 bots reconnecting every 15–90 s, 5 AFK, 20-bot login
  storm every 2 min, constant small world) grew mcrs RSS linearly from 334 to 718 MiB (459
  sessions). A direct probe showed one more socket in CLOSE_WAIT and +2 fds per round of 20
  clients leaving together.
- **Root cause**: `net::conn::run_writer` received a clone of `Outbound`, which owns the channel's
  `UnboundedSender`; the writer therefore always held a sender of its own channel, `rx.recv()`
  never returned `None`, and a writer whose client left while nothing was queued for it waited
  forever with the socket write half, its batch buffer and the compression/encryption state.
- **Fix** (minimal edit in the compat agent's `net/conn.rs`, recorded in STATUS cross-team
  requests): the writer keeps only the `queued`/`closed` counters and drops the sender.
- **Regression test**: `qa5_sockets_released_after_clients_leave` (18 sessions; socket fds must
  return to the baseline).
- **Re-check after the fix** (same 15-minute join/leave soak on both servers, seed 12345, 20 churn
  + 5 AFK bots, 20-bot login storm every 2 min; raw `bench-results/raw/qa-*-20261102-182812`):

  | | mcrs before (17:40) | mcrs after | Java (same run) |
  |---|---|---|---|
  | sessions | 459 | 469 | 462 |
  | RSS 1 min → 15 min | 334 → 718 MiB (linear) | 345 → 385 MiB (flat after ~6 min) | 1056 → 1682 MiB |
  | RSS slope after 10 min | +1413 MiB/h | −94 MiB/h | +1153 MiB/h (JVM heap growth) |
  | kicks / lost connections | 0 / 0 | 0 / 0 | 0 / 0 |
  | login latency P50 / P95 | – | 2.9 / 27.4 ms | 98.0 / 632.3 ms |

## Not server bugs (kept for the record)

- ℹ️ **"Invalid move player packet received" kicks** (smoke run): the bot answered a teleport
  with a position and then moved in the same client tick. Vanilla kicks for this too
  (`receivedPositionThisTick`, reset only by `client_tick_end`); mcrs matched vanilla. Bot fixed
  (one position packet per tick).
- ℹ️ **`/time query daytime` fails** on both: 26.3 made time clock-based
  (`time query time` / `time query <timeline>`); mcrs's error equals vanilla's
  (`argument.resource.not_found`). Chatter fixed.
- ℹ️ **Java "moved too quickly" right after login**: the bot sent `player_loaded` and moved within
  the same server tick it joined; vanilla's `firstGoodX/Y/Z` were still 0 and it rubber-banded
  every such bot. mcrs is more lenient. The bot now keeps its loading screen up ≥ 10 ticks like a
  real client.
- ℹ️ **Java rubber-bands most logins ("moved too quickly" ~20 ms after joining)**: in 26.3
  `handleAcceptTeleportPacket` calls `handlePlayerPositionChange` with the echoed position directly,
  skipping both the `tickCount == 0` reset of `firstGoodX/Y/Z` and the client-loaded check; a client
  that accepts the login teleport before its connection's first tick is measured against (0, 0, 0)
  and teleported to where it already is (338 such warnings in the 60-minute soak). Vanilla quirk
  hitting low-latency clients; mcrs does not reproduce it (it would only add a warning and a
  redundant teleport). The bots count these as `login_corrections`, separate from rubber-banding.
- ℹ️ Inventory content resends: mcrs sends `container_set_content` after using an item and on
  respawn like vanilla `ServerPlayerGameMode.useItem` / `PlayerList.respawn`; on death it sends
  one full content packet where vanilla sends per-slot updates (`broadcastChanges`): same end
  state, different packet shape.
- ℹ️ `couldn't load structure template minecraft:ancient_city/walls/intact_horizontal_wall_stairs_5`
  (mcrs stderr): vanilla's own template pool references this piece but the official jar does not
  contain it (only `_1`–`_4`); vanilla silently uses an empty template. Not a bug; mcrs is just louder.
