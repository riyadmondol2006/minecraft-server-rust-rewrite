# Built-in skin restoring (native replacement for the SkinRestorer mod)

mcrs ships a built-in, native equivalent of the server-side Fabric mod **SkinRestorer**
(Lionarius, MIT, v2.11.0 for 26.3, analysed from the user-supplied jar; decompiled reference in
gitignored `reference/skinrestorer/`). No mods, no Java, no plugin loader. By default it runs in
**`auto`** mode: active exactly when `server.properties` has `online-mode=false` (offline/cracked
servers, where players would otherwise all appear as Steve/Alex) and inactive with
`online-mode=true` (Mojang already provides each player's skin). It can be forced on or off and
configured from the admin panel (3-way control "Auto (recommended) / On / Off") or `mcrs.toml`,
live while the server runs.

## Master switch: `[skins] enabled`

| Value | Meaning |
|---|---|
| `"auto"` (default) | active iff `online-mode=false` |
| `true` | always active (also on online-mode servers; there auto-fetch only replaces textures with `join.auto_fetch.override_existing`) |
| `false` | always inactive: no fetching, nothing applied; online players get their own textures back, saved skins stay on disk |

TOML and JSON accept `true` / `false` / `"auto"`; files written before `auto` existed keep their
boolean meaning. `mcrs:skins/config` reports both the configured value (`config.enabled`) and the
effective state: `effective = {active, configured, online_mode, reason}` (e.g. `reason` = "Active
because online-mode is off (players would otherwise appear as Steve/Alex)"). `online-mode` is read
once at startup (it cannot change while the server runs).

**Default result**: every player gets their **own original Mojang skin** — `join.auto_fetch.enabled
= true` with `providers = ["mojang"]` looks the player's username up at Mojang (name → UUID →
session-server profile with the signed `textures` property), and `join.refresh_skin = true` refreshes
it on later joins.

## What it solves

A player's skin is the signed `textures` property of their GameProfile. Online-mode servers get it
from Mojang's session server during authentication. **Offline-mode** servers (and servers behind
some proxies) receive no properties, so everyone appears as a default skin. SkinRestorer fetches the
signed `textures` property itself and puts it into the profile that the server broadcasts in
`ClientboundPlayerInfoUpdatePacket` (ADD_PLAYER action), so every vanilla client renders it.
It also lets players/operators set any skin at runtime.

The client only renders textures whose property carries a **valid Yggdrasil signature** from
Mojang (and only from Mojang texture domains). Therefore custom images must be signed by uploading
them through **MineSkin** (which returns a Mojang-signed property). We never forge or strip
signatures.

## Behaviour to reproduce (from the mod's code)

**Login** (vanilla `ServerLoginPacketListenerImpl.verifyLoginAndFinishConnectionSetup`, after
authentication, before `PlayerList.canPlayerLogin`): runs asynchronously, never on the tick thread.
The mod holds the login until the fetch is done (bounded by `request.timeout`, default 10 s), i.e. a
full round trip to Mojang (1–10 s measured from this machine) on every join. **mcrs deviation for
vanilla-like login latency**: a player with a saved skin logs in at once (joins with the saved skin;
the refresh runs in the background); a player without one waits at most 250 ms (cache, store and
local-provider answers arrive within that); a fetch still running then finishes in the background and
is applied live with the refresh sequence below (nothing is sent if the skin did not change). Unknown
names (Mojang 404/204) are cached like hits for the provider's cache TTL, and an HTTP 429 makes
that endpoint fail at once for its `Retry-After` (default 60 s, max 10 min) instead of being asked
again; at most 8 fetches run at once and waiting for a slot counts towards `request.timeout`. Steps:
1. If a saved skin exists for the UUID: record the profile's current `textures` as `originalValue`;
   if `join.refresh_skin` (default true) and the saved provider is not in `skip_refresh_providers`,
   re-fetch from the saved provider/argument/variant and save.
2. Else if auto-fetch applies — `(no textures && auto_fetch.enabled)` (default true) or
   `(has textures && auto_fetch.override_existing)` (default false) — try each username-type provider
   in `auto_fetch.providers` (default `["mojang"]`) with the player's name; first success is saved.
3. On fetch failure: log a warning and continue the login with whatever the profile has.
4. If the connection drops during the wait, discard cached state.

**Join** (`PlayerList.placeNewPlayer` head): if a saved skin exists, replace the `textures` property
in the player's GameProfile (after `join.apply_delay` ticks, default 0) before the player info is
broadcast. **Disconnect**: evict from the in-memory cache.

**Live change** (`SkinService.applySkin` + `PlayerUtils.refreshPlayer`): replace the profile
`textures`, then: broadcast PlayerInfoRemove + PlayerInfoUpdate(initialising) to all; for every
observer tracking the player, remove + re-add the player entity (and the observer for the player);
send the player itself a bundle {Respawn (same dimension, keep all data flag 3), GameEvent
LEVEL_CHUNKS_LOAD_START}, then teleport to current position, motion, passengers/vehicle, abilities,
experience, permission level, level info (time/weather/border), all player info, active effects.

**Providers** (name → parameter):
| Name | Parameter | Source |
|---|---|---|
| `mojang` | username | name→UUID via `api.minecraftservices.com/minecraft/profile/lookup/name/{name}`, then `sessionserver.mojang.com/session/minecraft/profile/{undashed}?unsigned=false` |
| `web` | URL + variant (classic/slim) | download image (SSRF-safe, size-capped, PNG 64×64/64×32 validated, optional domain allow-list) → MineSkin generate (optional API key) → signed property |
| `ely.by` | username | `skinsystem.ely.by/textures/signed/{name}?unsigned=false` (disabled by default: vanilla clients reject non-Mojang texture domains/signatures — kept for authlib-injector setups) |
| `collection` | file id | local directory of pre-signed skin JSON files |
| `empty` | — | remove skin (default Steve/Alex) |
Each provider has a TTL cache (configurable) and the HTTP client honours a timeout and rate limits.

**Command** `/skin` (permission level `command.permission_level`, default 0; acting on `targets`
needs `command.targets_permission_level`, default 2): `set mojang <name>`, `set web <url> [classic|slim]`,
`set ely.by <name>`, `set collection <id>`, `reset` (restore originalValue), `refresh`, `clear`
(empty skin), optional `[<targets>]`; `/skin config reload` (level 4). Offline targets: saved only.

**Storage** (compatible with SkinRestorer so worlds migrating from Fabric keep skins): one JSON per
UUID in `<world>/skinrestorer/<uuid>.json` (location `world`, default) or a global directory:
`{"version": N, "provider": "...", "argument": ..., "variant": ..., "value": {"name":"textures","value":"...","signature":"..."}, "originalValue": {...}}`
— check `SkinIO`/`JsonMigrator`/`SkinValue` in the reference for the exact keys and version number.

## mcrs integration

- Crate `mc-skins`: config, storage, providers, caches, HTTP (rustls), the login decision logic and
  pure functions computing what to apply. No dependency on mc-server internals.
- `mc-server`: login hook (async, bounded), profile property replacement, `/skin` command,
  refresh packet sequence, management RPC methods:
  `mcrs:skins/config` → `{config, warnings, effective}`, `mcrs:skins/config/set {config}` (validated,
  persisted, applied live; becoming inactive stops all fetching and restores original textures for
  online players, becoming active applies saved skins),
  `mcrs:skins/get {player}`, `mcrs:skins/set {player, provider, argument, variant}`,
  `mcrs:skins/reset {player}`, `mcrs:skins/list`.
- Config lives in `mcrs.toml` under `[skins]` (`enabled = "auto"` by default).
- Panel: "Skins" page — 3-way master control "Auto (recommended) / On / Off" with the effective state
  and its reason, all options, MineSkin API key (stored as a secret),
  per-player current skin preview (head rendered from the decoded texture URL), set from
  username / URL / PNG upload, reset. For **Java** instances it is clearly labelled
  "built-in skin restoring is only available on the mcrs server" (no fake toggle).
