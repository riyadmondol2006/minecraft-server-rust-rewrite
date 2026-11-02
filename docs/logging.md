# Logging & diagnostics — how to send logs

## The quickest way: one zip from the dashboard

Open the instance → **Logs** tab → **Download diagnostic bundle (.zip)** (admin or owner role).
Send that zip to the developers. It contains:

| File | What |
|---|---|
| `README.txt`, `MANIFEST.txt` | what is inside; every file with its size and whether it was cut |
| `info.json` | panel version + git commit, server version (`mcrs --version`), instance status, last exit (code / signal / uptime), OS, CPU, RAM, disk, load, game metrics now + the last 15 minutes |
| `config/server.properties`, `config/mcrs.toml` | **secrets removed** (see below) |
| `logs/latest.log` | the current server log (vanilla format) |
| `logs/YYYY-MM-DD-N.log` | the 5 newest rotated logs (decompressed) |
| `logs/debug.log`, `logs/debug-N.log` | mcrs detailed logs (module, thread, millisecond timestamps) |
| `crash-reports/*.txt` | the 10 newest crash reports |
| `panel/console.log` | the panel's capture of the server console (last 2 MiB) |
| `panel/panel-excerpt.log` | `panel.log` lines about this instance + every panel warning/error |

Secrets: values of `management-server-secret`, `rcon.password`, `management-server-tls-keystore-password`,
the MineSkin `api_key` and any key named like `*password*`, `*secret*`, `*token*`, `*key` are replaced by
`<redacted>` in the configs, URL credentials (`https://user:pass@…`) are stripped, and the same secret
*values* are scrubbed from every other file in the zip (logs, crash reports, console). Resource-pack
hashes and normal settings stay. Player names and IP addresses in the logs are **not** removed — look
before posting a bundle publicly. Every download is recorded in the audit log
(`instance.diagnostics_bundle`). Each file keeps its last 16 MiB; at most 96 MiB of text is read.

Other buttons on the same page: **Copy last 200 lines** (clipboard), **Download latest.log / debug.log**,
and a Download button next to every file in "Log files" (also rotated `.log.gz` and the panel captures).
The **Live log** card tails `latest.log` or `debug.log` every 2 s with a minimum-level filter, text filter
and a time range (`HH:MM[:SS]` for latest.log, `YYYY-MM-DD HH:MM` for debug.log).

## Without the dashboard: where the files are

In the server directory (next to `server.properties`):

| Path | Content |
|---|---|
| `logs/latest.log` | this run; exactly the official server's layout `[HH:MM:SS] [thread/LEVEL]: message` |
| `logs/YYYY-MM-DD-N.log.gz` | previous runs / previous days (rotated like vanilla, below) |
| `logs/debug.log` | detailed: `[YYYY-MM-DD HH:MM:SS.mmm] [thread/LEVEL] [module::target]: message` |
| `logs/debug-1.log.gz` … `debug-5.log.gz` | older debug logs (1 = newest) |
| `crash-reports/crash-YYYY-MM-DD_HH.MM.SS-server.txt` | one per crash |

The panel's own log is `<panel-data>/logs/panel.log` (+ `panel-1.log.gz` … `panel-5.log.gz`, 10 MiB each):
instance start (pid), exit (exit code or signal, uptime, crash or not), auto-restart, stop method,
SIGTERM/SIGKILL escalation, management-protocol (RPC) failures, bundle downloads, startup errors.
The panel's console captures are `<panel-data>/console/<instance>/console.log`.

To send logs by hand: zip `logs/` and `crash-reports/`, and remove secrets from `server.properties` /
`mcrs.toml` yourself if you include them.

## Server log details (mcrs)

* **latest.log format** — verified against the official 26.3 server (`run/logging/vanilla-full-latest.log`
  vs an mcrs run): same `[HH:MM:SS] [thread/LEVEL]: message` pattern (vanilla `log4j2.xml`), same
  thread name `Server thread` for the game, same wording for the vanilla messages (`Starting minecraft
  server version 26.3`, `Done (…)! For help, type "help"`, `Can't keep up! …`, `Encountered an
  unexpected exception`, `This crash report has been saved to: …`). The console shows the same lines.
  Other threads keep mcrs names (`mcrs-net`, `mcrs-worker-N`, …) where vanilla has `Netty …`/`Worker-Main-N`.
* **Rotation** (checked on the official server in `run/logging/vanilla_rotation2.sh`): on startup a
  non-empty `latest.log` becomes `YYYY-MM-DD-N.log.gz`, dated by the file's last-modified day,
  N = highest existing index of that day + 1, at most 7 per day (the oldest of the day is deleted and the
  others shift down); an empty `latest.log` is not archived. The same at midnight while running.
  `archive-max-files` can additionally cap the total (vanilla keeps everything).
* **What is logged** (besides the vanilla messages): build line (`mcrs <version> (commit …, build,
  rustc; Minecraft 26.3, protocol 777, data version 5023)`), a system line (OS, distribution, CPU,
  logical CPUs, RAM total/available, disk free, "Java: not used"), a config summary without secrets
  (debug.log also gets the whole `server.properties` with secrets redacted), every join/disconnect/kick
  with reason, play-phase decode errors (player, address, packet id + name, size — never the packet
  body), failed management calls (method + error, never params) and successful ones in debug.log,
  `Can't keep up!` followed by the phase breakdown of the slowest tick since the last warning, chunk /
  storage / datafix errors (existing messages), skins actions (existing messages of the skins code),
  panics.
* **Rate limit**: from one code location at most `repeat-limit` (10) warnings/errors per
  `repeat-window-secs` (60); then one line says further ones are suppressed and a summary
  `Suppressed N more WARN message(s) like "…"` follows when the window ends (or at shutdown).
* **Levels**: `[logging]` in `mcrs.toml` (docs/mcrs-toml.md); `MCRS_LOG=<filter>` replaces the console and
  latest.log filter (e.g. `MCRS_LOG=info,mc_server::chunk=debug`), `MCRS_DEBUG_LOG=<filter>|off` the
  debug.log filter.
* If `logs/` cannot be written, mcrs prints a warning to stderr and keeps logging to the console.

## Crash reports

A panic writes `crash-reports/crash-<time>-server.txt` in the vanilla layout (`---- Minecraft Crash
Report ----`, `Time:`, `Description:`, the panic message + location + backtrace, `-- Head --`, then
`-- mcrs --` (version, commit, panic strategy, uptime, what happened to the world), the redacted
`server.properties` and `mcrs.toml`, the last 200 log lines and `-- System Details --` (OS, CPU, memory,
disk, players)). The log gets `Encountered an unexpected exception` with the backtrace and `This crash
report has been saved to: <path>`; the panel shows the report on the Logs page.

World saving after a panic: if the panic happened **outside** the tick thread, the healthy tick thread
saves everything (players, chunks, level data; waits up to 60 s) before the process exits. A panic **on**
the tick thread cannot be followed by a safe save (the game state is half-updated) — the report says
"not saved" and the last save on disk stays (autosave every 5 minutes). Release builds use
`panic = "abort"`: every panic ends the process (exit by SIGABRT); debug builds exit with code 1. Panics in
network tasks of a debug build are logged and reported but the server keeps running.

## Verification

* `cargo test -p mc-server --lib logging::` — 13 tests: rotation (the four vanilla cases: mtime date,
  gaps, max 7 per day, empty file; midnight rollover; size rotation keeps N; interrupted compression),
  redaction with real-looking secrets, crash report shape + redaction, limiter, config/env parsing.
* `cargo test -p mc-server --test logging_e2e` — the real binary: latest.log lines all vanilla-shaped and
  identical to the console, previous session archived as `<today>-1.log.gz`, debug.log with module
  targets and ms timestamps, no secret in any log; `MCRS_TEST_CRASH=tick` → crash report "Exception in
  server tick loop", exit 1; `MCRS_TEST_CRASH=worker` → emergency save ran ("Saved the game"), report
  "World Save: saved by the tick thread". (`MCRS_TEST_CRASH` is a test hook only.)
* `cargo test -p mc-panel --lib diag_bundle panel_log` and `--test diagnostics` — bundle contents, five
  secret markers planted in configs, logs, crash report, console capture, panel.log and info.json never
  appear in the zip, symlinked log not followed, tail caps; over HTTP: viewer/operator get 403, admin gets a
  valid zip, audit row written, live tail by offset (only complete new lines, reset after rotation), level /
  text / time filters, raw download, path traversal refused; panel.log size rotation.
* Format comparison with the official server: `run/logging/vanilla_logs.sh` (official `latest.log` →
  `run/logging/vanilla-full-latest.log`) vs `run/logging/e2e-sample/latest.log`.
