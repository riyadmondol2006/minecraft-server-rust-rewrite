//! `server.properties` (vanilla `DedicatedServerProperties` + `Settings`).
//!
//! Every 26.3 key is read with its vanilla default; unknown keys are preserved. The file is
//! written back like `java.util.Properties.store`: a comment header, then `key=value` lines
//! sorted by key with Java's escaping.

use std::collections::BTreeMap;
use std::path::Path;

/// vanilla: SharedConstants.DEFAULT_MINECRAFT_PORT
pub const DEFAULT_PORT: u16 = 25565;
/// vanilla: MinecraftServer.ABSOLUTE_MAX_WORLD_SIZE
pub const ABSOLUTE_MAX_WORLD_SIZE: i32 = 29_999_984;

#[derive(Clone, Debug)]
pub struct ServerProperties {
    /// Raw key/values (including unknown keys), kept for write-back.
    pub raw: BTreeMap<String, String>,
    pub online_mode: bool,
    pub prevent_proxy_connections: bool,
    pub server_ip: String,
    pub allow_flight: bool,
    pub motd: String,
    pub enable_code_of_conduct: bool,
    pub bug_report_link: String,
    pub force_gamemode: bool,
    pub enforce_whitelist: bool,
    pub difficulty: Difficulty,
    pub gamemode: GameMode,
    pub level_name: String,
    pub server_port: u16,
    pub management_server_enabled: bool,
    pub management_server_host: String,
    pub management_server_port: u16,
    pub management_server_secret: String,
    pub management_server_tls_enabled: bool,
    pub management_server_tls_keystore: String,
    pub management_server_tls_keystore_password: String,
    pub management_server_allowed_origins: String,
    pub enable_query: bool,
    pub query_port: u16,
    pub enable_rcon: bool,
    pub rcon_port: u16,
    pub rcon_password: String,
    pub hardcore: bool,
    pub use_native_transport: bool,
    pub spawn_protection: i32,
    pub op_permission_level: i32,
    pub function_permission_level: i32,
    pub max_tick_time: i64,
    pub max_chained_neighbor_updates: i32,
    pub rate_limit: i32,
    pub command_spam_threshold_seconds: i32,
    pub chat_spam_threshold_seconds: i32,
    pub view_distance: i32,
    pub simulation_distance: i32,
    pub max_players: i32,
    pub network_compression_threshold: i32,
    pub broadcast_rcon_to_ops: bool,
    pub broadcast_console_to_ops: bool,
    pub max_world_size: i32,
    pub sync_chunk_writes: bool,
    pub region_file_compression: String,
    pub enable_jmx_monitoring: bool,
    pub enable_status: bool,
    pub hide_online_players: bool,
    pub entity_broadcast_range_percentage: i32,
    pub text_filtering_config: String,
    pub text_filtering_version: i32,
    pub player_idle_timeout: i32,
    pub status_heartbeat_interval: i32,
    pub white_list: bool,
    pub enforce_secure_profile: bool,
    pub log_ips: bool,
    pub pause_when_empty_seconds: i32,
    pub accepts_transfers: bool,
    pub level_seed: String,
    pub generate_structures: bool,
    pub generator_settings: String,
    pub level_type: String,
    pub resource_pack_id: String,
    pub resource_pack: String,
    pub resource_pack_sha1: String,
    pub require_resource_pack: bool,
    pub resource_pack_prompt: String,
    pub initial_enabled_packs: String,
    pub initial_disabled_packs: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difficulty {
    Peaceful = 0,
    Easy = 1,
    Normal = 2,
    Hard = 3,
}

impl Difficulty {
    pub fn name(self) -> &'static str {
        ["peaceful", "easy", "normal", "hard"][self as usize]
    }
    pub fn from_id(id: i32) -> Option<Self> {
        Some(match id {
            0 => Difficulty::Peaceful,
            1 => Difficulty::Easy,
            2 => Difficulty::Normal,
            3 => Difficulty::Hard,
            _ => return None,
        })
    }
    /// vanilla: dispatchNumberOrString(Difficulty::byId, Difficulty::byName)
    pub fn parse(s: &str) -> Option<Self> {
        if let Ok(n) = s.trim().parse::<i32>() {
            // Difficulty.byId uses ByIdMap WRAP
            return Difficulty::from_id(n.rem_euclid(4));
        }
        ["peaceful", "easy", "normal", "hard"].iter().position(|n| *n == s).and_then(|i| Difficulty::from_id(i as i32))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

impl GameMode {
    pub fn name(self) -> &'static str {
        ["survival", "creative", "adventure", "spectator"][self as usize]
    }
    pub fn id(self) -> u8 {
        self as u8
    }
    pub fn from_id(id: i32) -> Option<Self> {
        Some(match id {
            0 => GameMode::Survival,
            1 => GameMode::Creative,
            2 => GameMode::Adventure,
            3 => GameMode::Spectator,
            _ => return None,
        })
    }
    pub fn parse(s: &str) -> Option<Self> {
        if let Ok(n) = s.trim().parse::<i32>() {
            // GameType.byId falls back to the default (survival) for unknown ids
            return Some(GameMode::from_id(n).unwrap_or(GameMode::Survival));
        }
        ["survival", "creative", "adventure", "spectator"].iter().position(|n| *n == s).and_then(|i| GameMode::from_id(i as i32))
    }
}

/// vanilla: SecurityConfig.generateSecretKey — 40 random alphanumeric characters.
pub fn generate_secret() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..40).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

struct Getter<'a> {
    raw: &'a mut BTreeMap<String, String>,
}

impl Getter<'_> {
    /// vanilla Settings.get: read, fall back to default, and store the serialized value back.
    fn string(&mut self, key: &str, default: &str) -> String {
        let v = self.raw.get(key).cloned().unwrap_or_else(|| default.to_owned());
        self.raw.insert(key.to_owned(), v.clone());
        v
    }
    fn parsed<T: std::str::FromStr + ToString + Copy>(&mut self, key: &str, default: T) -> T {
        let v = self.raw.get(key).and_then(|s| s.trim().parse::<T>().ok()).unwrap_or(default);
        self.raw.insert(key.to_owned(), v.to_string());
        v
    }
    /// Java `Boolean.parseBoolean`: true iff equalsIgnoreCase("true"); missing → default.
    fn boolean(&mut self, key: &str, default: bool) -> bool {
        let v = match self.raw.get(key) {
            Some(s) => s.trim().eq_ignore_ascii_case("true"),
            None => default,
        };
        self.raw.insert(key.to_owned(), v.to_string());
        v
    }
}

impl ServerProperties {
    pub fn from_map(mut raw: BTreeMap<String, String>) -> Self {
        let mut g = Getter { raw: &mut raw };
        let online_mode = g.boolean("online-mode", true);
        let prevent_proxy_connections = g.boolean("prevent-proxy-connections", false);
        let server_ip = g.string("server-ip", "");
        let allow_flight = g.boolean("allow-flight", false);
        let motd = g.string("motd", "A Minecraft Server");
        let enable_code_of_conduct = g.boolean("enable-code-of-conduct", false);
        let bug_report_link = g.string("bug-report-link", "");
        let force_gamemode = g.boolean("force-gamemode", false);
        let enforce_whitelist = g.boolean("enforce-whitelist", false);
        let difficulty_s = g.string("difficulty", "easy");
        let difficulty = Difficulty::parse(&difficulty_s).unwrap_or(Difficulty::Easy);
        g.raw.insert("difficulty".into(), difficulty.name().into());
        let gamemode_s = g.string("gamemode", "survival");
        let gamemode = GameMode::parse(&gamemode_s).unwrap_or(GameMode::Survival);
        g.raw.insert("gamemode".into(), gamemode.name().into());
        let level_name = g.string("level-name", "world");
        let server_port = g.parsed("server-port", DEFAULT_PORT);
        let management_server_enabled = g.boolean("management-server-enabled", false);
        let management_server_host = g.string("management-server-host", "localhost");
        let management_server_port = g.parsed("management-server-port", 0u16);
        let secret_default = generate_secret();
        let management_server_secret = g.string("management-server-secret", &secret_default);
        let management_server_tls_enabled = g.boolean("management-server-tls-enabled", true);
        let management_server_tls_keystore = g.string("management-server-tls-keystore", "");
        let management_server_tls_keystore_password = g.string("management-server-tls-keystore-password", "");
        let management_server_allowed_origins = g.string("management-server-allowed-origins", "");
        let enable_query = g.boolean("enable-query", false);
        let query_port = g.parsed("query.port", DEFAULT_PORT);
        let enable_rcon = g.boolean("enable-rcon", false);
        let rcon_port = g.parsed("rcon.port", 25575u16);
        let rcon_password = g.string("rcon.password", "");
        let hardcore = g.boolean("hardcore", false);
        let use_native_transport = g.boolean("use-native-transport", true);
        let spawn_protection = g.parsed("spawn-protection", 16i32);
        let op_permission_level = permission(&mut g, "op-permission-level", 4);
        let function_permission_level = permission(&mut g, "function-permission-level", 2);
        let max_tick_time = g.parsed("max-tick-time", 60_000i64);
        let max_chained_neighbor_updates = g.parsed("max-chained-neighbor-updates", 1_000_000i32);
        let rate_limit = g.parsed("rate-limit", 0i32);
        let command_spam_threshold_seconds = g.parsed("command-spam-threshold-seconds", 10i32);
        let chat_spam_threshold_seconds = g.parsed("chat-spam-threshold-seconds", 10i32);
        let view_distance = g.parsed("view-distance", 10i32);
        let simulation_distance = g.parsed("simulation-distance", 10i32);
        let max_players = g.parsed("max-players", 20i32);
        let network_compression_threshold = g.parsed("network-compression-threshold", 256i32);
        let broadcast_rcon_to_ops = g.boolean("broadcast-rcon-to-ops", true);
        let broadcast_console_to_ops = g.boolean("broadcast-console-to-ops", true);
        let mws = g.parsed("max-world-size", ABSOLUTE_MAX_WORLD_SIZE).clamp(1, ABSOLUTE_MAX_WORLD_SIZE);
        g.raw.insert("max-world-size".into(), mws.to_string());
        let sync_chunk_writes = g.boolean("sync-chunk-writes", true);
        let region_file_compression = g.string("region-file-compression", "deflate");
        let enable_jmx_monitoring = g.boolean("enable-jmx-monitoring", false);
        let enable_status = g.boolean("enable-status", true);
        let hide_online_players = g.boolean("hide-online-players", false);
        let ebrp = g.parsed("entity-broadcast-range-percentage", 100i32).clamp(10, 1000);
        g.raw.insert("entity-broadcast-range-percentage".into(), ebrp.to_string());
        let text_filtering_config = g.string("text-filtering-config", "");
        let text_filtering_version = g.parsed("text-filtering-version", 0i32);
        let player_idle_timeout = g.parsed("player-idle-timeout", 0i32);
        let status_heartbeat_interval = g.parsed("status-heartbeat-interval", 0i32);
        let white_list = g.boolean("white-list", true);
        let enforce_secure_profile = g.boolean("enforce-secure-profile", true);
        let log_ips = g.boolean("log-ips", true);
        let pause_when_empty_seconds = g.parsed("pause-when-empty-seconds", 60i32);
        let accepts_transfers = g.boolean("accepts-transfers", false);
        let level_seed = g.string("level-seed", "");
        let generate_structures = g.boolean("generate-structures", true);
        let generator_settings = g.string("generator-settings", "{}");
        let level_type = g.string("level-type", "minecraft:normal").to_lowercase();
        g.raw.insert("level-type".into(), level_type.clone());
        let resource_pack_id = g.string("resource-pack-id", "");
        let resource_pack = g.string("resource-pack", "");
        let resource_pack_sha1 = g.string("resource-pack-sha1", "");
        let require_resource_pack = g.boolean("require-resource-pack", false);
        let resource_pack_prompt = g.string("resource-pack-prompt", "");
        let initial_enabled_packs = g.string("initial-enabled-packs", "vanilla");
        let initial_disabled_packs = g.string("initial-disabled-packs", "");
        ServerProperties {
            raw,
            online_mode,
            prevent_proxy_connections,
            server_ip,
            allow_flight,
            motd,
            enable_code_of_conduct,
            bug_report_link,
            force_gamemode,
            enforce_whitelist,
            difficulty,
            gamemode,
            level_name,
            server_port,
            management_server_enabled,
            management_server_host,
            management_server_port,
            management_server_secret,
            management_server_tls_enabled,
            management_server_tls_keystore,
            management_server_tls_keystore_password,
            management_server_allowed_origins,
            enable_query,
            query_port,
            enable_rcon,
            rcon_port,
            rcon_password,
            hardcore,
            use_native_transport,
            spawn_protection,
            op_permission_level,
            function_permission_level,
            max_tick_time,
            max_chained_neighbor_updates,
            rate_limit,
            command_spam_threshold_seconds,
            chat_spam_threshold_seconds,
            view_distance,
            simulation_distance,
            max_players,
            network_compression_threshold,
            broadcast_rcon_to_ops,
            broadcast_console_to_ops,
            max_world_size: mws,
            sync_chunk_writes,
            region_file_compression,
            enable_jmx_monitoring,
            enable_status,
            hide_online_players,
            entity_broadcast_range_percentage: ebrp,
            text_filtering_config,
            text_filtering_version,
            player_idle_timeout,
            status_heartbeat_interval,
            white_list,
            enforce_secure_profile,
            log_ips,
            pause_when_empty_seconds,
            accepts_transfers,
            level_seed,
            generate_structures,
            generator_settings,
            level_type,
            resource_pack_id,
            resource_pack,
            resource_pack_sha1,
            require_resource_pack,
            resource_pack_prompt,
            initial_enabled_packs,
            initial_disabled_packs,
        }
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        let map = match std::fs::read_to_string(path) {
            Ok(s) => parse_properties(&s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Self::from_map(map))
    }

    /// Update one key in both the typed view and the raw map (mutable settings).
    pub fn set(&mut self, key: &str, value: &str) {
        let mut raw = self.raw.clone();
        raw.insert(key.to_owned(), value.to_owned());
        *self = Self::from_map(raw);
    }

    pub fn store(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, write_properties(&self.raw, "Minecraft server properties"))
    }

    /// vanilla: DedicatedServer: `effectiveCompressionThreshold`; -1 disables compression.
    pub fn compression_threshold(&self) -> i32 {
        self.network_compression_threshold
    }
}

/// vanilla: deserializePermission — level number 0..=4 (anything else falls back to default).
fn permission(g: &mut Getter<'_>, key: &str, default: i32) -> i32 {
    let v = g.raw.get(key).and_then(|s| s.trim().parse::<i32>().ok()).filter(|v| (0..=4).contains(v)).unwrap_or(default);
    g.raw.insert(key.to_owned(), v.to_string());
    v
}

/// Parse Java `.properties` (comments, `=`/`:`/space separators, escapes, line continuations).
pub fn parse_properties(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut logical = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if logical.is_empty() && (trimmed.starts_with('#') || trimmed.starts_with('!') || trimmed.is_empty()) {
            continue;
        }
        // A line ending in an odd number of backslashes continues on the next line.
        let trailing = trimmed.chars().rev().take_while(|c| *c == '\\').count();
        if trailing % 2 == 1 {
            logical.push_str(&trimmed[..trimmed.len() - 1]);
            if lines.peek().is_some() {
                continue;
            }
        } else {
            logical.push_str(trimmed);
        }
        let (k, v) = split_kv(&logical);
        out.insert(unescape(&k), unescape(&v));
        logical.clear();
    }
    out
}

fn split_kv(s: &str) -> (String, String) {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut key = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            key.push(c);
            key.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '=' || c == ':' || c.is_whitespace() {
            break;
        }
        key.push(c);
        i += 1;
    }
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    if i < chars.len() && (chars[i] == '=' || chars[i] == ':') {
        i += 1;
    }
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    (key, chars[i..].iter().collect())
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = (0..4).filter_map(|_| it.next()).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Java `Properties.saveConvert` for a `Writer` (no unicode escaping).
fn escape(s: &str, is_key: bool) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        match c {
            ' ' if i == 0 || is_key => out.push_str("\\ "),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            '=' | ':' | '#' | '!' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

pub fn write_properties(map: &BTreeMap<String, String>, comment: &str) -> String {
    let mut s = String::new();
    s.push('#');
    s.push_str(comment);
    s.push('\n');
    // Java's Date.toString(): "EEE MMM dd HH:mm:ss zzz yyyy"
    s.push('#');
    s.push_str(&chrono::Local::now().format("%a %b %d %H:%M:%S %Z %Y").to_string());
    s.push('\n');
    for (k, v) in map {
        s.push_str(&escape(k, true));
        s.push('=');
        s.push_str(&escape(v, false));
        s.push('\n');
    }
    s
}

/// `eula.txt` check (vanilla `Eula`): `eula=true` required; creates the file if missing.
pub fn check_eula(dir: &Path) -> std::io::Result<bool> {
    let path = dir.join("eula.txt");
    match std::fs::read_to_string(&path) {
        Ok(s) => Ok(parse_properties(&s).get("eula").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = format!(
                "#By changing the setting below to TRUE you are indicating your agreement to our EULA (https://aka.ms/MinecraftEULA).\n#{}\neula=false\n",
                chrono::Local::now().format("%a %b %d %H:%M:%S %Z %Y")
            );
            std::fs::write(&path, text)?;
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_vanilla() {
        let p = ServerProperties::from_map(BTreeMap::new());
        assert!(p.online_mode);
        assert!(p.white_list, "26.3 defaults white-list to true");
        assert_eq!(p.view_distance, 10);
        assert_eq!(p.network_compression_threshold, 256);
        assert_eq!(p.motd, "A Minecraft Server");
        assert_eq!(p.level_type, "minecraft:normal");
        assert_eq!(p.management_server_secret.len(), 40);
        assert!(p.management_server_tls_enabled);
        assert_eq!(p.op_permission_level, 4);
        assert_eq!(p.function_permission_level, 2);
        // Every key the official server writes is present.
        for k in [
            "accepts-transfers",
            "allow-flight",
            "broadcast-console-to-ops",
            "broadcast-rcon-to-ops",
            "bug-report-link",
            "chat-spam-threshold-seconds",
            "command-spam-threshold-seconds",
            "difficulty",
            "enable-code-of-conduct",
            "enable-jmx-monitoring",
            "enable-query",
            "enable-rcon",
            "enable-status",
            "enforce-secure-profile",
            "enforce-whitelist",
            "entity-broadcast-range-percentage",
            "force-gamemode",
            "function-permission-level",
            "gamemode",
            "generate-structures",
            "generator-settings",
            "hardcore",
            "hide-online-players",
            "initial-disabled-packs",
            "initial-enabled-packs",
            "level-name",
            "level-seed",
            "level-type",
            "log-ips",
            "management-server-allowed-origins",
            "management-server-enabled",
            "management-server-host",
            "management-server-port",
            "management-server-secret",
            "management-server-tls-enabled",
            "management-server-tls-keystore",
            "management-server-tls-keystore-password",
            "max-chained-neighbor-updates",
            "max-players",
            "max-tick-time",
            "max-world-size",
            "motd",
            "network-compression-threshold",
            "online-mode",
            "op-permission-level",
            "pause-when-empty-seconds",
            "player-idle-timeout",
            "prevent-proxy-connections",
            "query.port",
            "rate-limit",
            "rcon.password",
            "rcon.port",
            "region-file-compression",
            "require-resource-pack",
            "resource-pack",
            "resource-pack-id",
            "resource-pack-prompt",
            "resource-pack-sha1",
            "server-ip",
            "server-port",
            "simulation-distance",
            "spawn-protection",
            "status-heartbeat-interval",
            "sync-chunk-writes",
            "text-filtering-config",
            "text-filtering-version",
            "use-native-transport",
            "view-distance",
            "white-list",
        ] {
            assert!(p.raw.contains_key(k), "missing {k}");
        }
        assert_eq!(p.raw.len(), 69, "official 26.3 server writes 69 keys");
    }

    #[test]
    fn java_escapes_round_trip() {
        let text = "#c\nlevel-type=minecraft\\:normal\nmotd=Hello \\u00e9 world\nkey\\ with\\ space = v\n";
        let m = parse_properties(text);
        assert_eq!(m["level-type"], "minecraft:normal");
        assert_eq!(m["motd"], "Hello é world");
        assert_eq!(m["key with space"], "v");
        let out = write_properties(&m, "x");
        assert!(out.contains("level-type=minecraft\\:normal\n"));
        assert_eq!(parse_properties(&out), m);
    }

    #[test]
    fn number_or_string() {
        assert_eq!(Difficulty::parse("3"), Some(Difficulty::Hard));
        assert_eq!(Difficulty::parse("normal"), Some(Difficulty::Normal));
        assert_eq!(GameMode::parse("1"), Some(GameMode::Creative));
        assert_eq!(GameMode::parse("creative"), Some(GameMode::Creative));
    }
}
