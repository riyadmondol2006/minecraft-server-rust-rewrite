# mcrs-panel — web dashboard and server supervisor

`mcrs-panel` (crate `crates/mc-panel`, frontend `web/`) manages Minecraft server **instances**: each
instance is a directory running either **mcrs** (the Rust server) or the **official Java server**
(`server.jar`). The panel supervises the process, talks to it through the vanilla
**Minecraft Server Management Protocol** (JSON-RPC 2.0 over WebSocket) and serves a web UI.

![Overview](screenshots/panel-overview.png)

| Console | server.properties diff preview | Mobile |
|---|---|---|
| ![Console](screenshots/panel-console.png) | ![Diff](screenshots/panel-properties-diff.png) | ![Mobile](screenshots/panel-mobile.png) |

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
  commands, start/stop/restart/kill, kick, allowlist/bans/ops, backups, pre-generation. Admin: +
  settings, game rules, worlds, files, schedules, restore, instance creation/deletion, users (not
  owners/admins). Owner: everything. The last owner cannot be demoted, disabled or deleted.
- **Audit log** of every mutating action, login (success and failure), job run and webhook test, with
  user, IP, target and outcome; secrets (passwords, tokens, codes) are redacted.
- **HTTP hardening**: strict CSP (`default-src 'self'`, no inline scripts or styles), `frame-ancestors
  'none'`, `nosniff`, `no-referrer`, COOP/CORP, HSTS with TLS, `no-store` on the API. JSON bodies are
  limited to 2 MiB; uploads stream to disk with explicit size caps.
- **Files**: all instance file access goes through `fsutil::resolve` — absolute paths, `..`, NUL,
  backslashes and over-long paths are rejected, no existing path component may be a symlink, and files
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

**Logs & diagnostics** — search (substring or regex, case option) across `logs/latest.log`, rotated
`logs/*.log.gz` and the panel captures; viewer for any log; crash-report list with description and
exception; pattern-based diagnosis (out of memory, port in use, EULA, Java too old, missing jar, locked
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

**Players** — online list with kick; allowlist, operators (level), bans (reason), IP bans: through the
management protocol while running, by editing the vanilla JSON files while stopped (names resolved via
`usercache.json`, offline UUIDs when `online-mode=false`, otherwise the Mojang profile API). Player
session history from join/leave notifications.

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
`/worldborder` and `/setworldspawn` (running server only).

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

**Settings** — schema-driven editor for all 68 `server.properties` keys of 26.3 (keys, defaults and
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
next run; failures raise alerts.

**Alerts & webhooks** — TPS below threshold for N samples, memory above, disk free below, crash,
failed job/backup, player join/leave (opt-in); 10-minute cooldown per rule; shown live in the UI and
delivered to Discord or generic JSON webhooks (URLs stored server-side and shown redacted).

**File manager** — browse, view/edit text files (≤ 2 MiB, UTF-8), upload (streamed, size-capped),
download, mkdir, rename/move, delete; confined to the instance directory (admin role).

**Users & security UI** — users, roles, per-instance grants, password reset, unlock, disable, reset
2FA, revoke sessions; own account: password, 2FA setup with QR/recovery codes, sessions, API tokens;
audit log viewer with filters.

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
- Manual checks (Playwright): login, live console streaming and commands, settings diff/save, dark
  and light themes, mobile layout; crash detection (external `kill -9` → crash alert → restart after
  5 s), panel SIGTERM stopping servers gracefully, restore, world export → import round trip.

## mcrs extension contract (what the panel calls on Rust instances)

- `mcrs:metrics` (no params) → `{tps, mspt:{avg,p50,p95,p99,max}, players, loaded_chunks:{"<dim>": count},
  entities, memory_rss_bytes, chunk_gen:{queued, completed_total, per_second},
  net:{bytes_in_per_sec, bytes_out_per_sec}, uptime_s}`. Polled every sample; a `-32601` (method not
  found) reply marks the extensions unsupported and the UI says so.
- `mcrs:pregen/start {dimension, center_x, center_z, radius_chunks}`, `mcrs:pregen/status` (array or
  single task), `mcrs:pregen/pause|resume|cancel {id}` → `{id, state, done, total, chunks_per_sec, eta_s}`;
  notification `mcrs:notification/pregen/progress` with the same object.
- Everything else is the vanilla protocol and console, exactly as for the official server.

## Limitations

See the Dashboard section of [STATUS.md](STATUS.md).
