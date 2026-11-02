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
- ℹ️ Inventory content resends: mcrs sends `container_set_content` after using an item and on
  respawn like vanilla `ServerPlayerGameMode.useItem` / `PlayerList.respawn`.
