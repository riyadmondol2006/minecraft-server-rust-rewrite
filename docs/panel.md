# mcrs-panel — web dashboard and server supervisor

`mcrs-panel` (crate `crates/mc-panel`, frontend `web/`) manages Minecraft server **instances**: each
instance is a directory running either **mcrs** (the Rust server) or the **official Java server**
(`server.jar`). The panel supervises the process, talks to it through the vanilla
**Minecraft Server Management Protocol** (JSON-RPC 2.0 over WebSocket) and serves a web UI.

![Overview](screenshots/panel-overview.png)

| Console | server.properties diff preview | Mobile |
|---|---|---|
| ![Console](screenshots/panel-console.png) | ![Diff](screenshots/panel-properties-diff.png) | ![Mobile](screenshots/panel-mobile.png) |

| Players (live, real skin heads) | Player drawer + item grids | Skins page (master switch, options) |
|---|---|---|
| ![Players](screenshots/panel-players.png) | ![Drawer](screenshots/panel-player-drawer.png) | ![Skins](screenshots/panel-skins.png) |
| ![Players dark](screenshots/panel-players-dark.png) | ![Bulk result with mcrs "not implemented yet"](screenshots/panel-player-bulk-unsupported.png) | ![Skins on Java](screenshots/panel-skins-java.png) |

## Build and run

```sh
# 1. Frontend (React + TypeScript + Vite); output goes to web/dist
cd web && npm ci && npm run build && cd ..
# 2. Backend; build.rs embeds web/dist into the binary
cargo build -p mc-panel --release
# 3. Run (defaults: --data-dir ./panel-data, bind 127.0.0.1:8601, self-signed TLS)
./target/release/mcrs-panel --data-dir /srv/mcrs-panel
```

If `web/dist` is missing at build time the binary still compiles and serves a page explaining how
to build the UI; the API keeps working. Frontend development: start the panel with
`--tls off --bind 127.0.0.1:8602` and run `npm run dev` in `web/` (Vite proxies `/api`).

Command line: `mcrs-panel [--data-dir DIR] [--bind ADDR:PORT] [--tls self-signed|files|off]`,
`mcrs-panel reset-password <user>` (prints a new random password, unlocks the account, revokes its
sessions), `mcrs-panel nbt-dump <file>` (prints any NBT/level.dat as SNBT).

### First run

There are **no default passwords**. On first start the panel prints a one-time **setup token** to
its log and writes it to `<data-dir>/setup-token` (mode 0600). Opening the UI shows the setup form;
the token proves that the person creating the **owner** account has access to the server console
or data directory. The token is deleted after use.

### Configuration (`<data-dir>/panel.toml`, created on first run)

| Key | Default | Meaning |
|---|---|---|
| `bind` | `127.0.0.1:8601` | Listen address |
| `tls` | `self-signed` | `self-signed` (generated once with rcgen, stored in `<data-dir>/tls/`), `files`, or `off` |
| `tls-cert`, `tls-key` | – | PEM files for `tls = "files"` |
| `tls-names` | `[]` | Extra DNS names/IPs for the self-signed certificate |
| `allow-insecure-remote-http` | `false` | Required to use `tls = "off"` on a non-loopback address (only behind a TLS reverse proxy) |
| `trust-proxy-headers` | `false` | Use `X-Forwarded-For` for client IPs (only behind your own proxy) |
| `instances-dir` | `<data-dir>/instances` | Default location of new instances |
| `bench-dir` | `bench-results` | Benchmark result JSON files |
| `rpc-port-range` | `[25900, 25999]` | Management ports handed out to new instances |
| `max-upload-mb` / `max-world-import-mb` / `max-world-uncompressed-mb` | 512 / 8192 / 32768 | Upload and archive limits |
| `metrics-interval-secs` | 5 | Sampling interval |

The panel logs to stderr and `<data-dir>/logs/panel.log` (10 MiB × 5 gzip rotation): instance
start/exit (exit code or signal)/auto-restart/stop escalation, RPC failures, bundle downloads.
The certificate's SHA-256 fingerprint is logged at startup so you can verify it in the browser.

## Security model

- **Accounts**: argon2id password hashes (m=19 MiB, t=2), minimum 10 characters. Per-account
  lockout (5 failures → 15 min) plus a per-IP throttle (20 attempts / 10 min) on login, 2FA and
  password endpoints. Unknown users cost the same time as wrong passwords.
- **2FA**: TOTP (RFC 6238, SHA-1, 6 digits, 30 s, ±1 step, implemented with `totp-rs`), QR code
  rendered server-side, each time step accepted once (replay protection), 10 single-use recovery
  codes (stored hashed). Admins can make 2FA mandatory: users without it can only reach their
  account page until they enable it.
- **Sessions**: 256-bit random token in an `HttpOnly; SameSite=Strict; Path=/` cookie (`Secure`
  with TLS); only its SHA-256 is stored. 12 h idle / 7 day absolute expiry. Password-step-only
  sessions (2FA pending) expire after 5 minutes and cannot call the API. Users can list and revoke
  their sessions; password changes revoke the others.
- **CSRF**: every state-changing request needs the per-session `X-CSRF-Token` header (constant-time
  compare) **and** a same-origin `Origin` (or `Sec-Fetch-Site`); WebSocket upgrades are Origin-checked
  (prevents cross-site WebSocket hijacking).
- **API tokens** (`Authorization: Bearer mcp_…`): hashed at rest, optional expiry, optional
  read-only (GET only); tokens act with the owner's role but can never change account settings or
  mint tokens.
- **RBAC**: global roles owner › admin › operator › viewer. Owners/admins see every instance;
  operators/viewers see only instances granted to them, with effective role
  `min(global role, grant)`. Viewer: status, console output, logs, metrics. Operator: + console
  commands, start/stop/restart/kill, kick, allowlist/bans/ops, player actions, the skins on/off switch
  and per-player skins, backups, pre-generation. Admin: + skins options (incl. the MineSkin API key),
  settings, game rules, worlds, files, schedules, restore, instance creation/deletion, users (not
  owners/admins). Owner: everything. The last owner cannot be demoted, disabled or deleted.
- **Audit log** of every mutating action, login (success and failure), job run and webhook test, with
  user, IP, target and outcome; secrets (passwords, tokens, codes) are redacted.
- **HTTP hardening**: strict CSP (`default-src 'self'`, no inline scripts or styles), `frame-ancestors
  'none'`, `nosniff`, `no-referrer`, COOP/CORP, HSTS with TLS, `no-store` on the API. JSON bodies are
  limited to 2 MiB; uploads stream to disk with explicit size caps.
- **Files**: all instance file access goes through `fsutil::resolve` — `..`, NUL, backslashes and over-long paths are rejected (a leading `/` means
  the instance root, never the host root), no existing path component may be a symlink, and files
  are opened with `O_NOFOLLOW`. Writes are atomic (temp + fsync + rename).
- **Archives** (world import, backup restore, data packs): zip / tar.gz / tar.zst detected by magic
  bytes; entries must be plain relative paths (zip-slip rejected), no symlinks/hardlinks/devices,
  limits on entry count, per-file size, total uncompressed bytes (counted on the actual data, not the
  headers) and compression ratio (bombs). Extraction happens in a staging directory that is deleted on
  any failure.
- **Management protocol**: the panel enables it on `127.0.0.1` only, with a random 40-character
  secret (vanilla `SecurityConfig` format) and TLS off (localhost only). The panel's data directory is
  created 0700 and the database 0600. TOTP secrets are stored in the database in base32 (protect the
  data directory like any credential store).

## Features

Every control calls a real backend path. Anything an instance type cannot do is labelled
("not supported by the official server") instead of showing fake values.

**Join address** — the instance Overview shows the address players connect with, each with a copy
button: this computer (`localhost`), the local network (IPv4 addresses of real interfaces; container
and VM bridges are skipped) and the internet. The public IP is looked up from `https://api.ipify.org`
(fallback `https://checkip.amazonaws.com`) when the page is opened, at most once per 10 minutes
(`GET /instances/{id}/join`). Port 25565 is omitted (clients default to it); a `server-ip` in
`server.properties` limits the list to that address. The internet address only works when the port
is open in the firewall / forwarded on the router.

**Instances** — create (Java requires a `server.jar` path; it is copied into the instance; EULA must
be accepted explicitly), adopt an existing server directory, edit, delete (type-to-confirm; files and
backups optional). Start, graceful stop (`minecraft:server/stop`, else console `stop`; after the stop
timeout SIGTERM, after the term timeout SIGKILL — all to the process group), restart, kill. Crash
detection with auto-restart and exponential backoff (initial/max delay, give up after N consecutive
crashes; the counter resets after 10 min of uptime), crash alert with a diagnosis hint. Auto-start with
the panel. When the panel stops (SIGTERM/SIGINT) it stops all servers gracefully; children also get
`PR_SET_PDEATHSIG=SIGTERM` as a safety net. Resource controls: nice and CPU affinity (always), memory
limit and CPU quota through a transient `systemd-run --user --scope` cgroup when available (detected at
startup; otherwise the UI says limits cannot be enforced and starting with limits set fails with a
clear message).

**Console** — live stdout/stderr over WebSocket, 5000-line ring buffer, persistent capture in
`<data-dir>/console/<id>/console.log` rotated at 16 MiB to `.log.gz` (10 kept), command input with
history, filtering, warn/error colouring. Lines produced by the panel's own TPS probe are tagged and
hidden by default.

**Logs & diagnostics** ([logging.md](logging.md)) — one-click **diagnostic bundle** zip (admin+,
audited, secrets redacted and scrubbed, size-capped: `GET /instances/{id}/diagnostics/bundle`); **live
log** tail of `latest.log` / `debug.log` (polls `GET /instances/{id}/logs/file?offset=` — only new complete
lines, reset on rotation) with minimum-level, text and time-range filters (`level`, `q`, `from`, `to`
on the same endpoint); "Copy last 200 lines"; download of any log file (`GET
/instances/{id}/logs/download?source=&name=`); search (substring or regex, case option) across
`logs/latest.log`, rotated `logs/*.log.gz` and the panel captures; viewer for any log; crash-report list
with description and exception; pattern-based diagnosis (out of memory, port in use, EULA, Java too old, missing jar, locked
world, tick-loop exception, watchdog, unreadable world data, overload, data-pack errors).

**Monitoring & analytics** — every 5 s: process CPU % (100 % = one core), RSS, threads, disk I/O
(`/proc/<pid>/{stat,status,io}`), instance directory size and free disk; host CPU, memory, load,
disk and network. Network rates are host-wide (Linux has no per-process network accounting); mcrs
instances additionally report server-side network traffic. Game metrics: **mcrs** via `mcrs:metrics`
(TPS, MSPT avg/p50/p95/p99/max, players, loaded chunks per dimension, entities, chunk-gen rate,
network); **Java** via the vanilla `tick query` console command every N seconds (configurable, 0 = off)
— TPS is derived as `min(target rate, 1000 / average MSPT)` and p50/p95/p99 come straight from its
output; players via `minecraft:players`. Stored in SQLite: raw samples 6 h, 1-minute means 8 days,
15-minute means 400 days (`*_max` fields aggregate by max); sampling gaps show as breaks. Charts
(uPlot) with 1 h…1 y ranges and drag-to-zoom.

**Players** (docs/panel-players.md) — live online table (head avatar, name/UUID, op level, game mode,
dimension, position, health bar, food, XP level, ping, session time; search, sort, multi-select). mcrs:
`mcrs:players/details` plus push updates from `mcrs:notification/players/updated` (WebSocket `players`
events, merged into the rows; a join/leave triggers a full reload). Official server: the management
protocol list plus one `data get entity <name>` per player, parsed as SNBT (polled every 5 s while the
page is open, snapshots shared for 3 s between viewers; the replies are tagged as probe output and hidden
in the panel console, but they appear in the server's own `logs/latest.log`; ping and skins are shown as
"not available"). Detail drawer: all stats, effects with remaining time, spawn point, last death, skin
head, and item grids for armor/offhand/inventory/hotbar and the ender chest (names derived from the
`mc-data` item registry ids; damage, enchantments and custom names in tooltips; no Mojang textures are
shipped, so slots show abbreviations). Offline players: every `players/data/*.dat` (name from
`usercache.json`) with a read-only detail drawer (never written, corrupted files are reported, not
copied). Actions, single or bulk (≤ 100 players), operator role, each audited per player as
`player.<action>`: teleport (coordinates + dimension + optional rotation / to a player / to world
spawn), heal, feed, game mode, give item (searchable picker, vanilla count limit `maxStack × 100`),
clear (item, max count), give/clear effects, XP set/add levels/points, spawn point, kill, private
message, kick, ban (reason, expiry), IP ban, pardon, op (level) / deop, allowlist add/remove.
Destructive actions (kill, clear, kick, ban, IP ban, deop) are confirmed in the UI and need
`confirm: true` in the API. mcrs → `mcrs:players/*`; its JSON-RPC errors are shown per player
(`not implemented yet: …` → status `unsupported`, e.g. cross-dimension teleport or a give that does not
fit). Official server → validated console commands (heal = `effect give <p> minecraft:instant_health 1
10 true`, feed = `… saturation 1 20 true`, …) and the vanilla feedback line is matched to report
"done"/"failed" honestly ("sent" if the server prints nothing, e.g. `gamemode` to the current mode).
Kick/ban/op/allowlist use the management protocol on both server types. **Injection safety**: names must
match `^[A-Za-z0-9_]{1,16}$` (and be online for console commands), item/effect ids must exist in the
registries, dimensions are resource locations, coordinates are finite numbers within the vanilla
teleport bounds, text has no control characters/`§`/line separators, console messages refuse target
selectors (`@a`…, `tell` would expand them); replies are accepted only when the log message *starts*
with the expected text, so chat (`<name> …`), `/say` (`[name] …`) or other players' command feedback
cannot spoof results. Lists (allowlist, operators, bans, IP bans): through the management protocol while
running, by editing the vanilla JSON files while stopped (names resolved via `usercache.json`, offline
UUIDs when `online-mode=false`, otherwise the Mojang profile API). Player session history from
join/leave notifications.

**Skins** (mcrs only, docs/skins.md) — built-in skin restoring (native SkinRestorer equivalent,
default `auto`). Master **3-way control "Auto (recommended) / On / Off"** (operator; `POST
/instances/{id}/skins/enabled {enabled: true|false|"auto"}`), shown with the effective state and why,
e.g. "Active because online-mode is off": auto = active exactly when `online-mode=false`. The live
server reports it in `mcrs:skins/config` → `effective {active, configured, online_mode, reason}`; with
the server stopped the panel computes the same from `server.properties` (`online-mode`, default true)
with `mc_skins::SkinsConfig::effective`. A change that makes it inactive asks for confirmation; it is
applied live by the server (which restores everyone's own textures when it becomes inactive and
re-applies saved skins when it becomes active) and persisted to `mcrs.toml`. All `[skins]` options (admin): command, join/auto-fetch, storage, request,
and the mojang/mineskin/ely.by/collection providers; validation errors from `mcrs:skins/config/set`
(`error.data` = `[{field, message}]`) are shown inline under the fields; server warnings are listed.
The **MineSkin API key** is write-only: the panel only ever sees `********`, posting the placeholder back
keeps the stored key, and the audit log records only *which* fields changed. Per-player skins (online
players + saved skins): set from a Mojang username, set from an image URL (classic/slim/auto; the
*server* downloads it with its own SSRF guard), upload a PNG (checked in the browser and by the panel:
PNG structure + CRCs + 64×64/64×32 + ≤ 1 MiB; then `mcrs:skins/upload`, which sends it to MineSkin),
reset (back to the own skin), clear (empty skin). Heads are rendered **by the panel**: the texture URL
must be `http(s)://textures.minecraft.net/texture/<hex>` (no credentials, port, query; anything else is
refused before any connection), the panel fetches the canonical https URL with no redirects, ≤ 256 KiB,
decodes the PNG itself and returns an 8×8 face + hat overlay (vanilla legacy-skin rules), cached 24 h.
While the server is stopped the master control and options edit only the `[skins]` table of `mcrs.toml` with
`mc-skins` validation (other tables, keys and comments byte-for-byte preserved; the result must read
back identically or nothing is written); per-player changes need the running server (the server fetches,
signs and applies skins). Java instances show "Built-in skin restoring is only available on the mcrs
server" (no toggle).

**Worlds** — list with version/DataVersion, seed, dimensions (26.3 `dimensions/<ns>/<id>` layout and
legacy `region`/`DIM-1`/`DIM1`) and size. Create (vanilla way: sets `level-name` and the creation keys;
seed with vanilla `WorldOptions.parseSeed` semantics — numeric seeds as-is, text through
`String.hashCode()`, empty = random — previewed live in the form; presets normal, flat, large_biomes,
amplified, single_biome_surface, debug_all_block_states; generator-settings JSON; difficulty, game
mode, hardcore, structures). Activate, clone (after `save-all flush` if live), rename, delete (optional
backup first), export (streamed zip, `save-all flush` first if live), import (upload with progress,
safe extraction, validation), reset a dimension (optional backup first). Validation: level.dat
(DataVersion vs 5023: same / older → will be upgraded / newer → rejected), region header sanity,
symlinks, and deep chunk-level validation with `mc_anvil::validate_world`. World border and spawn via
`/worldborder` and `/setworldspawn` on a running server, or written to level.dat / world_border.dat while
stopped. New worlds are written with `mc_anvil::create_new_world` (also bonus chest, fixed spawn, border);
validation depends on the server type (mcrs refuses pre-26.1 folder layouts and pre-1.18 data with a fix
hint) and the deep scan flags damaged records without repairing them. See docs/features/B-worlds.md.

**Data packs** — list `world/datapacks` with enabled state, upload `.zip` (must contain
`pack.mcmeta`), enable/disable (live: `/datapack enable|disable`, stopped: `level.dat` `DataPacks`,
previous file kept as `level.dat_old`), delete.

**Pre-generation** (mcrs only) — `mcrs:pregen/start|status|pause|resume|cancel`, progress, speed, ETA,
live updates from `mcrs:notification/pregen/progress`, server CPU/RAM while running. Java instances
show "not supported by the official server".

**Backups** — on demand or scheduled; scope active world or whole instance (minus logs, libraries,
versions, crash reports); tar.zst (configurable level); hot backups use `save-off` → `save-all flush`
(waits for "Saved the game") → archive → `save-on`; SHA-256 recorded and the archive read back
(verified); retention by count and age (never deletes the newest); download; restore = verify →
stop → extract to staging → swap (old data kept in `.panel-pre-restore/<time>`) → validate → start.

**Settings** — schema-driven editor for all 69 `server.properties` keys of 26.3 (keys, defaults and
parsers from `DedicatedServerProperties`/`Settings`), grouped, searchable, with types, ranges and
descriptions; changes are validated, previewed as a diff and written preserving comments and order
(Java `Properties` escaping); keys with a `minecraft:serversettings/*/set` method are applied live.
Panel-managed management keys are read-only. Game rules (all 59 of 26.3 from `GameRules`): live via
`minecraft:gamerules[/update]`, offline by editing `world/data/minecraft/game_rules.dat`. `mcrs.toml`
(mcrs only, format-preserving, see [mcrs-toml.md](mcrs-toml.md)). Instance settings (JVM/engine
args, environment, lifecycle, limits, alerts, management port). Configuration profiles: export JSON
(secrets excluded), import with validation and full diff preview.

**Scheduler** — cron jobs (5 or 6 fields, panel host time zone): restart (optional warning broadcast),
start, stop, backup, console command, broadcast message, pre-generation (mcrs). Run-now, last result,
next run; failures raise alerts. Misfire policy: at most one run per check; an occurrence more than
60 s overdue (panel was down, job disabled at the time) is skipped and recorded as `skipped` with an
audit entry `job.missed`; run-now is unaffected.

**Alerts & webhooks** — TPS below threshold for N samples, memory above, disk free below, crash,
failed job/backup, player join/leave (opt-in); 10-minute cooldown per rule; shown live in the UI and
delivered to Discord or generic JSON webhooks (URLs stored server-side and shown redacted).

**File manager** — browse, view/edit text files (≤ 2 MiB, UTF-8), upload (streamed, size-capped),
download, mkdir, rename/move, delete; confined to the instance directory (admin role).

**Users & security UI** — users, roles, per-instance grants, password reset, unlock, disable, reset
2FA, revoke sessions; own account: password, 2FA setup with QR/recovery codes, sessions, API tokens;
audit log viewer with filters.

**Performance** (feature D, read-only; [docs/features/D-performance-advisor.md](features/D-performance-advisor.md)) —
tab "Performance": status + summary, bottlenecks with evidence (tick overload and dominant phase,
slow-tick analysis, CPU incl. VPS **steal** and iowait, memory vs limit and growth trend, disk free and
save backlog, entity / block-entity hotspots with coordinates, chunk generation outpaced by exploring
players, slow clients), recommendations with explanation and expected effect (lower view- or
simulation-distance N→M for X players, pre-generate radius R around spawn, raise chunk-gen-threads,
pause-when-empty, compression threshold, io-threads, inspect a farm at x,z), tick-phase table,
worst ticks, entity hotspots, measured per-type entity cost, per-player chunk table. Downloadable
report: `GET /instances/{id}/performance/report?format=md|json`. mcrs → `mcrs:perf/report`; the
official server shows process CPU/RAM, host CPU/steal, disk and `tick query` TPS/MSPT, and lists the
rest as unavailable. The advisor never changes settings (approved one-click apply/revert is not built).

**Benchmarks** — reads `bench-results/*.json` ([schema](bench-results-schema.md)), validates each
file, shows conditions and a Java-vs-mcrs table with ratios and winners; "no data yet" when there is
nothing — no placeholder numbers.

## Verification

- `cargo test -p mc-panel` — 44 unit tests (properties round-trip incl. Java escapes, schema equals
  the key list written by the real 26.3 server, seed parsing vs Java `String.hashCode`/`Long.parseLong`,
  TOTP RFC 6238 vectors and replay, lockout, sessions, tokens, recovery codes, RBAC matrix, path
  traversal and symlinks, zip-slip/symlink/hardlink/bomb archives, tar.zst round trip, JSON-RPC client
  against a mock server, metrics roll-ups, cron, diagnostics) and 10 HTTP integration tests
  (`tests/api.rs`: setup token, CSRF and Origin checks, lockout, two-step TOTP login, per-instance
  RBAC, read-only tokens, file API confinement, malicious world archives, validation, headers).
- `cargo test -p mc-panel --test e2e_java -- --ignored` — drives the **real official 26.3 server**
  through the panel API: create instance from `./server.jar`, start, console + command round trip,
  `minecraft:players`, allowlist and operators (live), game rule update, live server-settings changes,
  `tick query` TPS, `/proc` metrics, hot backup with save-off/flush/save-on, graceful stop via the
  management protocol (exit code 0), offline lists and game rules, deep world validation.
- `cargo test -p mc-panel --test players_skins` (always run): RBAC (viewer read-only, operator actions
  and switch, admin-only options, no-grant 404), CSRF/Origin, 18 injection/validation cases (newlines,
  spaces, selectors, `§`, NaN/huge coordinates, dimension/item/effect smuggling, counts, levels), bulk
  limit, confirm requirement, `/meta/items|effects`, path validation, `mcrs.toml` `[skins]` edits while
  stopped (other content preserved, secret kept and never returned, field errors, nothing written on
  error), audit entries (and no secret in them), and the texture allow-list over HTTP with a local
  listener that must never be contacted (127.0.0.1, `user@host`, localhost, ports, `[::ffff:127.0.0.1]`,
  metadata IP, `file:`).
- `cargo build -p mc-server && cargo test -p mc-panel --test e2e_mcrs -- --ignored` — a **real mcrs**
  started by the panel with two protocol bots online: skins switch live (mcrs.toml rewritten, comments
  kept), field errors, write-only API key; every player action incl. bulk, with state checked through
  `details` (game mode, position, inventory, effects, XP, spawn point, op level, health after kill),
  mcrs "not implemented yet" shown as `unsupported` (cross-dimension teleport, oversized give), whisper
  delivered to the bot, kick disconnects it, ≥ 25 audit entries; after stop: offline player data and the
  switch via mcrs.toml. With `MCRS_E2E_NETWORK=1` also sets Notch's real Mojang skin and renders his
  head through the allow-listed fetch.
- `cargo test -p mc-panel --test e2e_java_players -- --ignored` — the **official server** with a bot:
  live table from parsed `data get entity` replies, injection attempts rejected, every console action
  confirmed by its vanilla feedback (incl. a vanilla failure for `effect clear` with nothing to remove,
  nether teleport, tp to spawn from level.dat), probe lines hidden in the console, offline data after
  stop, Skins → 501 with the exact label.
- Manual checks (Playwright): login, live console streaming and commands, settings diff/save, dark
  and light themes, mobile layout; crash detection (external `kill -9` → crash alert → restart after
  5 s), panel SIGTERM stopping servers gracefully, restore, world export → import round trip.
  Players/Skins pages against a real mcrs with three bots (screenshots above): live table with heads
  rendered from real Mojang textures, drawer + item grids, give item through the dialog (item appeared),
  bulk teleport showing per-player `unsupported` results, inline field error from the server, switch off
  (heads revert to default) and on again (saved skins back), light/dark themes, 390 px mobile width, Java
  "unsupported" card.

## mcrs extension contract (what the panel calls on Rust instances)

- `mcrs:metrics` (no params) → `{tps, mspt:{avg,p50,p95,p99,max}, players, loaded_chunks:{"<dim>": count},
  entities, memory_rss_bytes, chunk_gen:{queued, completed_total, per_second},
  net:{bytes_in_per_sec, bytes_out_per_sec}, uptime_s}`. Polled every sample; a `-32601` (method not
  found) reply marks the extensions unsupported and the UI says so.
- `mcrs:perf/report` (no params) → tick phases, slow ticks, entity profile, entity/block-entity
  hotspots, chunks per dimension/player, generation queue, pending saves, tunables (shape in
  docs/features/D-performance-advisor.md). Used by the Performance tab; failure is shown as unavailable.
- `mcrs:pregen/start {dimension, center_x, center_z, radius_chunks}`, `mcrs:pregen/status` (array or
  single task), `mcrs:pregen/pause|resume|cancel {id}` → `{id, state, done, total, chunks_per_sec, eta_s}`;
  notification `mcrs:notification/pregen/progress` with the same object.
- `mcrs:players/details|teleport|heal|feed|gamemode|give|clear|effects/give|effects/clear|xp|spawnpoint|kill|message`
  and notification `mcrs:notification/players/updated` (docs/panel-players.md); `mcrs:skins/config|config/set|get|set|upload|reset|list`
  (crates/mc-skins/README.md). Human-readable error text is read from `error.data` (string); a
  `[{field, message}]` array there becomes a 422 `validation` error with `fields`.
- Everything else is the vanilla protocol and console, exactly as for the official server.

## Limitations

See the Dashboard section of [STATUS.md](STATUS.md).
