# mcrs — feature checklist

Every requested feature with its honest status and the evidence behind it.
✅ verified · 🟡 partial / not fully verified · ❌ not built.
Gameplay mechanics beyond what is listed are being completed by the project owner.
Detailed per-area tables: [A server control](features/A-server-control.md) ·
[B worlds](features/B-worlds.md) · [C settings](features/C-settings.md) ·
[D performance advisor](features/D-performance-advisor.md) · [UI click-through](features/UI-click-through.md) ·
[STATUS.md](STATUS.md) (everything, incl. known issues).

## Server compatibility

| Feature | Status | Evidence |
|---|---|---|
| Unmodified vanilla 26.3 client plays | ✅ | Real client under Xvfb: join, build, inventory, crafting, chest, furnace, death/respawn, nether portal, reconnect — [client-compatibility.md](client-compatibility.md) |
| Fabric client (+ Fabric API, + 65-mod pack: Sodium, Lithium, Iris, Mod Menu, Xaero's, JourneyMap, AppleSkin, Jade) | ✅ | Same session, no client errors — [client-compatibility.md](client-compatibility.md) |
| Clients without the vanilla data pack (e.g. via proxies) | ✅ | Full registry data, byte-identical to vanilla (`client_compat` test) |
| Offline and online mode, encryption, compression | 🟡 | Offline verified with real clients; online mode tested against a mock session server only (no Microsoft accounts here) |
| Forge / NeoForge / Quilt clients | 🟡 | Not tested |
| Signed (secure) chat | ❌ | Chat is relayed unsigned; clients are told secure chat is not enforced |

## World generation & storage

| Feature | Status | Evidence |
|---|---|---|
| Same seed → same world as vanilla (numeric, text, random seeds) | ✅ | One vanilla-exact parser (`mc_anvil::seed`), Java 25 vectors incl. non-ASCII digits; `/seed` checked in the panel e2e |
| Terrain, caves, biomes — overworld, nether, end | ✅ | 1,955/1,955 chunks bit-exact vs the official server (`chunk_diff`) |
| Features (trees, ores, fossils, …) | ✅ | 1,880/1,880 chunks exact under a fixed decoration order (`features_diff`) |
| Structures (villages, strongholds, cities, monuments, …) | ✅ | 7,110/7,110 starts, 1,232/1,232 combined chunks exact; server pipeline 591/591 (`vanilla_pipeline_diff`) |
| Lighting | ✅ | 1.33 billion light values identical to vanilla's relight |
| Existing Java worlds, 1.18 → 26.2 upgrades | ✅ | 30,771/30,771 records identical to vanilla `--forceUpgrade` |
| Pre-1.18 worlds, pre-26.1 folder layout | 🟡 | Refused with an explanation (convert once with the official server) |
| Data packs (enable/disable) | 🟡 | Enable/disable honoured (functions); registry/tag overrides from packs not applied by mcrs |
| View distance up to 64, separate simulation distance | ✅ | View 64 at 20 TPS measured; view 40 / sim 36 verified via the panel |
| Chunk pre-generation (radius, progress, ETA, pause/resume/cancel, CPU/RAM) | ✅ | Panel e2e on mcrs (radius 32 and 40) |

## Built-in skin restorer (SkinRestorer replacement)

| Feature | Status | Evidence |
|---|---|---|
| Auto (default): active exactly when `online-mode=false` | ✅ | `mc-skins` config tests, panel tests, Auto/On/Off control clicked in the browser |
| Restores each player's original Mojang skin by default | ✅ | Live Mojang fetch test (signed textures) |
| `/skin` command, live refresh for all viewers, saved skins (SkinRestorer-compatible files) | ✅ | `skins_admin` e2e |
| Skins from URL/PNG upload via MineSkin | 🟡 | Implemented; never run end to end (would publish to MineSkin; needs an API key) |

## Web dashboard

| Feature | Status | Evidence |
|---|---|---|
| Start/stop/restart/kill, graceful shutdown, crash recovery with backoff and give-up | ✅ | A-server-control, `automation` tests |
| Live console + commands; CPU/RAM/disk/network/TPS/MSPT | ✅ | A-server-control (both server types) |
| Players: list, detail, teleport (incl. cross-dimension), heal, feed, game mode, give, clear, effects, xp, kill, kick, ban, op, whitelist | ✅ | A-server-control; offline UUIDs used on offline-mode servers |
| Worlds: create (seed/presets/options), import/upload/validate/export/clone/rename/delete, dimension reset, corruption detection | ✅ | B-worlds |
| Backups: create/schedule/retention/download/restore | ✅ | B-worlds, `automation` tests |
| Settings: every server.properties key, game rules, mcrs.toml, profiles, validation | ✅ | C-settings |
| File manager, scheduled jobs, alerts + webhooks, users/roles/2FA/sessions/API tokens/audit log, HTTPS | ✅ | A/C docs, `api` tests |
| Logs: vanilla-format files, debug log, crash reports, live log view, one-click redacted diagnostic zip | ✅ | `logging_e2e`, `diagnostics` tests — see [logging.md](logging.md) |
| Performance advisor (bottlenecks, slow-tick phases, hotspots, recommendations, report) | ✅ | D-performance-advisor (live hotspot + generation-lag detection) |
| Approved automatic optimizations | ❌ | Deferred by decision; advisor is read-only |
| Mobile + dark/light themes | ✅ | UI-click-through at 390 px and 1280 px |
| World border / `/datapack` / `/setworldspawn` on mcrs | 🟡 | Work on the official server; mcrs lacks the commands (gameplay) |

## Deployment

| Feature | Status | Evidence |
|---|---|---|
| Docker image + compose, systemd units, install script | 🟡 | Built and run with podman and in a user session; not run with Docker itself or as root |
| CI (fmt, clippy -D warnings, tests, web build, cargo-deny, release builds) | 🟡 | All checks pass locally; workflow never run on GitHub (no remote) |
| Benchmarks Java vs Rust | ❌ | Harness exists (`mcrs-bench`, docs/benchmarks.md); full run skipped by decision |
