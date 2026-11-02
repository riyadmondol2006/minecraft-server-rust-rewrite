# Real-client compatibility (Minecraft Java 26.3)

Goal: players with the normal game, or with Fabric and popular client mods, can play on `mcrs`
the same way as on the official `server.jar`. This page records what was tested with **real
game clients** (not the protocol test client), the result for each feature, the bugs this
found and how they were fixed, and what still differs.

Run on 2026-11-02 against the `mcrs` tree of that day, with the official 26.3 server as the
control on the same machine and the same scripted session.

## How it was tested

* **Client**: the official 26.3 client (`client.jar`, libraries and non-sound assets from
  Mojang's piston-meta/piston-data, every file SHA-1 checked), Java 25, offline account
  `Compat`, joined with `--quickPlayMultiplayer`. It ran on a **private Xvfb display** (Fedora's
  signed `xorg-x11-server-Xvfb` RPM, extracted without root) with Mesa llvmpipe OpenGL 4.6
  (`Using graphics backend OpenGL … Mesa 26.2.5`, `Created window using SDL video driver: x11`).
  The wrapper removes `WAYLAND_DISPLAY`, the session bus and the audio device so nothing
  reaches the desktop, GPU or speakers.
* **Fabric**: loader 0.20.1 from meta/maven.fabricmc.net (hash-checked), Fabric API
  0.165.0+26.3; mod pack from the Modrinth API (SHA-512 checked): Sodium 0.9.3-beta.1, Lithium
  0.26.3, Iris 1.11.7 (no shader pack loaded), Mod Menu 21.0.0, Xaero's Minimap 26.6.2,
  JourneyMap 6.0.10, AppleSkin 3.0.10, Jade 26.3.5 (+ placeholder-api 3.2.0, a dependency):
  65 mods loaded.
* **Servers**: official `server.jar` 26.3 on port 25750 and `mcrs` (release build) on 25751,
  both `online-mode=false`, same seed (`compat-test-1`), view distance 6.
* **Session** (`tools/compat/drive_session.py`, xdotool on the private display): join → chat →
  command with tab completion → build a sky arena by commands → summon cow/sheep/pig/zombie →
  walk, sprint, jump → break a grass block by hand (survival) → place blocks → open
  inventory → place and open crafting table, chest, furnace → `/kill` → death screen →
  Respawn → build and light a nether portal and stand in it → `/execute in the_nether run tp`
  and back → give items and move → pause menu → Disconnect → reconnect. A screenshot is taken
  after each step, and the client log and server log lines of each step are recorded. Before a
  step needs the world, the driver checks that no screen is open (the client hides the cursor
  in-world; read through XFixes) and closes menus or presses Respawn otherwise.
* **Checks**: in the client log, everything after `Connecting to`: no `Failed to decode`,
  `Network Protocol Error`, missing registry/tag, unknown packet or disconnect. Server logs,
  and the screenshots compared with the control.

Reproduce: see "Reproducing" at the end.

## Matrix

✅ = works like the official server · ⚠️ = works with a difference · ❌ = does not work.
"Official" = the control run with the same client on `server.jar`.

| Feature | Vanilla 26.3 client | Fabric + Fabric API | Fabric + mod pack | Notes |
|---|---|---|---|---|
| Status ping / server list | ✅ | ✅ | ✅ | MOTD, player sample, protocol 777 |
| Login, configuration, join | ✅ | ✅ | ✅ | brand `vanilla` / `fabric`; Fabric's `minecraft:register` and Jade's `jade:client_handshake` payloads are ignored like vanilla |
| Client log after joining | ✅ clean | ✅ clean | ✅ clean | only `Requested post effect does not exist: minecraft:end_of_frame` (also on official) and, modded, Xaero's `Server side doesn't have XaeroLib installed` (also on official) |
| Terrain, sky, biome colours, lighting | ✅ | ✅ | ✅ | |
| Mobs visible and animated (cow, sheep, pig, chicken, zombie) | ✅ | ✅ | ✅ | minimaps show the mobs; Jade shows block/mob tooltips |
| Chat | ✅ | ✅ | ✅ | official shows `[Not Secure]`; mcrs relays as disguised chat (no signed chat) |
| Commands + tab completion (`/gamem` → `gamemode`) | ✅ | ✅ | ✅ | |
| Walk, sprint, jump, fall | ✅ | ✅ | ✅ | no movement kicks |
| Break block (survival, by hand), drop | ✅ | ✅ | ✅ | |
| Place blocks | ✅ | ✅ | ✅ | |
| Inventory screen | ✅ | ✅ | ✅ | |
| Crafting table / chest / furnace menus | ✅ | ✅ | ✅ | |
| Death screen, Respawn | ✅ | ✅ | ✅ | a player who logs out dead rejoins on the death screen, like vanilla |
| Nether portal (build, light, travel) | ✅ | ✅ | ✅ | portal travel was missing in the first build of the day and landed during the run |
| Dimension change by command (`/execute in … run tp`) | ⚠️ | ⚠️ | ⚠️ | works without rotation; `… run tp x y z yaw pitch` answers "not implemented yet in mcrs" (cross-team request) |
| Advancements / toasts | ⚠️ | ⚠️ | ⚠️ | advancements work; no "New Recipe(s) Unlocked" toasts: the recipe book receives no entries (known gameplay gap, agent C2) |
| Pause menu, Disconnect | ✅ | ✅ | ✅ | server logs `lost connection: Disconnected` like vanilla (**fixed**) |
| Reconnect: position, rotation, inventory, selected slot kept | ✅ | ✅ | ✅ | `compat-mcrs-reconnect-persistence.png` |
| `bug-report-link` → pause menu "Server Links…" → "Report Server Bug" | ✅ | — | — | **fixed** (was never sent) |
| Code of conduct screen (`enable-code-of-conduct`) | ✅ | — | — | colour codes stripped like vanilla |
| Required resource pack: prompt with server message, download, applied | ✅ | — | — | declining closes the connection on both servers |
| Full registry data (client does not accept the offered known packs) | ✅ | — | — | **fixed** (was a kick); bytes identical to the official server |
| View distance 32 (server + client), fresh terrain | ✅ | — | — | **fixed**: the server froze for good and the client timed out (deadlock); ~4000 chunks stream now, with two "Can't keep up" spikes of ~2 s while generating |

"—" = not repeated with that client (the code path does not depend on client mods).

Screenshots (left = official server, right = mcrs, unless the name says otherwise):

| | |
|---|---|
| ![](screenshots/compat-vanilla-mobs-java-vs-mcrs.png) mobs | ![](screenshots/compat-vanilla-inventory-java-vs-mcrs.png) inventory |
| ![](screenshots/compat-vanilla-crafting-java-vs-mcrs.png) crafting table | ![](screenshots/compat-vanilla-mcrs-chest-furnace.png) mcrs: chest, furnace |
| ![](screenshots/compat-vanilla-death-java-vs-mcrs.png) death screen | ![](screenshots/compat-vanilla-portal-java-vs-mcrs.png) standing in a portal (mcrs first build: no travel yet; fixed later in the day) |
| ![](screenshots/compat-vanilla-mcrs-suggest-break.png) mcrs: tab completion, broken block | ![](screenshots/compat-fabric-mcrs.png) mcrs, Fabric + API: mobs, Nether |
| ![](screenshots/compat-modded-java-vs-mcrs.png) mod pack (JourneyMap, Xaero's, Jade, AppleSkin) | ![](screenshots/compat-modded-mcrs-mobs-nether.png) mcrs, mod pack: mobs, Nether |
| ![](screenshots/compat-mcrs-code-of-conduct-resource-pack.png) mcrs: code of conduct, required pack | ![](screenshots/compat-mcrs-resource-pack-applied.png) mcrs: pack applied (magenta dirt) |
| ![](screenshots/compat-mcrs-server-links.png) mcrs: Server Links | ![](screenshots/compat-mcrs-full-registry-nbt.png) mcrs: full registry NBT path |
| ![](screenshots/compat-mcrs-view-distance-32-f3.png) mcrs: view distance 32 | ![](screenshots/compat-mcrs-reconnect-persistence.png) mcrs: before disconnect / after reconnect |

## Bugs found and fixed

1. **Server-wide freeze at large view distances (deadlock).** With view distance 32 the
   vanilla client timed out 30 s after joining (`Client disconnected with reason: Timed out`);
   mcrs stopped ticking for good (status still answered, the player was never removed, SIGTERM
   could not stop it). Backtraces: every generation worker waited on the structure lock, one
   worker held it inside `StructureManager::beardifier_for` and waited on a structure-start
   mutex **it already held**: when one chunk holds the starts of two structures that both
   reference the chunk being generated, the starts of that chunk were locked once per
   reference while earlier guards were kept. Fix (mc-worldgen `structure/integration.rs`):
   lock each source chunk's starts once and pick, per reference and in reference order, the
   same start as before (Beardifier output unchanged: `structure_terrain` still matches
   vanilla). Regression test: `crates/mc-worldgen/tests/structure_beardifier_shared_chunk.rs`
   (finds such a chunk near (6000, 6000) for the seed of the test world and requires
   `beardifier_for` to finish).
2. **Clients that do not accept the offered known packs were kicked.** mcrs disconnected them
   ("requires an unmodified client"). Vanilla sends every registry entry with its network NBT
   instead (`SynchronizeRegistriesTask.handleResponse`). This affects clients of another
   version behind a proxy (ViaVersion/ViaFabricPlus), and any client once the server offers
   packs a client lacks. Fix: `GameData` builds the `registry_data` packets with entry origins
   (`DataRegistries::synced_for`) and lazily the full-NBT set (`synced_for(&[])`); the
   configuration phase sends the full set when the answer differs from the request. Verified:
   **byte-identical to the official server** (32 packets, 432 entries with NBT, 157,807 bytes:
   `client_compat::full_registry_data_matches_vanilla`), and with the real client through the
   test hook `MCRS_TEST_EXTRA_KNOWN_PACK` (the client accepts only `minecraft:core` of the two
   offered packs, gets full NBT, and plays normally; screenshot above).
3. **`bug-report-link` was ignored.** Vanilla sends `server_links` (BUG_REPORT) right after the
   brand when the property parses as an http(s) URI; the client then shows "Server Links…" in
   the pause menu. Added the packet (mc-protocol `config::ServerLinks`) and the vanilla
   validation. Bytes identical to the official server (same differential test); the real
   client shows the link screen.
4. **Unsolicited cookie responses** were ignored in play and closed the connection without a
   reason in configuration; vanilla disconnects with
   `multiplayer.disconnect.unexpected_query_response` in both phases. Now the same.
5. **Disconnect log line.** mcrs logged `lost connection: connection closed` (or nothing at
   INFO during configuration); vanilla logs `lost connection: Disconnected` when the client
   closes the socket, and `Name (uuid) lost connection: …` in configuration. Now the same.
6. Custom payloads on unknown channels are still ignored (vanilla `DiscardedPayload`, ≤ 32767
   bytes), now logged at debug level with channel and size. Covered by
   `client_compat::modded_client_traffic_is_ignored_like_vanilla` (Fabric's
   `minecraft:register`/`c:version`/`c:register`/`fabric:*`, a 32767-byte payload, dialog
   `custom_click_action` in both phases, out-of-range chunk-batch rates, client tick end).

Other bugs seen with the real client, outside this area (recorded as cross-team requests in
docs/STATUS.md):

* A newly spawned chicken lays an egg on its first tick: vanilla's constructor sets
  `eggTime = random.nextInt(6000) + 6000`, mcrs starts at 0 (entity/mobs/animal.rs).
* Command feedback formatting: `/tp` prints `0.50, 151.00` where vanilla prints
  `0.500000, 151.000000` (`%f`); the console log shows untranslated item names
  (`Gave 16 [item.minecraft.cobblestone]`, vanilla `[Cobblestone]`); the "Diamonds!"
  advancement message comes after the `/give` feedback instead of before it.
* `/execute in <dim> run tp <x y z> <yaw pitch>` is refused ("not implemented yet").
* No recipe-book entries, so no "New Recipe(s) Unlocked" toasts (already known, C2).
* Generating ~4000 fresh chunks for a view-distance-32 player caused two ~2 s "Can't keep up"
  tick spikes (perf).

## Remaining differences / not tested

* **Online mode** with Microsoft accounts and **secure (signed) chat** were not tested (no
  accounts here). mcrs relays chat unsigned and tells clients secure chat is not enforced, so
  the client shows "Chat messages can't be verified" (the official server showed the same toast
  in offline mode).
* `update_enabled_features` always advertises `minecraft:vanilla`: worlds with experimental
  features (`minecart_improvements`, `trade_rebalance`, `redstone_experiments`) are not
  advertised to clients, matching what mcrs simulates (vanilla data only).
* Data packs in `world/datapacks` do not add synchronized registry entries in mcrs (registries
  and tags come from the vanilla pack; see "Storage & registries"); once they do, the new
  configuration code already sends those entries with NBT.
* Only Fabric was tested; Forge/NeoForge (their own handshake channels) and Quilt were not.
  ViaFabricPlus/other-version clients were exercised only through the full-NBT path above.
* Shader packs (Iris loaded without one), voice chat mods, server-side-mod-dependent client
  mods (Xaero's waypoints sharing, JourneyMap server features) are out of scope: they need
  their server mod, which neither server has.

## Reproducing

```sh
# client + assets (≈ 230 MB, sounds skipped) and Fabric, all hash-checked, under run/compat/
python3 -I tools/compat/fetch_client.py 26.3 run/compat/mc
python3 -I tools/compat/fetch_fabric.py loader 26.3 0.20.1 run/compat/mc run/compat/fabric/profile.json
python3 -I tools/compat/fetch_fabric.py mods 26.3 run/compat/game-modded/mods fabric-api sodium lithium iris modmenu xaeros-minimap journeymap appleskin jade
# a private X server (Fedora: `dnf download xorg-x11-server-Xvfb`, rpm2cpio | cpio -idm)
Xvfb :87 -screen 0 1280x720x24 -nolisten tcp +extension GLX &
# servers: run/compat/java-server (server.jar, port 25750), run/compat/mcrs-server (mcrs, 25751)
tools/compat/session.sh :87 vanilla-mcrs 127.0.0.1:25751 run/compat/mcrs-server/server.out run/compat/game-vanilla [--server-links]
tools/compat/session.sh :87 modded-mcrs 127.0.0.1:25751 run/compat/mcrs-server/server.out run/compat/game-modded \
    --fabric "$PWD/run/compat/fabric/profile.json"
```

`options.txt` of each game directory: `onboardAccessibility:false`, `skipMultiplayerWarning:true`,
`joinedFirstServer:true`, `pauseOnLostFocus:false`, `soundCategory_master:0.0`,
`renderDistance:6`. Screenshots, per-step JSON results and client logs land in
`run/compat/shots/`. Regression tests: `cargo test -p mc-server --test client_compat`
(`-- --ignored` adds the differential against the official server, ports 25752-25756) and
`cargo test -p mc-worldgen --test structure_beardifier_shared_chunk`.
