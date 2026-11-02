# Feature audit C — settings, game rules, mcrs.toml, profiles, file manager

Evidence: `crates/mc-panel/tests/settings_audit.rs`
* `file_manager_confinement_and_limits` — always runs (`cargo test -p mc-panel --test settings_audit`).
* `settings_official_server` / `settings_mcrs` — end to end against the **real 26.3 `server.jar`** and the
  **mcrs binary** under the panel (`MCRS_BIN=… cargo test -p mc-panel --test settings_audit -- --ignored
  --nocapture --test-threads=1`, ports 25960-25963). Both passed on 2026-11-02.
Not done: browser (Playwright) pass over the Settings/Files pages — UI changes were only type-checked (`tsc`).

✅ verified · 🟡 partly verified / limitation · ❌ missing or wrong

## server.properties editor

| Feature | | Evidence |
|---|---|---|
| Schema = the 69 keys the real server writes (no extras, none missing) | ✅ | unit test vs generated file; every key also found in `DedicatedServerProperties.java` |
| Value written is what the server uses — **Java**: motd, max-players, view-distance, simulation-distance, difficulty, gamemode, white-list (refuses unlisted player), spawn-protection, level-seed (text → `String.hashCode`, checked with `/seed`), network-compression-threshold (raw login: Login Compression = 64) | ✅ | `settings_official_server`: status ping, `minecraft:serversettings/*` getters, real join (Login packet view/sim distance) |
| Same on **mcrs** (same 11 keys; view-distance 40 / simulation 36 with `view-distance-cap = 64`) | ✅ | `settings_mcrs` |
| `online-mode=true` really enforced | 🟡 | only `false` exercised (offline bots join); `true` not tested |
| Other keys (rcon, query, resource pack, …) | 🟡 | validated + written; behaviour not exercised on a server |
| Comments / order / `\:` escaping preserved on panel edits | ✅ | hand-written file with comments + unknown key `spawn-npcs`: unchanged apart from edited lines |
| Vanilla/mcrs rewrite the file (sorted, no comments) at **start** and after every live change | 🟡 | vanilla behaviour, both servers. Panel restores its comment-preserving text after live changes (fixed, tested); comments written before a start are lost by the server itself |
| Invalid values rejected before writing, per-key message, 422, file untouched | ✅ | view-distance 99 ("between 2 and 32"), max-players "many", difficulty, white-list "maybe", server-port 70000, bad resource-pack-id (new) |
| Diff preview (`/properties/preview`) | ✅ | used by the UI; unit/API tests (UI not re-driven in a browser) |
| Live apply vs restart honesty | ✅ | schema now says per key `live` / `restart` / `new_world`; save returns `applied_live`, `restart_required`, `new_world_only`; a failed live call is now also listed in `restart_required` (was silently dropped) |
| mcrs keys that are stored but **not implemented** are labelled "not effective on mcrs" | ✅ new | enable-query, query.port, enable-rcon, rcon.*, broadcast-*, enable-jmx-monitoring, use-native-transport, max-tick-time, function-permission-level, text-filtering-*, initial-*-packs, management TLS keys — checked by grepping `crates/mc-server` for any use |
| View distance up to 64 for mcrs; vanilla cap 32; client cap explained | ✅ | `max_view_distance` from `mcrs.toml limits.view-distance-cap` (Java 32); descriptions now explain the client slider stops at 32; mcrs live-sets 40 under cap 64 (test) |
| PvP | ✅ | not a property in 26.3 — it is the `pvp` game rule (edited live + offline in the tests) |

## Game rules

| Feature | | Evidence |
|---|---|---|
| Table = 26.3 exactly (59 ids, categories, defaults, min/max) | ✅ | compared with `GameRules.java` + `registries.json`; both servers expose 58 live (`max_minecart_speed` needs the minecart feature flag; panel marks it experimental) |
| Live edit (pvp, keep_inventory, random_tick_speed) via `minecraft:gamerules/update`, read back | ✅ | both servers |
| Invalid value / unknown rule / out-of-range → 400 | ✅ | `-1`, `"yes"`, unknown, `max_snow_accumulation_height=9` |
| Offline edit (`game_rules.dat`) honoured on next start, earlier live edit persisted | ✅ | both servers |

## mcrs.toml

| Feature | | Evidence |
|---|---|---|
| Comments, order, unknown sections preserved; validation; cap 2–64 | ✅ | unit test + e2e (io-threads=3, cap 99 → 422) |
| Keys honoured by the server | ✅ except 🟡 | read in `crates/mc-server`: worker/chunk-gen/io threads, chunk & region cache, compression levels, view cap (clamps `view_distance/set`), max-pregen-radius, metrics, skins. `threads.lighting-threads` is accepted but **has no effect** — now labelled. Effect of thread/cache numbers on performance not benchmarked |
| `[world] bonus-chest` exists in the server but was missing from the panel | ✅ fixed | added to schema + docs |
| `skins.enabled = "auto"` (tri-state) made raw saves fail validation | ✅ fixed | accepted; hidden from the form (use the Skins page) |
| `[logging]` section | 🟡 | owned by the logging agent; not in the schema yet — preserved untouched on edits, not displayed |

## Profiles

| Feature | | Evidence |
|---|---|---|
| Export contains no secrets (management secret, rcon password, keystore password) | ✅ | e2e |
| Round trip: re-import of an export is an empty diff; apply restores a changed motd; invalid value → 422 | ✅ | both servers |
| Profile `env` / webhook-like settings | 🟡 | `env` is exported as is — do not put secrets there (not stripped) |

## File manager

| Feature | | Evidence |
|---|---|---|
| `../`, `sub/../..`, `\`, NUL, link→dir, link→file, descending through a link: read/download/list/write/upload/mkdir/rename/delete all refused; nothing created or read outside | ✅ | `file_manager_confinement_and_limits` (no leak of the planted secret) |
| Leading `/` = instance root (never host root) | ✅ | `/etc/passwd` → 404 inside the instance (docs corrected: it is not "rejected") |
| Symlinks cannot be followed but **can now be deleted/renamed as links** | ✅ fixed | before: UI "Delete" on a symlink always failed; now unlinks the link only (`fsutil::resolve_entry`, unit + e2e test) |
| Upload limit `max-upload-mb` | ✅ | 413, partial file removed, no temp leftovers; 409 without `overwrite`; UI shows the limit and refuses larger files before sending |
| 255-byte file names | ✅ fixed | upload temp name was `.<name>.upload-…` (> 255 → 500); now `.upload-…` |
| Text edit ≤ 2 MiB UTF-8; binary → 400 | ✅ | test |
| Zip-slip | 🟡 | the file manager never extracts; archive extraction (world import/restore) is covered by the Worlds/Backups audit and `archive.rs` tests |
| Hard links / TOCTOU races | 🟡 | `O_NOFOLLOW` + component walk; no race test |

## Bugs fixed
1. Live apply: failed RPC call was not reported as restart-required; file formatting (comments) now restored after the server's own rewrite.
2. Properties UI gave no hint that many keys are not implemented by mcrs, or that `level-seed`/`level-type`/… only affect new worlds.
3. `resource-pack-id` / `resource-pack-prompt` accepted garbage (vanilla silently drops the pack) — now validated.
4. mcrs.toml: missing `world.bonus-chest`; `skins.enabled="auto"` rejected; `lighting-threads` presented as effective.
5. File manager: symlink entries undeletable, long-name upload 500, no upload limit shown, docs claimed absolute paths are rejected.

## Gaps / cross-team
* **mcrs ignores `difficulty` in server.properties on restart** (uses level.dat; vanilla `DedicatedServer.initServer` applies the property each start) — request filed in STATUS.md.
* `tests/e2e_mcrs.rs` currently does not compile (`mc_skins::SkinsConfig.enabled` became a tri-state enum) — skins/perf agent.
* Not tested: `online-mode=true`, rcon/query/resource-pack behaviour, Playwright pass of the pages.
