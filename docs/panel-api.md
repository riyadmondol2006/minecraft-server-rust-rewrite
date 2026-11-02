# mcrs-panel REST API (`/api/v1`)

JSON in, JSON out. Errors: HTTP status + `{"error": "<code>", "message": "..."}` (codes include
`unauthorized`, `mfa_required`, `csrf`, `forbidden`, `not_found`, `conflict`, `bad_request`,
`validation` (422; may carry `"fields": [{field, message}]`), `unsupported` (501, feature not available
for this instance type, or mcrs answered `not implemented yet: …`),
`unavailable` (503, e.g. server not running), `rpc_error`/`server_error` (502), `rate_limited`/`locked` (429)).

**Authentication**: session cookie `mcrs_session` (from `/auth/login`) plus header
`X-CSRF-Token: <csrf>` on every non-GET request, or `Authorization: Bearer mcp_…` (API token, no
CSRF needed). Role requirements: **V** viewer, **O** operator, **A** admin (per instance, see
docs/panel.md), **P** panel admin (global admin/owner).

## Setup and authentication

| Method | Path | Auth | Body / notes |
|---|---|---|---|
| GET | `/health` | – | `{ok, version}` |
| GET | `/setup` | – | `{needed, token_required}` |
| POST | `/setup` | – | `{setup_token, username, password}` → creates the owner, sets the cookie, `{csrf}`; 409 once done |
| POST | `/auth/login` | – | `{username, password}` → `{mfa_required, csrf}` + cookie |
| POST | `/auth/2fa` | pending session | `{code}` or `{recovery_code}` → `{csrf}` |
| POST | `/auth/logout` | session | revokes the session |
| GET | `/auth/me` | any | `{user, csrf, require_2fa, must_setup_2fa, recovery_codes_left, tls, capabilities}` |

## Account

| Method | Path | Body |
|---|---|---|
| POST | `/account/password` | `{current, new}` (revokes other sessions) |
| POST | `/account/2fa/setup` | `{password}` → `{secret, otpauth_url, qr_svg}` |
| POST | `/account/2fa/enable` | `{code}` → `{recovery_codes}` |
| POST | `/account/2fa/disable` | `{password, code}` (blocked when 2FA is mandatory) |
| POST | `/account/2fa/recovery-codes` | `{password}` → `{recovery_codes}` |
| GET / DELETE | `/account/sessions`, `/account/sessions/{id}` | list / revoke (id = 16 hex chars) |
| GET / POST / DELETE | `/account/tokens`, `/account/tokens/{id}` | `{name, read_only, expires_days}` → `{token}` (shown once) |

## Users, audit, alerts, panel (P unless noted)

| Method | Path | Notes |
|---|---|---|
| GET / POST | `/users` | `{username, password, role}` |
| PATCH / DELETE | `/users/{id}` | `{role?, disabled?, password?, unlock?}` |
| PUT | `/users/{id}/access` | `{"<instance>": "viewer"|"operator"|null, ...}` |
| POST | `/users/{id}/reset-2fa`; DELETE `/users/{id}/sessions` | |
| GET | `/audit?limit&before&user&action&instance` | any user; non-admins see only their own entries |
| GET | `/alerts?instance&unacked&limit` | any user (filtered by access) |
| POST | `/alerts/ack` | `{ids:[…]}` or `{all:true}` |
| GET / POST / PATCH / DELETE | `/webhooks[/{id}]` | `{name, url, kind:"discord"|"generic", events:["*"|kind…], enabled}` |
| POST | `/webhooks/{id}/test` | sends a test alert |
| GET / PUT | `/settings` | `{require_2fa}` (listener/TLS are read-only, from panel.toml) |
| GET | `/host`, `/host/metrics?range|from&to&tier&points` | any user |
| GET | `/bench`, `/bench/{file}` | any user; see bench-results-schema.md |
| GET | `/meta/properties`, `/meta/gamerules`, `/meta/mcrs-toml` | schemas |
| GET | `/meta/items`, `/meta/effects` | any user; `{items: [{id, name, max_stack}]}` / `{effects: [{id, name}]}` from the mc-data registries (names derived from ids) |
| GET | `/jobs` | all visible jobs |

## Instances

| Method | Path | Role | Notes |
|---|---|---|---|
| GET | `/instances` | V | summaries (status, pid, rpc, game metrics, latest sample, role) |
| POST | `/instances` | P | `{name, kind:"java"|"rust", id?, dir?, adopt_existing?, server_jar (java), java_path?, xms_mb?, xmx_mb?, binary (rust), rpc_port?, server_port?, online_mode?, motd?, accept_eula}` |
| GET | `/instances/{id}` | V | summary + `config`, `eula_accepted`, `features` (honest support flags), `capabilities` |
| PATCH | `/instances/{id}` | A | any InstanceConfig field except id/kind |
| DELETE | `/instances/{id}?confirm={id}&delete_files&delete_backups` | A | must be stopped |
| POST | `/instances/{id}/start` · `/stop` · `/restart` · `/kill` | O | stop → `{result: "stopped via management protocol"|"…console"|"…SIGTERM…"|"killed…"}` |
| POST | `/instances/{id}/eula` | A | `{accept: true}` |
| GET | `/instances/{id}/console?after&limit` | V | ring-buffer lines `{seq, ts, stream, text, probe}` |
| POST | `/instances/{id}/command` | O | `{command}` (one line, ≤ 1000 chars) |
| POST | `/instances/{id}/message` | O | `{message, overlay?}` via `minecraft:server/system_message` |
| GET | `/instances/{id}/metrics?range|from&to&tier&points` | V | `{tier, resolution_secs, ts:[…], series:{field:[…]}}` |
| GET | `/instances/{id}/logs`, `/logs/file?source&name&tail`, `/logs/search?q&regex&case&limit` | V | sources `server` (logs/) and `panel` (captures) |
| GET | `/instances/{id}/diagnostics`, `/crash-reports/{name}` | V | |
| GET / PUT | `/instances/{id}/properties` | V / A | PUT `{changes:{key: value|null}, apply_live?}` → `{diff, applied_live, restart_required}` |
| POST | `/instances/{id}/properties/preview` | A | `{changes}` → `{errors, diff, live_applicable}` |
| GET / PUT | `/instances/{id}/mcrs-toml`, POST `/mcrs-toml/preview` | V / A | mcrs only (501 for Java); `{changes}` or `{text}` |
| GET / PUT | `/instances/{id}/gamerules` | V / A | PUT `{key, value}`; live via RPC, else game_rules.dat |
| GET | `/instances/{id}/profile` | A | export |
| POST | `/instances/{id}/profile/preview`, `/profile/apply` | A | body = profile JSON |
| GET / POST | `/instances/{id}/pregen` | V / O | mcrs only; POST `{dimension, center_x, center_z, radius_chunks}` (centre in **chunk** coordinates) |
| POST | `/instances/{id}/pregen/{task}/{pause|resume|cancel}` | O | |
| GET / POST | `/instances/{id}/jobs` | V / A | `{name, kind, cron, params, enabled}` |
| PATCH / DELETE | `/instances/{id}/jobs/{jid}`; POST `/jobs/{jid}/run` | A / O | |
| GET / POST | `/instances/{id}/backups` | V / O | POST `{scope?, note?}` → 202 (progress via WebSocket `backup` events) |
| DELETE | `/instances/{id}/backups/{bid}` | A | |
| GET | `/instances/{id}/backups/{bid}/download` | A | streamed |
| POST | `/instances/{id}/backups/{bid}/verify` | O | checksum + archive read-back |
| POST | `/instances/{id}/backups/{bid}/restore` | A | `{confirm: true}` → 202 |
| GET | `/instances/{id}/players`, `/players/sessions` | V | |
| POST | `/instances/{id}/players/kick` | O | `{name, id?, message?}` |
| GET | `/instances/{id}/players/live` | V | `{running, source: "mcrs"\|"java", players: [details…], note?, at}`; details shape = `mcrs:players/details` (Java: from `data get entity`, `ping_ms`/`skin` null and listed in `unsupported`) |
| GET | `/instances/{id}/players/online/{player}` | V | one online player's details (`player` = name or UUID) |
| GET | `/instances/{id}/players/offline` | V | `{players: [{uuid, name, last_saved, game_mode, dimension, pos, health, xp_level, error?}], truncated, read_only: true}` from `players/data/*.dat` (≤ 5000) |
| GET | `/instances/{id}/players/offline/{uuid}` | V | details from the player file (`read_only: true`) |
| POST | `/instances/{id}/players/action` | O | `{action, players: [name…] (1-100), params, confirm?}` → `{action, ok, failed, results: [{player, ok, status: confirmed\|no_reply\|failed\|unsupported, message, fields?}]}`; 422 on invalid input (nothing is sent), 400 without `confirm: true` for kill/clear/kick/ban/ip_ban/deop, 503 when stopped. Actions/params: `teleport {mode: coords\|player\|spawn, x,y,z, dimension?, yaw?+pitch?, target}`, `heal`, `feed`, `gamemode {mode}`, `give {item, count}`, `clear {item?, max_count?}`, `effect_give {effect, seconds \| infinite, amplifier, particles}`, `effect_clear`, `xp {mode: set\|add, amount, unit: levels\|points}`, `spawnpoint {x,y,z, dimension?}`, `kill`, `message {text}`, `kick {message?}`, `ban {reason?, expires? (ISO-8601)}`, `ip_ban {reason?}`, `pardon`, `op {level 1-4, bypass_player_limit?}`, `deop`, `allowlist_add`, `allowlist_remove`. Audited per player as `player.<action>` |
| GET | `/instances/{id}/skins` | V | mcrs only (501 on Java: "Built-in skin restoring is only available on the mcrs server"); `{source: live\|file, running, config (API key as `********`), warnings, skins: [SkinDetails + name]}` |
| PUT | `/instances/{id}/skins/config` | A | `{config}` (full JSON config; `********` keeps the stored key) → live `mcrs:skins/config/set` or the `[skins]` table of mcrs.toml; 422 with `fields`; audited (`skins.config`, changed field names only) |
| POST | `/instances/{id}/skins/enabled` | O | `{enabled}` master switch → `{source, enabled, config, warnings}`; audited (`skins.enabled`) |
| POST | `/instances/{id}/skins/players/{player}/set` | O | `{source: mojang\|url, value, variant?: classic\|slim}`; running server only (409 otherwise) |
| POST | `/instances/{id}/skins/players/{player}/upload?variant=` | O | raw PNG body (64×64/64×32, ≤ 1 MiB; 422/413) → `mcrs:skins/upload` |
| POST | `/instances/{id}/skins/players/{player}/reset`, `/clear` | O | own skin back / empty skin |
| GET | `/instances/{id}/skins/face?url=` | V | 8×8 head PNG; `url` must be `http(s)://textures.minecraft.net/texture/<hex>` (400 otherwise, no connection made) |
| GET / POST | `/instances/{id}/lists/{allowlist|operators|bans|ip_bans}` | V / O | POST `{name}` / `{name, level}` / `{name, reason, expires}` / `{ip, reason}`; response `source: live|file` |
| POST | `/instances/{id}/lists/{list}/remove` | O | `{name|id|ip}` |
| GET / POST | `/instances/{id}/worlds` | V / A | POST `{name, seed, level_type, generator_settings, difficulty, gamemode, hardcore, generate_structures, bonus_chest?, spawn? {x,y,z}, border? {center_x?, center_z?, size} (Java only; 501 on mcrs), create_now? (default true: world files written with mc_anvil::create_new_world)}` → `{seed_value, seed_kind, created}` |
| GET | `/meta/seed?text=` | any | `{seed, kind: numeric\|text\|random, note}` (vanilla `WorldOptions.parseSeed` via `mc_anvil::seed`) |
| POST | `/instances/{id}/worlds/import?name&activate&deep` | A | raw archive body (`application/octet-stream`) |
| POST | `/instances/{id}/worlds/{w}/activate` · `/clone` · `/rename` | A | `{new_name}` for clone/rename |
| DELETE | `/instances/{id}/worlds/{w}?confirm={w}&backup_first` | A | |
| GET | `/instances/{id}/worlds/{w}/export` | A | streamed zip |
| GET | `/instances/{id}/worlds/{w}/validate?deep=true` | V | `{report: {ok, compatibility, server: java\|mcrs, layout, upgrade, errors, warnings, corrupted, region_files_bad, deep: {records, current, older, too_old, newer, corrupt, issues}}}`; verdict depends on the instance type (mcrs refuses pre-26.1 layouts); read-only |
| POST | `/instances/{id}/worlds/{w}/reset-dimension` | A | `{dimension, confirm: true, backup_first}` |
| GET / POST | `/instances/{id}/worlds/{w}/datapacks[?name=x.zip]` | V / A | POST = raw zip upload |
| POST / DELETE | `/instances/{id}/worlds/{w}/datapacks/{pack-id}` | A | POST `{enabled}`; pack id URL-encoded (`file%2Fx.zip`) |
| POST | `/instances/{id}/border`, `/spawn` | A | `{center_x, center_z, size, seconds}` / `{x, y, z}`; running: `/worldborder` / `/setworldspawn`; stopped: written to the active world's world_border.dat / level.dat. mcrs: border → 501, live spawn → 501 |
| GET / DELETE | `/instances/{id}/files?path&recursive` | A | list / delete |
| GET / PUT | `/instances/{id}/files/content?path` | A | text ≤ 2 MiB; PUT `{content}` |
| GET | `/instances/{id}/files/download?path` | A | |
| POST | `/instances/{id}/files/upload?path&overwrite` | A | raw body |
| POST | `/instances/{id}/files/mkdir?path`, `/files/rename` | A | rename `{from, to}` |

## WebSocket `/api/v1/ws`

Cookie or bearer auth; Origin must match for cookie sessions. Send
`{"subscribe": ["<instance>", ...]}` (`"*"` = all visible instances; console lines are only sent for
explicitly listed instances, with a `console_backlog` event on subscribe). Events:
`{instance, kind, ts, data}` with `kind` ∈ `console`, `status`, `metrics`, `host`, `alert`,
`notification` (raw management notifications), `pregen`, `backup`, `job`, `players` (mcrs:
`{source: "mcrs", players: [{uuid, name, op_level, game_mode, dimension, pos, health, max_health, food,
ping_ms}]}` from `mcrs:notification/players/updated`, which is not re-sent as a raw `notification`).
