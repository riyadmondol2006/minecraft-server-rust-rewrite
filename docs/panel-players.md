# Panel: player management (view, teleport, heal, game mode, …)

User request: from the admin panel, see players and act on them — teleport, heal, change game
mode and other common admin actions. Works for **both** instance types:

- **mcrs** instances: structured JSON-RPC `mcrs:players/*` methods (below) — no console parsing.
- **Java** (official server) instances: the Management Protocol only covers list/kick/bans/ops/
  allowlist, so everything else is done with **standard vanilla console commands** and, for reading
  data, by parsing the console reply of `/data get entity <name>` (SNBT; parse with `mc-nbt`).
  Correlate replies robustly (unique per-request marker via a preceding `/say`-free method such as
  issuing the command and matching the `"<name> has the following entity data: "` line within a
  timeout). If parsing fails, show "unavailable" — never invent values.

## Views

1. **Online players table** (live via WebSocket, 1–2 s refresh): head avatar (from the textures
   property / skin service, fallback default), name, UUID, op level, game mode, dimension, x/y/z,
   health / max health, food & saturation, XP level, ping, session time. Search, sort, multi-select.
2. **Player detail drawer**: all of the above plus inventory (hotbar, main, armor, offhand) and
   ender chest rendered as item grids (item id, count, damage, enchantments/custom name from
   components — use the item registry in `mc-data` for names/ids), active effects with remaining
   time, spawn point, last death location, attributes (max health, speed), skin preview.
3. **Offline players** (from `playerdata/*.dat` via `mc-anvil` + `usercache.json`): last known
   position/dimension, game mode, inventory (read-only while the server is running; editing offline
   player NBT allowed only while the instance is stopped, with an automatic backup of the file).

## Actions (single or bulk), each audited, RBAC-gated (operator+), destructive ones confirmed

| Action | mcrs RPC | Java console command(s) |
|---|---|---|
| Teleport to coordinates (+ dimension, rotation) | `mcrs:players/teleport` | `execute in <dim> run tp <p> <x> <y> <z> [<yaw> <pitch>]` |
| Teleport to another player | `mcrs:players/teleport` | `tp <p> <target>` |
| Teleport to world spawn | `mcrs:players/teleport` | `execute in minecraft:overworld run tp <p> <spawnX> <spawnY> <spawnZ>` (spawn from `level.dat`/world data) |
| Heal (full health) | `mcrs:players/heal` | `effect give <p> minecraft:instant_health 1 10 true` (heals `max(4 << amplifier, 0)` per vanilla `HealOrHarmMobEffect`; amplifier ≥ 29 overflows to 0 and heals nothing — use 10 = 4096 HP) |
| Feed (food + saturation) | `mcrs:players/feed` | `effect give <p> minecraft:saturation 1 20 true` |
| Extinguish / clear effects | `mcrs:players/effects/clear` | `effect clear <p>` (+ optional `effect give <p> minecraft:fire_resistance 1 0 true`) |
| Give / clear effect | `mcrs:players/effects/give` | `effect give <p> <effect> <seconds> <amplifier> <hideParticles>` |
| Set game mode | `mcrs:players/gamemode` | `gamemode survival|creative|adventure|spectator <p>` |
| Give item | `mcrs:players/give` | `give <p> <item>[<components>] <count>` (item picker from registry) |
| Clear inventory / item | `mcrs:players/clear` | `clear <p> [<item>] [<maxCount>]` |
| Set / add XP | `mcrs:players/xp` | `xp set|add <p> <n> levels|points` |
| Set spawn point | `mcrs:players/spawnpoint` | `spawnpoint <p> <x> <y> <z>` |
| Kill | `mcrs:players/kill` | `kill <p>` |
| Private message | `mcrs:players/message` | `tell <p> <msg>` (shown as from "Server") |
| Kick (reason) | `minecraft:players/kick` | Management Protocol |
| Ban / IP ban / pardon | `minecraft:bans/*`, `minecraft:ip_bans/*` | Management Protocol |
| Op / deop (level) | `minecraft:operators/*` | Management Protocol |
| Allowlist add/remove | `minecraft:allowlist/*` | Management Protocol |
| Set skin / reset skin | `mcrs:skins/set`, `mcrs:skins/reset` | not available (labelled "mcrs only") |

Player names passed to console commands must be validated against the online player list
(`^[A-Za-z0-9_]{1,16}$`) and every argument validated/escaped — the panel must never allow
command injection (no newlines, no `§`, coordinates numeric, ids from registries).

## mcrs RPC (to be implemented in mc-server; JSON shapes)

- `mcrs:players/details {player?: name|uuid}` → `[{uuid, name, op_level, game_mode, dimension,
  pos:{x,y,z}, rot:{yaw,pitch}, health, max_health, food, saturation, xp_level, xp_progress,
  ping_ms, session_seconds, effects:[{id, amplifier, duration_ticks}], inventory:[{slot, id, count,
  components}], ender_chest:[...], spawn:{dimension,x,y,z}|null, last_death:{...}|null, skin:{url,
  model}|null}]`
- Actions: `mcrs:players/teleport {player, dimension?, x?, y?, z?, yaw?, pitch?, to_player?}`,
  `heal {player}`, `feed {player}`, `effects/give {player, effect, seconds, amplifier, particles}`,
  `effects/clear {player}`, `gamemode {player, mode}`, `give {player, item, count, components?}`,
  `clear {player, item?, max_count?}`, `xp {player, mode: set|add, amount, unit: levels|points}`,
  `spawnpoint {player, dimension, x, y, z}`, `kill {player}`, `message {player, text}`.
  Each returns `{ok: true}` or a JSON-RPC error with a human-readable message; all are executed on
  the tick thread with vanilla semantics (same effects as the equivalent vanilla command).
- Notification `mcrs:notification/players/updated` (throttled) for live tables.
