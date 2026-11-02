//! Schema of every 26.3 `server.properties` key.
//! vanilla: DedicatedServerProperties.<init> (keys, defaults, parsers), Settings.get*.
//! Values are validated more strictly than vanilla (vanilla silently falls back to the default on
//! a parse error; the panel reports the error instead so nothing is lost silently).

use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Bool,
    Int {
        min: i64,
        max: i64,
    },
    Long {
        min: i64,
        max: i64,
    },
    String {
        max_len: usize,
    },
    /// Free text where vanilla accepts both a numeric id and a name.
    Enum {
        values: &'static [&'static str],
        numeric_ids: bool,
    },
    /// JSON object (generator-settings).
    JsonObject,
    /// `management-server-secret`: `^[a-zA-Z0-9]{40}$`.
    Secret40,
    /// Optional 40 hex digits.
    Sha1,
    /// Comma separated list.
    CsvList,
    /// Resource location, e.g. `minecraft:normal`.
    PresetId,
    Password,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PropDef {
    pub key: &'static str,
    pub default: &'static str,
    pub kind: Kind,
    pub category: &'static str,
    pub description: &'static str,
    /// JSON-RPC method that changes it live (vanilla `MutableValue` + `serversettings/*/set`).
    pub rpc_set: Option<(&'static str, &'static str)>,
}

const I32: (i64, i64) = (i32::MIN as i64, i32::MAX as i64);

macro_rules! p {
    ($key:literal, $def:literal, $kind:expr, $cat:literal, $desc:literal) => {
        PropDef { key: $key, default: $def, kind: $kind, category: $cat, description: $desc, rpc_set: None }
    };
    ($key:literal, $def:literal, $kind:expr, $cat:literal, $desc:literal, $m:literal, $param:literal) => {
        PropDef { key: $key, default: $def, kind: $kind, category: $cat, description: $desc, rpc_set: Some(($m, $param)) }
    };
}

const fn int(min: i64, max: i64) -> Kind {
    Kind::Int { min, max }
}
const fn s(max_len: usize) -> Kind {
    Kind::String { max_len }
}

pub const DIFFICULTIES: &[&str] = &["peaceful", "easy", "normal", "hard"];
pub const GAMEMODES: &[&str] = &["survival", "creative", "adventure", "spectator"];
pub const LEVEL_TYPES: &[&str] = &[
    "minecraft:normal",
    "minecraft:flat",
    "minecraft:large_biomes",
    "minecraft:amplified",
    "minecraft:single_biome_surface",
    "minecraft:debug_all_block_states",
];

pub static PROPERTIES: &[PropDef] = &[
    p!(
        "accepts-transfers",
        "false",
        Kind::Bool,
        "network",
        "Accept players transferred from other servers (Transfer packet).",
        "minecraft:serversettings/accept_transfers/set",
        "accept"
    ),
    p!(
        "allow-flight",
        "false",
        Kind::Bool,
        "gameplay",
        "Allow flight in survival via mods/clients; otherwise flying players are kicked.",
        "minecraft:serversettings/allow_flight/set",
        "allow"
    ),
    p!("broadcast-console-to-ops", "true", Kind::Bool, "admin", "Send console command output to online operators."),
    p!("broadcast-rcon-to-ops", "true", Kind::Bool, "admin", "Send RCON command output to online operators."),
    p!("bug-report-link", "", s(2048), "admin", "URL shown in the client's disconnect/bug-report screen."),
    p!("chat-spam-threshold-seconds", "10", int(I32.0, I32.1), "network", "Chat spam kick threshold window, in seconds."),
    p!("command-spam-threshold-seconds", "10", int(I32.0, I32.1), "network", "Command spam kick threshold window, in seconds."),
    p!(
        "difficulty",
        "easy",
        Kind::Enum { values: DIFFICULTIES, numeric_ids: true },
        "gameplay",
        "World difficulty (name or id 0-3).",
        "minecraft:serversettings/difficulty/set",
        "difficulty"
    ),
    p!("enable-code-of-conduct", "false", Kind::Bool, "admin", "Show the code of conduct from codeofconduct/ to joining players."),
    p!("enable-jmx-monitoring", "false", Kind::Bool, "admin", "Expose tick-time MBeans over JMX (Java only)."),
    p!("enable-query", "false", Kind::Bool, "network", "Enable the GameSpy4 UDP query protocol."),
    p!("enable-rcon", "false", Kind::Bool, "network", "Enable the RCON remote console."),
    p!(
        "enable-status",
        "true",
        Kind::Bool,
        "network",
        "Reply to server-list status pings.",
        "minecraft:serversettings/status_replies/set",
        "enable"
    ),
    p!("enforce-secure-profile", "true", Kind::Bool, "network", "Require Mojang-signed chat keys."),
    p!(
        "enforce-whitelist",
        "false",
        Kind::Bool,
        "players",
        "Kick players not on the allowlist when it is reloaded.",
        "minecraft:serversettings/enforce_allowlist/set",
        "enforce"
    ),
    p!(
        "entity-broadcast-range-percentage",
        "100",
        int(10, 1000),
        "performance",
        "Entity tracking range in percent (vanilla clamps to 10-1000).",
        "minecraft:serversettings/entity_broadcast_range/set",
        "percentage_points"
    ),
    p!(
        "force-gamemode",
        "false",
        Kind::Bool,
        "gameplay",
        "Force players into the default game mode on join.",
        "minecraft:serversettings/force_game_mode/set",
        "force"
    ),
    p!("function-permission-level", "2", int(0, 4), "admin", "Permission level of functions (0-4)."),
    p!(
        "gamemode",
        "survival",
        Kind::Enum { values: GAMEMODES, numeric_ids: true },
        "gameplay",
        "Default game mode (name or id 0-3).",
        "minecraft:serversettings/game_mode/set",
        "mode"
    ),
    p!("generate-structures", "true", Kind::Bool, "world", "Generate structures in new chunks (only used when the world is created)."),
    p!(
        "generator-settings",
        "{}",
        Kind::JsonObject,
        "world",
        "JSON generator options for the level type, e.g. flat layers (only used at world creation)."
    ),
    p!("hardcore", "false", Kind::Bool, "gameplay", "Hardcore mode: hard difficulty, spectator on death."),
    p!(
        "hide-online-players",
        "false",
        Kind::Bool,
        "network",
        "Hide the player sample in status replies.",
        "minecraft:serversettings/hide_online_players/set",
        "hide"
    ),
    p!("initial-disabled-packs", "", Kind::CsvList, "world", "Data packs disabled when a world is created."),
    p!("initial-enabled-packs", "vanilla", Kind::CsvList, "world", "Data packs enabled when a world is created."),
    p!("level-name", "world", s(255), "world", "World folder name (the active world)."),
    p!("level-seed", "", s(32767), "world", "World seed: a 64-bit number, or text (hashed with String.hashCode). Empty = random."),
    p!("level-type", "minecraft:normal", Kind::PresetId, "world", "World preset (only used at world creation)."),
    p!("log-ips", "true", Kind::Bool, "admin", "Log player IP addresses."),
    p!(
        "management-server-allowed-origins",
        "",
        Kind::CsvList,
        "management",
        "Origins allowed to authenticate via the Sec-WebSocket-Protocol header."
    ),
    p!(
        "management-server-enabled",
        "false",
        Kind::Bool,
        "management",
        "Enable the JSON-RPC management server (the panel enables it on localhost)."
    ),
    p!("management-server-host", "localhost", s(255), "management", "Bind address of the management server."),
    p!("management-server-port", "0", int(0, 65535), "management", "Port of the management server (0 = random)."),
    p!(
        "management-server-secret",
        "",
        Kind::Secret40,
        "management",
        "Bearer secret, exactly 40 letters/digits (vanilla generates one if missing)."
    ),
    p!("management-server-tls-enabled", "true", Kind::Bool, "management", "Use TLS for the management server (requires a keystore)."),
    p!("management-server-tls-keystore", "", s(4096), "management", "PKCS12 keystore path for management TLS."),
    p!("management-server-tls-keystore-password", "", Kind::Password, "management", "Keystore password."),
    p!(
        "max-chained-neighbor-updates",
        "1000000",
        int(I32.0, I32.1),
        "performance",
        "Limit of consecutive neighbor updates before skipping (negative = no limit)."
    ),
    p!("max-players", "20", int(0, I32.1), "players", "Maximum number of players.", "minecraft:serversettings/max_players/set", "max"),
    p!(
        "max-tick-time",
        "60000",
        Kind::Long { min: i64::MIN, max: i64::MAX },
        "performance",
        "Watchdog: ms a single tick may take before the server is killed (-1 disables)."
    ),
    p!("max-world-size", "29999984", int(1, 29999984), "world", "World border maximum radius (vanilla clamps to 1-29999984)."),
    p!(
        "motd",
        "A Minecraft Server",
        s(59 * 4),
        "network",
        "Message shown in the server list.",
        "minecraft:serversettings/motd/set",
        "message"
    ),
    p!(
        "network-compression-threshold",
        "256",
        int(-1, I32.1),
        "network",
        "Packet size (bytes) above which packets are compressed (-1 disables)."
    ),
    p!("online-mode", "true", Kind::Bool, "network", "Authenticate players with Mojang. Offline mode is insecure on public servers."),
    p!(
        "op-permission-level",
        "4",
        int(0, 4),
        "admin",
        "Default permission level for /op (0-4).",
        "minecraft:serversettings/operator_user_permission_level/set",
        "level"
    ),
    p!(
        "pause-when-empty-seconds",
        "60",
        int(I32.0, I32.1),
        "performance",
        "Pause ticking after the server is empty for this long (<=0 disables).",
        "minecraft:serversettings/pause_when_empty_seconds/set",
        "seconds"
    ),
    p!(
        "player-idle-timeout",
        "0",
        int(I32.0, I32.1),
        "players",
        "Kick idle players after N minutes (0 disables).",
        "minecraft:serversettings/player_idle_timeout/set",
        "seconds"
    ),
    p!("prevent-proxy-connections", "false", Kind::Bool, "network", "Kick players whose auth IP differs from the connection IP."),
    p!("query.port", "25565", int(1, 65535), "network", "UDP port for the query protocol."),
    p!("rate-limit", "0", int(0, I32.1), "network", "Max packets per second before kicking (0 disables)."),
    p!("rcon.password", "", Kind::Password, "network", "RCON password."),
    p!("rcon.port", "25575", int(1, 65535), "network", "RCON TCP port."),
    p!(
        "region-file-compression",
        "deflate",
        Kind::Enum { values: &["deflate", "lz4", "none"], numeric_ids: false },
        "performance",
        "Compression for newly written chunks."
    ),
    p!("require-resource-pack", "false", Kind::Bool, "resource-pack", "Kick players who decline the resource pack."),
    p!("resource-pack", "", s(4096), "resource-pack", "Resource pack download URL."),
    p!("resource-pack-id", "", s(36), "resource-pack", "Resource pack UUID (optional)."),
    p!("resource-pack-prompt", "", s(32767), "resource-pack", "JSON text component shown in the pack prompt."),
    p!("resource-pack-sha1", "", Kind::Sha1, "resource-pack", "SHA-1 of the resource pack (40 hex digits)."),
    p!("server-ip", "", s(255), "network", "Bind address for the game port (empty = all interfaces)."),
    p!("server-port", "25565", int(1, 65535), "network", "TCP port for players."),
    p!(
        "simulation-distance",
        "10",
        int(2, 32),
        "performance",
        "Chunk radius that is simulated (entities, random ticks). Vanilla 2-32; mcrs up to limits.view-distance-cap (max 64). Not limited by the client.",
        "minecraft:serversettings/simulation_distance/set",
        "distance"
    ),
    p!(
        "spawn-protection",
        "16",
        int(0, I32.1),
        "gameplay",
        "Radius around spawn non-ops cannot edit (0 disables).",
        "minecraft:serversettings/spawn_protection_radius/set",
        "radius"
    ),
    p!(
        "status-heartbeat-interval",
        "0",
        int(0, I32.1),
        "management",
        "Seconds between server/status notifications (0 disables).",
        "minecraft:serversettings/status_heartbeat_interval/set",
        "seconds"
    ),
    p!("sync-chunk-writes", "true", Kind::Bool, "performance", "Write region files synchronously (safer, slower)."),
    p!("text-filtering-config", "", s(32767), "admin", "Text filtering service configuration (JSON)."),
    p!("text-filtering-version", "0", int(0, I32.1), "admin", "Text filtering config version."),
    p!("use-native-transport", "true", Kind::Bool, "network", "Use epoll on Linux (Java only)."),
    p!(
        "view-distance",
        "10",
        int(2, 32),
        "performance",
        "Chunk radius sent to clients. Vanilla accepts 2-32; mcrs accepts up to limits.view-distance-cap in mcrs.toml (max 64). The official client's render-distance slider stops at 32, so values above 32 only matter for modified clients.",
        "minecraft:serversettings/view_distance/set",
        "distance"
    ),
    p!(
        "white-list",
        "true",
        Kind::Bool,
        "players",
        "Only allowlisted players may join (26.3 default: true).",
        "minecraft:serversettings/use_allowlist/set",
        "use"
    ),
];

/// When a changed value takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Applied to a running server through a `serversettings/*/set` method.
    Live,
    /// Read at startup only.
    Restart,
    /// Only used when a new world is created; an existing world keeps its own settings.
    NewWorld,
}

/// vanilla reads these only while creating a world (WorldOptions / WorldDimensions / DataPackConfig).
const NEW_WORLD_KEYS: &[&str] = &[
    "generate-structures",
    "generator-settings",
    "level-seed",
    "level-type",
    "hardcore",
    "initial-enabled-packs",
    "initial-disabled-packs",
];

pub fn effect(def: &PropDef) -> Effect {
    if def.rpc_set.is_some() {
        Effect::Live
    } else if NEW_WORLD_KEYS.contains(&def.key) {
        Effect::NewWorld
    } else {
        Effect::Restart
    }
}

/// Keys the mcrs server reads but does not act on (checked against crates/mc-server: no code path
/// uses them). The vanilla server honours all of them.
pub fn mcrs_note(key: &str) -> Option<&'static str> {
    Some(match key {
        "enable-query" | "query.port" => "mcrs does not implement the GameSpy4 query protocol; the setting is stored but has no effect.",
        "enable-rcon" | "rcon.port" | "rcon.password" | "broadcast-rcon-to-ops" => {
            "mcrs does not implement RCON; the setting is stored but has no effect."
        }
        "broadcast-console-to-ops" => "mcrs does not send console command output to operators; the setting has no effect.",
        "enable-jmx-monitoring" => "JMX is Java-only; no effect on mcrs.",
        "use-native-transport" => "mcrs uses its own async networking (tokio); no effect.",
        "max-tick-time" => "mcrs has no tick watchdog; the setting has no effect.",
        "function-permission-level" => "mcrs does not read this key; functions run with vanilla's default level.",
        "text-filtering-config" | "text-filtering-version" => "Text filtering is not implemented in mcrs.",
        "initial-enabled-packs" | "initial-disabled-packs" => "mcrs does not read these when creating a world.",
        "management-server-tls-enabled" => {
            "mcrs cannot serve the management protocol over TLS (needs a Java keystore); keep this false or the management server does not start."
        }
        "management-server-tls-keystore" | "management-server-tls-keystore-password" => "mcrs has no Java keystore support; no effect.",
        _ => return None,
    })
}

pub fn find(key: &str) -> Option<&'static PropDef> {
    PROPERTIES.iter().find(|p| p.key == key)
}

fn parse_java_int(v: &str) -> Option<i64> {
    // Integer.parseInt: optional sign, ASCII digits only, no whitespace.
    let digits = v.strip_prefix(['-', '+']).unwrap_or(v);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse::<i64>().ok()
}

/// Validate a value for a key. `max_view_distance` lets mcrs instances exceed vanilla's 32.
pub fn validate(key: &str, value: &str, max_view_distance: i64) -> Result<(), String> {
    let Some(def) = find(key) else {
        // Unknown keys are preserved; vanilla ignores them.
        if value.len() > 32767 {
            return Err("value too long".into());
        }
        return Ok(());
    };
    match def.kind {
        Kind::Bool => {
            // Boolean.valueOf accepts anything (non-"true" = false); be strict to avoid surprises.
            if !value.eq_ignore_ascii_case("true") && !value.eq_ignore_ascii_case("false") {
                return Err("must be true or false".into());
            }
        }
        Kind::Int { min, mut max } => {
            if key == "view-distance" || key == "simulation-distance" {
                max = max.max(max_view_distance);
            }
            let n = parse_java_int(value).ok_or("must be an integer")?;
            if n < i32::MIN as i64 || n > i32::MAX as i64 {
                return Err("out of 32-bit integer range".into());
            }
            if n < min || n > max {
                return Err(format!("must be between {min} and {max}"));
            }
        }
        Kind::Long { .. } => {
            let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || value.parse::<i64>().is_err() {
                return Err("must be a 64-bit integer".into());
            }
        }
        Kind::String { max_len } => {
            if value.chars().count() > max_len {
                return Err(format!("at most {max_len} characters"));
            }
            if key == "level-name" {
                validate_level_name(value)?;
            }
            // vanilla: UUID.fromString failure drops the whole resource pack with a warning.
            if key == "resource-pack-id" && !value.is_empty() && uuid::Uuid::parse_str(value).is_err() {
                return Err("must be empty or a UUID like 123e4567-e89b-12d3-a456-426614174000".into());
            }
            // vanilla: StrictJsonParser; an unparsable prompt is silently ignored.
            if key == "resource-pack-prompt" && !value.is_empty() && serde_json::from_str::<serde_json::Value>(value).is_err() {
                return Err("must be empty or a JSON text component, e.g. {\"text\":\"Hello\"}".into());
            }
        }
        Kind::Password => {
            if value.len() > 1024 {
                return Err("too long".into());
            }
        }
        Kind::Enum { values, numeric_ids } => {
            let ok =
                values.contains(&value) || (numeric_ids && parse_java_int(value).is_some_and(|n| n >= 0 && (n as usize) < values.len()));
            if !ok {
                return Err(format!("must be one of: {}", values.join(", ")));
            }
        }
        Kind::JsonObject => {
            if !value.is_empty() {
                match serde_json::from_str::<serde_json::Value>(value) {
                    Ok(serde_json::Value::Object(_)) => {}
                    Ok(_) => return Err("must be a JSON object".into()),
                    Err(e) => return Err(format!("invalid JSON: {e}")),
                }
            }
        }
        Kind::Secret40 => {
            if !(value.len() == 40 && value.bytes().all(|b| b.is_ascii_alphanumeric())) {
                return Err("must be exactly 40 letters or digits".into());
            }
        }
        Kind::Sha1 => {
            if !value.is_empty() && !(value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err("must be empty or 40 hex digits".into());
            }
        }
        Kind::CsvList => {
            if value.len() > 32767 {
                return Err("too long".into());
            }
        }
        Kind::PresetId => {
            let v = value.to_ascii_lowercase();
            let legacy = v == "default" || v == "largebiomes";
            let valid_id = v.split_once(':').map_or(is_id_path(&v), |(ns, p)| is_id_ns(ns) && is_id_path(p));
            if !legacy && !valid_id {
                return Err("must be a resource location like minecraft:normal".into());
            }
        }
    }
    Ok(())
}

fn is_id_ns(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'))
}
fn is_id_path(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'))
}

/// A level-name must be a single, safe directory name inside the instance.
pub fn validate_level_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." {
        return Err("invalid world name".into());
    }
    if name.contains(['/', '\\', '\0']) || name.starts_with('.') {
        return Err("world name must be a plain folder name (no slashes, not hidden)".into());
    }
    if name.len() > 255 {
        return Err("world name too long".into());
    }
    Ok(())
}

/// Generate a vanilla-compatible management secret (`SecurityConfig.generateSecretKey`).
pub fn generate_secret() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rngs::OsRng;
    (0..40).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_matches_vanilla_generated_file() {
        // Keys the vanilla 26.3 server writes into a fresh server.properties (sorted).
        let vanilla = "accepts-transfers allow-flight broadcast-console-to-ops broadcast-rcon-to-ops bug-report-link chat-spam-threshold-seconds command-spam-threshold-seconds difficulty enable-code-of-conduct enable-jmx-monitoring enable-query enable-rcon enable-status enforce-secure-profile enforce-whitelist entity-broadcast-range-percentage force-gamemode function-permission-level gamemode generate-structures generator-settings hardcore hide-online-players initial-disabled-packs initial-enabled-packs level-name level-seed level-type log-ips management-server-allowed-origins management-server-enabled management-server-host management-server-port management-server-secret management-server-tls-enabled management-server-tls-keystore management-server-tls-keystore-password max-chained-neighbor-updates max-players max-tick-time max-world-size motd network-compression-threshold online-mode op-permission-level pause-when-empty-seconds player-idle-timeout prevent-proxy-connections query.port rate-limit rcon.password rcon.port region-file-compression require-resource-pack resource-pack resource-pack-id resource-pack-prompt resource-pack-sha1 server-ip server-port simulation-distance spawn-protection status-heartbeat-interval sync-chunk-writes text-filtering-config text-filtering-version use-native-transport view-distance white-list";
        let ours: Vec<&str> = PROPERTIES.iter().map(|p| p.key).collect();
        assert_eq!(ours, vanilla.split(' ').collect::<Vec<_>>());
        for p in PROPERTIES {
            if !matches!(p.kind, Kind::Secret40) {
                assert!(validate(p.key, p.default, 32).is_ok(), "default of {} must validate", p.key);
            }
        }
    }

    #[test]
    fn validation() {
        assert!(validate("difficulty", "2", 32).is_ok());
        assert!(validate("difficulty", "4", 32).is_err());
        assert!(validate("difficulty", "Hard", 32).is_err());
        assert!(validate("view-distance", "40", 32).is_err());
        assert!(validate("view-distance", "40", 64).is_ok());
        assert!(validate("server-port", " 25565", 32).is_err());
        assert!(validate("server-port", "+25565", 32).is_ok());
        assert!(validate("generator-settings", "[1]", 32).is_err());
        assert!(validate("management-server-secret", &generate_secret(), 32).is_ok());
        assert!(validate("level-name", "../x", 32).is_err());
        assert!(validate("level-type", "minecraft:flat", 32).is_ok());
        assert!(validate("level-type", "DEFAULT", 32).is_ok());
        assert!(validate("level-type", "bad id!", 32).is_err());
        assert!(validate("max-tick-time", "-1", 32).is_ok());
        assert!(validate("resource-pack-id", "123e4567-e89b-12d3-a456-426614174000", 32).is_ok());
        assert!(validate("resource-pack-id", "nope", 32).is_err());
        assert!(validate("resource-pack-prompt", "{\"text\":\"hi\"}", 32).is_ok());
        assert!(validate("resource-pack-prompt", "{oops", 32).is_err());
        assert_eq!(effect(find("motd").unwrap()), Effect::Live);
        assert_eq!(effect(find("level-seed").unwrap()), Effect::NewWorld);
        assert_eq!(effect(find("server-port").unwrap()), Effect::Restart);
        assert!(mcrs_note("enable-rcon").is_some() && mcrs_note("motd").is_none());
    }
}
