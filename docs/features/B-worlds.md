# Feature audit B — worlds, world creation, data packs, pre-generation, backups

Scope: the panel's Worlds, Pre-generation and Backups pages and their API (`crates/mc-panel/src/{world.rs,
api/worlds.rs, backup.rs, archive.rs}`, `web/src/pages/instance/{Worlds,Pregen,Backups}.tsx`).

**Evidence** (2026-11-02):
- `crates/mc-panel/tests/e2e_worlds.rs` (ignored; drives the panel API against a **real mcrs** binary
  started by the panel, with a protocol bot; ports 25955/25956):
  `MCRS_BIN=<path to mcrs> cargo test -p mc-panel --test e2e_worlds -- --ignored --nocapture`.
  It **passed** (log excerpt below). It also uses `run/datafix/worlds/{26.2,1.21.11}` (worlds generated
  by the official 26.2 / 1.21.11 servers) when they are there.
- Unit tests `cargo test -p mc-panel --lib` (80 pass), including `world::tests::compatibility_depends_on_the_server`
  and `deep_scan_reports_damage_without_repairing`. HTTP tests `--test api` (10 pass).
- **Not run in this audit:** the official server (Java) end to end. Java rows rely on the earlier
  `tests/e2e_java.rs` run (hot backup, deep validation; see STATUS.md → Dashboard) and are marked 🟡.

## Checklist

| Feature | State | Evidence |
|---|---|---|
| Seed parsing (one implementation: `mc_anvil::seed::parse_seed`) | ✅ | New `GET /meta/seed?text=` used by the UI preview (the TypeScript copy was removed). e2e: `"Hello World"` → `-862545276`, `"١٢٣"` (Arabic-Indic digits) → `123` (numeric), `-42` → `-42`, empty → random. |
| `/seed` equals vanilla parsing | ✅ mcrs / 🟡 Java | e2e: world created with seed `Hello World`, mcrs started, `/seed` → `Seed: [-862545276]` (= Java `"Hello World".hashCode()`). Java not run in this audit. |
| Presets normal / flat / large_biomes / amplified / single_biome_surface / debug | ✅ files, 🟡 play | e2e creates all six; `world_gen_settings.dat` read back with `mc_anvil::WorldSettings` (seed 7, flat/debug generator as expected). Only the flat world was started (mcrs). mc-anvil's own tests show these files equal vanilla's. |
| Generator settings (flat JSON) | ✅ | Invalid flat layers (`minecraft:nope`) → 400 and no folder left behind (vanilla would silently fall back). UI hint fixed: vanilla ignores generator-settings for every preset except flat (single biome is always plains on a dedicated server). |
| Difficulty / game mode / hardcore / structures | ✅ | Written to server.properties and level.dat; e2e checks the listed difficulty `hard`. |
| Bonus chest | ✅ files / 🟡 in-game | **New.** Written to `world_gen_settings.dat` (`bonus_chest`), which mcrs and vanilla both read on first start. Bonus chest + fixed spawn → 400 (vanilla only places it at a spawn it picks). The chest itself was not inspected in-game. |
| Spawn at creation / later | ✅ mcrs | **New.** Creation: level.dat spawn + `initialized`. Later, server stopped: `POST /spawn` edits level.dat (e2e checked `[16,70,-16]`). Running mcrs: honest 501 (mcrs has no `/setworldspawn`). Running Java: `/setworldspawn` (🟡 not run here). |
| World border | 🟡 Java only | **New** offline editing (`world_border.dat`) and border at creation. mcrs has no world border (fixed at ±29,999,984) → 501 at creation and on the border form (e2e). Java path (live `/worldborder`, offline file) not run in this audit. |
| Create world UI | ✅ code, 🟡 browser | Bonus chest, fixed spawn, border fields added. Typechecks (`tsc --noEmit`); not clicked through in a browser. |
| Import (upload zip) | ✅ | e2e: zip of the official-26.2-server world imported, deep-validated (3728 records, 0 damaged), activated. A **bot joined** mcrs, `/seed` → `8675309`, and level.dat was upgraded to 5023 after stop. |
| Older-version handling / incompatible detection | ✅ | **Bug fixed:** validation was server-agnostic and said "the server will upgrade it" for any older world, but mcrs refuses pre-26.1 layouts. It now depends on the instance: e2e importing the official-1.21.11 world into mcrs → 422 *"mcrs cannot load this world: DataVersion 4671 is from before 26.1 and it uses the pre-26.1 folder layout (region, DIM-1, DIM1, playerdata, entities, poi) … Open it once with the official 26.3 server … with --forceUpgrade … then import that copy"*. Nothing is installed. Pre-1.18 data and pre-1.18 chunk records get their own messages; newer worlds are refused by both servers. Activating an incompatible world → 409. The Java verdict is "upgrades on start". |
| Corruption detection (not silently fixed) | ✅ | **Bug fixed:** deep validation counted every older chunk as an "issue" and mixed version noise with damage. A new read-only `deep_scan` classifies each record (current / older / pre-1.18 / newer / damaged) and sets `corrupted`. e2e: smashed one chunk record and pointed one header entry past EOF → `corrupted=true`, `1 damaged`, and the region file is byte-identical afterwards. The UI shows a red notice and the per-record counts. |
| Export → re-import round trip | ✅ | e2e: exported zip re-imported as `hw_copy`; every file is byte-identical (sha256 tree compare). |
| Clone / rename / delete | ✅ | e2e: clone is byte-identical; rename moves the folder; delete with `backup_first` leaves a backup and removes the folder. |
| Reset dimension (Overworld/Nether/End data) | ✅ | e2e: Nether reset removes `dimensions/minecraft/the_nether` and keeps the overworld. The list shows per-dimension region counts and sizes (26.x and legacy layouts). |
| Pre-generation start / progress / speed / ETA | ✅ | e2e radius 32 (4225 chunks) on mcrs: `done 416/4225, 667 chunks/s, eta 6 s`. A nether radius-4 task ran to `done`. |
| Pre-generation pause / resume / cancel | ✅ | e2e: paused → `done` unchanged over 3 s, `eta_s` null; resumed → progress again (1056 done); cancel → `cancelled`; resume after cancel → error. |
| Pre-generation centre | ✅ | **Bug fixed:** the UI labelled the centre "block" but sent it as chunk coordinates (mcrs `ChunkPos`), so a 1000-block centre went to chunk 1000 (16,000 blocks). The UI now converts blocks to chunks (floor /16) and shows the chunk; the task table shows dimension, centre and radius. |
| Pre-generation CPU/RAM while running | ✅ | `GET /pregen` → `process {cpu_pct, rss_bytes, chunk_gen_per_sec}` from the metrics sampler (spawned by `main.rs`). Test `mc-panel/tests/automation.rs::pregen_shows_process_usage_while_running` (ignored by default, needs `MCRS_BIN` + server.jar) runs the sampler with a 2 s interval against a real mcrs: during a radius-40 task it read `cpu_pct 671.2, rss_bytes 172605440, chunk_gen_per_sec 286.71`. Tasks live in the server only and are lost on restart (said in the UI). |
| Backups: create (hot, mcrs) | ✅ | e2e: `save-off` → `save-all flush` → archive → `save-on` on a running mcrs; `verified: true`. |
| Backups: download | ✅ | e2e: sha256 of the downloaded file = the recorded checksum. |
| Backups: restore byte-identical | ✅ | e2e: cold backup, then level.dat overwritten with garbage and a region file deleted, then restore → all 30 files byte-identical. |
| Backups: schedule / retention | ✅ keep-last / 🟡 max-age | Test `mc-panel/tests/automation.rs::scheduled_backups_with_retention_and_missed_runs`: a `*/5 * * * *` backup job driven by the scheduler with a fake clock runs 4 times (`kind: scheduled`), `keep_last 2` leaves the 2 newest rows and exactly their 2 archives on disk. **Bug fixed:** two backups within one second got the same file name, so retention of the older one deleted the newer one's archive; names now get a `-N` suffix. Max-age retention is not exercised (needs days of clock). |
| Data packs: list / upload | ✅ | e2e: zip upload (pack.mcmeta checked; a non-zip → 400). The list shows new packs (in neither list) as enabled, like vanilla's auto-enable. |
| Data packs: enable / disable (mcrs) | ✅ | **Server gap fixed** (coordinator request): mcrs auto-loaded every pack and ignored level.dat's lists. `mc-server/src/item/resources.rs` now passes level.dat `DataPacks {Enabled, Disabled}` to the existing vanilla selection (`PackStack::from_world` → `PackRepository::configure`). **Server behaviour proof (e2e):** pack enabled → `function featb:hello` prints `featb-pack-loaded`; disabled in the panel (server stopped) → after restart `Unknown function featb:hello`. Live toggle on a running mcrs → 409 (no `/datapack` yet; the UI disables the switch). |
| Data packs: enable / disable (Java) | 🟡 | Live: `/datapack list available` first (vanilla `getPack` does not rescan the folder, so freshly uploaded packs were "Unknown"; **fixed**), then `/datapack enable|disable`. Offline: level.dat. Not run against the official server in this audit. |
| Data packs: delete | ✅ code | Unchanged path; not part of the e2e. |

## Bugs fixed
1. World validation was not server-aware. Pre-26.1 and pre-1.18 worlds were accepted for mcrs with
   "will be upgraded", and mcrs then refused to start. They are now rejected on import/activation with
   an explanation and the fix (official server with `--forceUpgrade`).
2. Deep validation reported every older-version chunk as an issue and did not separate damage. It now
   classifies each record and flags `corrupted`; it stays read-only (proven byte-identical).
3. Pre-generation centre: blocks were sent as chunk coordinates (16× off).
4. Live data-pack enable on Java failed for freshly uploaded packs (no rescan).
5. mcrs ignored level.dat's enabled/disabled data packs (server fix, see above).
6. Border/spawn edits were only possible on a running server. They are now possible offline. On mcrs
   the live commands no longer hang until the 20 s timeout: they return 501.
7. The UI's TypeScript seed parser was replaced by the backend's `mc_anvil::seed::parse_seed`.
8. The generator-settings hint was wrong for single_biome_surface.

## Known gaps
- mcrs: no `/datapack`, `/worldborder`, `/setworldspawn`, and no world border at all (gameplay scope).
  Registries/tags from data packs are not applied by mcrs (only recipes, loot, functions, advancements).
- mcrs does not convert pre-26.1 folder layouts (no FileFixerUpper); conversion must go through the official server.
- Not verified in this audit: the Java/official-server flows, scheduled backups and retention end to
  end, pregen CPU/RAM display, and a browser click-through of the new UI fields.
