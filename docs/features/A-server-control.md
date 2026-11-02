# Feature audit A — server control, console, monitoring, players, access, alerts, scheduler, HTTPS

Audit of the panel (`crates/mc-panel`, `web/`) against a real **mcrs** instance and a real
**official 26.3 server.jar** instance, both supervised by one `mcrs-panel` (self-signed HTTPS,
127.0.0.1:8630), offline mode, protocol bots from `mcrs-bench bots` online. Driven through REST
(`run/featA/api.py`, `actions.py`, `actions2.py`, `ipban.py`). Date: 2026-11-02. Helper scripts stay in `run/featA/` (gitignored); test worlds were deleted.

Legend: ✅ verified end to end · 🟡 works with a limitation / only partly verified · ❌ missing.

## Bugs found and fixed

1. **Rust instances could not start out of the box** (first-run blocker). The default binary `mcrs` was
   looked up only in the instance dir or PATH; after `cargo build` or from a release tarball it sits next to
   `mcrs-panel`. Now: absolute path as given; a bare name → next to the panel executable → instance dir →
   PATH; a clear error naming all three places otherwise. Resolved path shown on the Overview
   (`resolved_binary` in `GET /instances/{id}`). Tests: `instance::tests::binary_resolution_order`.
2. **No vanilla data source for Rust instances** (first-run blocker). New `vanilla_jar` field: the create
   form/API takes the user's official server.jar (validated: exists, zip magic), copies it into the
   instance like Java instances, and start passes `--vanilla <abs path>` (unless the engine arguments already
   carry `--vanilla`; empty = `server.jar` in the instance dir if present). Creation without one fails with a
   clear 400 unless the dir already has `server.jar` or `$MCRS_VANILLA` is set. Shown on the Overview
   (`resolved_vanilla`). Tests: `instance::tests::vanilla_arg`; manual owner route below.
3. **`stop` typed in the console (or `/stop` by an op in game) was treated as a crash**: exit code 0,
   crash alert + webhook, auto-restart. The panel now recognises vanilla's StopCommand feedback
   (`Stopping the server` / `[<player>: Stopping the server]`, both log formats) as a requested stop; exact
   matches only so chat or `/say` cannot suppress crash recovery. Test:
   `instance::tests::stop_feedback_is_matched_exactly`; manual: console `stop` → `stopped`, `crashed: false`,
   no alert.
4. **Stop/restart while a server is still starting took 60 s and ended with SIGTERM** (exit 143):
   `server/stop` fails before the world is loaded and vanilla rejects the queued console `stop`
   ("An unexpected error occurred…"). Stop now waits (bounded by the stop timeout) for readiness, then stops
   normally. Manual: Java start → stop 3 s later → "stopped via management protocol" in 7 s, exit 0.

## Checklist

| Feature | Status | Evidence |
|---|---|---|
| Setup token → owner account | ✅ | `POST /setup` with token from `panel-data/setup-token` → 200, `/auth/me` owner |
| Create Java + mcrs instances | ✅ | `POST /instances` (ja: 25950/25951, ra: 25952/25953) → 200 |
| Start (both) | ✅ | `POST /instances/{ja,ra}/start` → status running, rpc connected |
| Live TPS/MSPT Java | ✅ | `tick query` probe: tps 20.0, mspt avg/p50/p95/p99 in `game` |
| Live TPS/MSPT + chunks/entities/net mcrs | ✅ | `mcrs:metrics`: tps, mspt p50..max, loaded_chunks per dim, net totals |
| CPU/RAM/threads/disk I/O/dir size/free disk | ✅ | `sample` has cpu_pct, rss_bytes, threads, io_*_bps, disk_bytes, disk_free_bytes for both |
| Network | 🟡 | host-wide only (`/host` network_note); per-server only mcrs (`net_in_bps/out`); Java per-process network unavailable (Linux limitation, labelled) |
| Player list (both) | ✅ | `GET /players` lists Bot0/Bot1 on both |
| Teleport coords + rotation | ✅ | both: pos/rot read back via `/players/online/Bot0` |
| Teleport cross-dimension | ✅ | Java: nether + end confirmed (dimension read back). mcrs: **fixed** — `mcrs:players/teleport` with `dimension` now goes through `Game::change_dimension` (the `/execute in … run tp` path). Test `mc-server/tests/skins_admin.rs::players_rpc_methods`: overworld → nether → overworld, client receives `Respawn` for each, `details.dimension` and position read back |
| Teleport to player / to spawn | ✅ | both, positions read back |
| Game mode, give, clear (item+count / all) | ✅ | both, state read back |
| Effects give/clear, XP set/add levels/points, spawnpoint | ✅ | both, state read back |
| Kill / heal / feed | ✅ | both; heal on a dead player: mcrs `failed: Bot0 is dead`, Java vanilla "Applied effect" (health stays 0 — vanilla behaviour) |
| Message | ✅ | both confirmed (Java: "You whisper to Bot0: …") |
| Op (level) / deop, allowlist add/remove | ✅ | both, lists read back live |
| Kick (needs confirm) | ✅ | without `confirm` → 400; with → player gone |
| Ban (reason, expiry) / pardon | ✅ | both, bans list read back live |
| IP ban (online player) / remove by IP / add by IP | ✅ | both (`ipban.py`); IP ban of an offline player → per-player `failed: not online` |
| Offline players list + detail | ✅ | both, from players/data/*.dat, read_only |
| Session history | ✅ | join/leave recorded with durations |
| Webhooks generic + Discord, test button | ✅ | local listener `run/featA/hook.py` received both formats; `last_status` 204 |
| Owner first-run route (fresh data dir, tarball layout, clean env, no MCRS_* vars, mcrs not on PATH) | ✅ | setup → `POST /instances` kind rust without `vanilla_jar` → 400 with explanation; bad path → 400; with server.jar → 200; start → process `…/bin/mcrs --vanilla …/instances/fresh-rust/server.jar`; bot joined |
| Create form (UI) for mcrs: vanilla server.jar field + binary hint | ✅ | Playwright: field present, required unless adopting; screenshot at 390 px dark |
| Restart / stop / kill (Java + mcrs) | ✅ | `run/featA/lifecycle.sh`: restart, stop (management protocol, exit 0), kill (signal 9, `crashed: false`) |
| Stop while starting | ✅ (fixed) | bug 4 |
| Console `stop` / in-game `/stop` | ✅ (fixed) | bug 3 |
| Crash detection + auto-restart with exponential backoff | ✅ | external `kill -9` of mcrs: backoff 3 s → restart; second kill: 6 s; Java `kill -9`: backoff → restart. Crash alert + generic and Discord webhooks delivered |
| Give-up after N crashes / counter reset after 10 min | ✅ give-up / 🟡 reset | Test `mc-panel/tests/automation.rs::crash_loop_gives_up_and_alerts`: a script that exits 3 as the server process, max 2 restarts, 1 s backoff → crashes 1 and 2 restart ("Restarting in 1s"), crash 3 → status `crashed`, no further restart, critical alert "gave up after repeated crashes". The 10-minute counter reset is still code-read only |
| Panel SIGTERM stops all servers gracefully | ✅ | panel.log: "ja/ra: stopped via management protocol" (twice) |
| Live console (WebSocket) + command + output | ✅ | Playwright: console tab streams lines; `say hello from the UI` → `[Server] hello from the UI` appeared |
| Console via REST | ✅ | `GET /console`, `POST /command` |
| Alerts: TPS low, memory, disk, crash, player join | ✅ | thresholds set via PATCH (tps 25/2 samples, memory 10 MB, disk huge) → `tps_low`, `memory_high`, `disk_low`, `crash`, `player_join` alerts, each delivered to the webhook listener |
| Alerts: player leave, job failed, backup failed | ✅ | `automation.rs::player_leave_alert` (the `players/left` notification as the RPC client delivers it; opt-in respected), `::failed_job_and_failed_backup_alert` (command job run-now on a stopped server → `job_failed`; backup job into a read-only backups dir → `backup_failed` "archive failed"). Webhook delivery is the shared `raise` path verified live for crash/join |
| Scheduler: command job (6-field cron, every 10 s) | ✅ | ran repeatedly (`last_status ok`, 6 runs in console) |
| Scheduler: restart job with warning, message job, run-now | ✅ | run-now: "stopped via management protocol; started"; "message sent" (system message delivery to clients not observed — bots don't log chat) |
| Scheduler: invalid cron rejected | ✅ | 400 "Pattern must have between 5 and 7 fields" |
| Scheduler: backup / pregen jobs | ✅ backup / 🟡 pregen | Backup: `automation.rs::scheduled_backups_with_retention_and_missed_runs` (see B-worlds). Pregen job kind: not run through the scheduler (the same `mcrs:pregen/start` call is tested via the API) |
| Scheduler: missed runs | ✅ (fixed) | Misfire policy: an occurrence more than 60 s overdue (panel down, job disabled/re-enabled) is skipped — `last_status: skipped`, message "missed run skipped: due at …", audit `job.missed`, warning in panel.log; run-now unaffected. Unit test `scheduler::tests::misfire_policy_with_fake_clock`; integration in `automation.rs::scheduled_backups_with_retention_and_missed_runs` |
| Users, roles, per-instance grants | ✅ | `run/featA/auth_check.py`: operator without grant → 404/empty list; with grant: command 200, properties 403, /users 403; viewer: console read 200, command/actions 403 |
| 2FA setup / enable / login / recovery | ✅ | QR SVG + secret; wrong code 401; TOTP enable → 10 recovery codes; login → `mfa_required`, API 401 until step 2; replayed code rejected; recovery code works once, reuse rejected, `recovery_codes_left` 9; admin reset-2FA 200. (Fresh-code TOTP login also covered by `tests/api.rs`) |
| Sessions list / revoke, admin revoke, disable user | ✅ | revoke other session; disabled user and revoked sessions → 401 |
| API tokens (read-only, rw, delete) | ✅ | read-only GET 200 / POST 403 / cannot mint tokens; rw POST 200; deleted token 401 |
| Last owner protection | ✅ | demote → 409 |
| Audit log | ✅ | 33 entries incl. setup, auth.login, auth.2fa, user.*, account.*, instance.*, job.*, webhook.create, panel.settings |
| Panel settings (require 2FA) | ✅ | `PUT /settings` 200 |
| HTTPS self-signed incl. HTTP/2 browser-style POST | ✅ | `curl --http2` POST with cookie + CSRF + same Origin → HTTP/2 200; foreign Origin → 403; missing CSRF → 403; HSTS + CSP headers |
| Browser on self-signed cert | 🟡 | Playwright's browser refuses the self-signed CA (expected; users accept it once); the UI pass ran on `--tls off` loopback |
| Overview (UI) metrics + resolved paths | ✅ | Playwright screenshot: TPS, MSPT, CPU, RSS, disk, chunks, entities, network, resolved binary/vanilla |
| Mobile (390 px) + dark theme | 🟡 | create form fine; the "Create instance" button touches the right edge at 390 px. Players/Alerts/Schedules/Users pages not re-screenshotted in this pass (earlier passes in docs/screenshots) |
| Analytics charts, Alerts/Schedules/Users/Audit pages in the UI | 🟡 | not clicked through in this pass; their endpoints verified via REST above |

## Notes

- Java's management port saw periodic connect/disconnect pairs every ~16 s from another process (not this
  panel: one persistent connection). Likely another panel probing the shared default `rpc-port-range`
  25900–25999; harmless, but multiple panels on one host should use distinct ranges.
- mcrs gaps seen (mc-server, not panel): cross-dimension teleport answers `not implemented yet`.

## How to re-run

`run/featA/fresh.sh` (panel from a tarball-like `fresh/bin` with `mcrs-panel` + `mcrs`), then `api.py`
for setup, `actions.py <inst> Bot0 Bot1`, `actions2.py`, `ipban.py`, `auth_check.py`, `lifecycle.sh`,
`hook.py` (webhook listener on 127.0.0.1:8631), `mcrs-bench bots --port <game port>`.
