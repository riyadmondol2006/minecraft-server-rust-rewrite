# mc-skins

Built-in skin restoring for mcrs: a native Rust equivalent of the Fabric mod **SkinRestorer**
(Lionarius, MIT, v2.11.0 — behaviour studied from the decompiled jar, code written from scratch).
Independent of `mc-server` internals; the server integrates it through [`SkinService`].

Why: offline-mode servers (and some proxy setups) receive no `textures` property, so everybody
looks like Steve/Alex. The client only renders textures signed by Mojang, hence skins come either
from Mojang's session server or are signed through [MineSkin](https://mineskin.org). Signatures are
never forged or stripped.

## Quick start

```rust
use mc_skins::{SkinService, SkinsConfig, ServiceDirs};

let cfg = SkinsConfig::from_toml_document(&std::fs::read_to_string("mcrs.toml")?)?.sanitized();
let svc = SkinService::new(cfg, ServiceDirs { server_dir: ".".into(), world_dir: "world".into() })?;
```

`SkinService` is `Send + Sync`; hold it in an `Arc`. All async methods run on a tokio runtime
and never block a thread.

## Integration contract for `mc-server`

### 1. Login (after authentication, before `canPlayerLogin`)

```rust
let current = first_textures(&profile.properties);               // Option<&Property>
let saved = svc.on_login(profile.id, &profile.name, current).await; // Option<SkinValue>
```

* Run it in a task. It waits at most `request.timeout` (10 s, *including* the wait for one of the 8
  fetch slots) and **never fails** — provider errors are logged and the login goes on.
* The mod keeps the connection in "logging in" until the future is done (a Mojang round trip on every
  join). mc-server instead waits at most 250 ms (nothing when a skin is saved already), lets the task
  finish in the background and applies the result live (`on_join` + refresh sequence) — see
  `crates/mc-server/src/game/skins.rs::login`.
* Fast negative answers: the `mojang` and `ely.by` providers cache "no such profile" (404/204) like
  a hit for their cache TTL, and after HTTP 429 an endpoint fails at once with `RateLimited` for the
  `Retry-After` time (default 60 s, capped at 10 min) — `cache::Backoff`.
* It does the fetching and saving; it does **not** change the profile. The profile is changed at join.
* If the connection drops while waiting: call `svc.on_disconnect(uuid)` (drops cached state).
* Inactive service (see §6) → returns `None` immediately.

### 2. Join (`PlayerList.placeNewPlayer`, before the player info is broadcast)

```rust
if let Some(ApplyPlan::Change { new_textures, .. }) = svc.on_join(uuid, first_textures(&profile.properties)) {
    replace_textures(&mut profile.properties, new_textures);    // None removes `textures`
}
```

With `join.apply_delay > 0` wait that many ticks, re-look the player up (skip if gone) and then
apply; because the player is connected by then, additionally run the **refresh sequence** below.
At join time (delay 0) no refresh packets are needed. `on_join` also persists the original
textures (`originalValue`) the first time a skin is saved for the player.

### 3. Disconnect (`PlayerList.remove` / `removeAll`)

`svc.on_disconnect(uuid)` — evicts the in-memory entry; the file stays.

### 4. `/skin` command

```rust
let cmd = svc.parse_command(rest_of_line)?;                // typed SkinCommand, ParseError -> usage message
cmd.authorize(&svc.config().command, sender_permission_level)?;   // CommandError -> failure message
```

Grammar (`parse` also accepts a leading `/skin`; arguments may be `"quoted"`):

```
/skin set mojang <name> [targets]          /skin set ely.by <name> [targets]
/skin set collection <seed|name> [targets]
/skin set web [classic|slim] <url> [targets]      (variant before or after the URL; default = auto)
/skin clear [targets]       /skin reset [targets]       /skin refresh        /skin config reload
```

Only providers that are `enabled` (the *public* ones, see `svc.command_syntax()`) are accepted by
`set`; `svc.suggestions(provider)` feeds tab completion. Permissions: base commands need
`command.enabled` and `command.permission_level` (0); a `targets` argument needs
`command.targets_permission_level` (2); `config reload` always needs level 4. `command_visible()` tells
whether to show `/skin` to a sender at all.

The server resolves `targets` (selector / name / UUID; with `online-mode=false` a plain name is
accepted for offline players: `UUIDUtil.createOfflinePlayerUUID(name)`), then per target:

| Command | Calls |
|---|---|
| `set` / `clear` | `let v = svc.fetch(&cmd.context().unwrap()).await?;` then online target: `svc.apply_online(uuid, current, v.clone(), true)?` ; offline target: `svc.save_offline(uuid, v)?` (returns whether the file changed) |
| `reset` | `svc.reset(uuid, current)?` → `None` = "no changes"; `Some(plan)` → apply plan to an online target (the saved file is already deleted) |
| `refresh` | `svc.refresh_context(uuid, name, has_textures)` → `Some((ctx, save))`: `fetch(&ctx)` then `apply_online(.., save)`; `None` = nothing to do |
| `config reload` | re-read `mcrs.toml`, `svc.reload(cfg)`, resend command trees |

Send "loading..." first and the result when the (async) fetch finishes; never block the tick thread.
Messages (vanilla translation keys of the mod): loading / ok / no changes / failed `<reason>` /
affected `<players>` / saved for offline `<players>` / config reloaded.

An `ApplyPlan::Change { new_textures, .. }` means: replace the `textures` property of the profile
(`replace_textures`), then, if the player is connected, run the refresh sequence. `Unchanged` means
the profile already shows that skin: do nothing (not even packets).

### 5. The refresh sequence (`PlayerUtils.refreshPlayer`)

Make every client re-read the changed profile of a *connected* player `P` in dimension level `L`:

1. Broadcast to **all** players `ClientboundPlayerInfoRemovePacket([P.uuid])`, then
   `ClientboundPlayerInfoUpdatePacket.createPlayerInitializing([P])` (ADD_PLAYER with the new profile and
   the usual initial actions: game mode, listed, latency, display name…).
2. If P's entity is tracked (chunk map `entityMap[P.id]`): for each observer `O` in a *copy* of its
   `seenBy` set: `tracked(P).removePlayer(O)`; if `O` has a tracked entity: `tracked(O).removePlayer(P)` then
   `tracked(O).updatePlayer(P)`; finally `tracked(P).updatePlayer(O)`. (Net effect: entity-remove +
   re-spawn both ways, so P's entity re-renders with the new skin.)
3. Unless P is dead or dying — resync **P itself**:
   1. `ClientboundBundlePacket[ ClientboundRespawnPacket(P.createCommonSpawnInfo(L), dataToKeep = 3 /* KEEP_ATTRIBUTES | KEEP_ENTITY_DATA */), ClientboundGameEventPacket(LEVEL_CHUNKS_LOAD_START, 0.0) ]`
      (a respawn into the same dimension makes the client rebuild its player entity/skin);
   2. `connection.teleport(x, y, z, yRot, xRot)` (current position/rotation);
   3. `ClientboundSetEntityMotionPacket(P)`;
   4. vehicle: `ClientboundSetPassengersPacket(vehicle)` if riding; `ClientboundSetPassengersPacket(P)` if P has passengers;
   5. `P.onUpdateAbilities()`; `P.giveExperiencePoints(0)` (resends XP);
   6. `playerList.sendPlayerPermissionLevel(P)`; `sendLevelInfo(P, L)` (time, weather, world border);
      `sendAllPlayerInfo(P)` (inventory/containers, health, food, selected slot…);
   7. for every active effect: `ClientboundUpdateMobEffectPacket(P.id, effect, false)`.

### 6. Master switch (`enabled`: `true` / `false` / `"auto"`)

`enabled` is `Enabled::{Auto, On, Off}` (serialized `"auto"` / `true` / `false`; booleans of older
files keep their meaning). The default `Auto` is active exactly when the server runs with
`online-mode=false`. Tell the service the server's mode once at startup:
`svc.set_online_mode(props.online_mode)`; `svc.is_enabled()` is the *effective* state and
`svc.effective()` returns `EffectiveState {active, configured, online_mode, reason}` for the UI
(`SkinsConfig::effective(online_mode)` computes the same without a service, e.g. in the panel while
the server is stopped).

Becoming inactive (`svc.reload(cfg)` with `Off`, or `Auto` on an online-mode server): no more
fetching/applying. For every online player call
`svc.on_disable(uuid, current)` and, on `Change`, replace the textures + refresh sequence
(restores their own textures; the saved files stay). Turning it on again: `svc.on_join(uuid, current)`
for each online player (+ refresh sequence on `Change`).

### 7. RPC methods (`docs/skins.md`), suggested JSON shapes

All helpers exist in this crate; `player` is resolved to a UUID by the server (online name, offline name, or UUID).

| Method | Params | Result |
|---|---|---|
| `mcrs:skins/config` | – | `{"config": svc.config().redacted().to_json(), "warnings": [FieldError], "effective": svc.effective()}` (API key shown as `********`; `effective` = `{active, configured, online_mode, reason}`) |
| `mcrs:skins/config/set` | `{"config": <SkinsConfig JSON>}` | validate+apply: `let mut c = SkinsConfig::from_json(v)?; c.keep_secrets_from(&old); svc.reload(c)` → persist `c.to_toml_section()` into `mcrs.toml`, return as above. `ReloadError::Invalid(Vec<FieldError>)` → JSON-RPC error with the list as `data` |
| `mcrs:skins/get` | `{"player": "<name or uuid>"}` | `SkinDetails` (`uuid, provider, argument?, variant?, value?, originalValue?, textures?{skin_url, model, cape_url?, …}, original_textures?`) or `null` |
| `mcrs:skins/set` | `{"player", "provider", "argument", "variant"?: "classic"\|"slim"}` | `{"changed": bool, "skin": SkinDetails}`; use `fetch` then `apply_online` / `save_offline` |
| `mcrs:skins/reset` | `{"player"}` | `{"changed": bool}` |
| `mcrs:skins/list` | – | `{"skins": [SkinDetails]}` (`svc.list()`, bounded to 20 000) |

PNG upload from the panel: `let v = svc.sign_png(png_bytes, variant).await?;` validates (64×64 / 64×32, ≤ 1 MiB),
signs through MineSkin and returns a `SkinValue` with provider `upload` (never refreshed on join — nothing to
re-fetch) that you hand to `apply_online` / `save_offline` like any other value.

## Configuration (`[skins]` in `mcrs.toml`, same shape as JSON)

Defaults are the mod's, except where noted. Unknown keys are ignored. `SkinsConfig::validate()` returns
`Vec<FieldError {field, message}>` (strict, used for RPC input); `sanitized()` clamps/trims like the mod
(use it for files); `warnings()` lists non-fatal issues.

```toml
[skins]
enabled = "auto"                    # NEW master switch: "auto" (active iff online-mode=false) | true | false

[skins.command]
enabled = true
permission_level = 0                # 0..4: /skin on yourself
targets_permission_level = 2        # 0..4: [targets] argument

[skins.storage]
location = "world"                  # "world" -> <world>/skinrestorer ; "global" -> global_directory
global_directory = "skinrestorer/saved_skins"   # relative to the server dir

[skins.join]
refresh_skin = true                 # re-fetch the saved skin on every join
skip_refresh_providers = []         # providers whose saved skins are not refreshed
apply_delay = 0                     # ticks (0..1200)

[skins.join.auto_fetch]
enabled = true                      # fetch for players that arrive without textures
override_existing = false           # also replace textures the player already has
providers = ["mojang"]              # username-type providers, tried in order

[skins.request]
proxy = ""                          # "host:port" HTTP proxy
timeout = 10                        # seconds, 1..300; also bounds the login wait
user_agent = ""                     # empty -> "mcrs/<version>"

[skins.providers.mojang]
enabled = true                      # "enabled" = offered by /skin set (saved skins keep working)
name = "mojang"                     # alias used in commands/config
[skins.providers.mojang.cache]
enabled = true
duration = 60                       # seconds

[skins.providers.ely_by]            # DISABLED by default (NEW default, mod: enabled)
enabled = false                     # vanilla clients reject Ely.by signatures/domains
name = "ely.by"
[skins.providers.ely_by.cache]
enabled = true
duration = 60

[skins.providers.mineskin]          # the "web" provider
enabled = true
name = "web"
api_key = ""                        # secret; sent as `Authorization: Bearer`
allowed_domains = []                # ["example.com", "*.imgur.com"]; empty = any public host
[skins.providers.mineskin.cache]
enabled = true
duration = 300

[skins.providers.collection]
enabled = false
name = "collection"
directory = ""                      # NEW: dir (relative to <server>/skinrestorer) of pre-signed <id>.json
[skins.providers.collection.cache]
enabled = true
duration = 604800
[[skins.providers.collection.sources]]   # PNG file (relative to <server>/skinrestorer) or URL
path = "skins/knight.png"           # or: url = "https://..."
variant = "classic"                 # optional
name = "knight"                     # optional, usable as the /skin set collection argument
```

Differences from the mod: no `proxy_url_upload` (images are always downloaded by mcrs with the SSRF
guard, validated, and uploaded as bytes); no custom/authlib-injector/SkinShuffle providers; `ely_by`
disabled by default; `[skins.storage].global_directory`; collection `directory`.
Keys are snake_case (the mod's JSON uses camelCase).

## Providers

| Name | Argument | Behaviour |
|---|---|---|
| `mojang` | username | `GET api.minecraftservices.com/minecraft/profile/lookup/name/{name}` → fallback `api.mojang.com/users/profiles/minecraft/{name}` on failures → `GET sessionserver.mojang.com/session/minecraft/profile/{id}?unsigned=false`. Results cached by TTL (name→UUID and UUID→skin, single-flight). |
| `web` | URL (+ `classic`/`slim`) | validate (http/https, allow-list `*.` wildcards, SSRF) → download (≤ 1 MiB, PNG 64×64/64×32) → MineSkin v2 `POST /v2/queue` (multipart) → poll `GET /v2/queue/{job}` (1 s) → `GET /v2/skins/{uuid}`. 429 handling via `Retry-After`/`rateLimit.next.relative`, submissions serialised. |
| `ely.by` | username | `GET skinsystem.ely.by/textures/signed/{name}?unsigned=false` (see caveat above). |
| `collection` | seed or name | picks `named[arg]` else `floorMod(javaHash(arg), n)`; PNG/URL sources are signed via MineSkin, `directory` files are used as is. |
| `empty` | – | no skin (Steve/Alex). Used by `/skin clear`. Hidden from `/skin set`. |

SSRF guard (`ssrf.rs`, `http::Downloader`): only http/https, no credentials in the URL, no `localhost`/`.local`/`.internal`
names, the DNS answer is checked by a custom resolver (any loopback/private/link-local/CGNAT/multicast/unspecified/reserved
address — IPv4, IPv6, IPv4-mapped/compatible, NAT64, 6to4, Teredo — rejects the lookup; the checked address is the one
connected to), at most 3 redirects each re-validated, 1 MiB cap while streaming, PNG signature + chunk CRCs + dimensions.
With an explicit `request.proxy` the proxy resolves the name, so DNS pinning is not possible (host still pre-checked).

## Storage format

`<dir>/<uuid>.json` (hyphenated lower-case UUID), written like Gson pretty printing (2-space indent, nulls omitted,
`=` written as `=`, key order `provider, argument, variant, value, originalValue, version`, no trailing newline):

```json
{
  "provider": "mojang",
  "argument": "Notch",
  "value": { "name": "textures", "value": "…=", "signature": "…" },
  "originalValue": { "name": "textures", "value": "…" },
  "version": 1
}
```

`variant` is `"CLASSIC"`/`"SLIM"` (Java enum names; either case is read). Missing `version` = 1; files from a
newer version, invalid JSON, or an unreadable file are logged and treated as absent (never a panic; the mod instead
returns an `empty` skin for them). Writes are atomic (temp file + fsync + rename). The in-memory cache is bounded
(2048) and is evicted on disconnect.

## Testing

```
cargo test -p mc-skins                                   # 123 unit tests, no network
cargo test -p mc-skins --test network -- --ignored       # live Mojang API (Notch)
```
