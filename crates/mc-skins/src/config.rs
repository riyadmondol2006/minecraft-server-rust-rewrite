//! Configuration (`[skins]` in `mcrs.toml`, the same shape as JSON over RPC).
//!
//! Every option of the SkinRestorer mod is present with the same default, except:
//! * `enabled` (new): master switch `true` / `false` / `"auto"` (default): auto = active exactly
//!   when the server runs with `online-mode=false` (see [`Enabled`]);
//! * `providers.ely_by.enabled` defaults to **false** (see the caveat on [`ElyByConfig`]);
//! * `providers.mineskin.proxy_url_upload` does not exist: mcrs always downloads the
//!   image itself (SSRF-guarded, size-capped, PNG-validated) and uploads the bytes;
//! * `storage.global_directory` replaces the mod's fixed `<config>/skinrestorer/saved_skins`;
//! * `providers.collection.directory` (new): pre-signed property files.
//!
//! Keys are snake_case. Unknown keys are ignored when reading.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::value::SkinVariant;

/// Smallest/largest permission level (vanilla `LEVEL_ALL` .. `LEVEL_OWNERS`).
pub const MIN_PERMISSION_LEVEL: i32 = 0;
pub const MAX_PERMISSION_LEVEL: i32 = 4;

/// Default `User-Agent` of every request.
pub fn default_user_agent() -> String {
    format!("mcrs/{}", env!("CARGO_PKG_VERSION"))
}

/// Placeholder returned instead of the MineSkin API key by [`SkinsConfig::redacted`].
pub const REDACTED_SECRET: &str = "********";

/// Canonical (built-in) provider names, as stored in skin files.
pub mod names {
    pub const MOJANG: &str = "mojang";
    pub const ELY_BY: &str = "ely.by";
    /// The MineSkin-backed URL provider.
    pub const WEB: &str = "web";
    pub const COLLECTION: &str = "collection";
    pub const EMPTY: &str = "empty";
    pub const BUILTIN: [&str; 5] = [MOJANG, ELY_BY, WEB, COLLECTION, EMPTY];
}

/// One problem found by [`SkinsConfig::validate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldError {
    /// Dotted path, e.g. `join.auto_fetch.providers[1]`.
    pub field: String,
    pub message: String,
}

impl FieldError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self { field: field.into(), message: message.into() }
    }
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

/// Failure to read a config document.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid TOML: {0}")]
    Toml(String),
    #[error("invalid JSON: {0}")]
    Json(String),
}

/// Where per-player skin files live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StorageLocation {
    /// `<world>/skinrestorer/` — skins travel with the world (SkinRestorer default).
    #[default]
    World,
    /// A server-wide directory shared by all worlds.
    Global,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandConfig {
    pub enabled: bool,
    /// Level needed for `/skin set|clear|reset|refresh` on yourself.
    pub permission_level: i32,
    /// Level needed to pass `[targets]`.
    pub targets_permission_level: i32,
}

impl Default for CommandConfig {
    fn default() -> Self {
        Self { enabled: true, permission_level: 0, targets_permission_level: 2 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    pub location: StorageLocation,
    /// Directory used when `location = "global"`; relative paths are relative to the
    /// server directory.
    pub global_directory: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self { location: StorageLocation::World, global_directory: "skinrestorer/saved_skins".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoFetchConfig {
    /// Fetch a skin on first join for players that arrive without one.
    pub enabled: bool,
    /// Also replace a skin the player already has.
    pub override_existing: bool,
    /// Username-type providers tried in order; the first success wins.
    pub providers: Vec<String>,
}

impl Default for AutoFetchConfig {
    fn default() -> Self {
        Self { enabled: true, override_existing: false, providers: vec![names::MOJANG.into()] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JoinConfig {
    /// Re-fetch the saved skin from its provider on every join.
    pub refresh_skin: bool,
    /// Providers whose saved skins are never refreshed on join.
    pub skip_refresh_providers: Vec<String>,
    /// Ticks to wait after joining before applying the saved skin.
    pub apply_delay: i32,
    pub auto_fetch: AutoFetchConfig,
}

impl Default for JoinConfig {
    fn default() -> Self {
        Self {
            refresh_skin: true,
            skip_refresh_providers: Vec::new(),
            apply_delay: 0,
            auto_fetch: AutoFetchConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestConfig {
    /// `host:port` of an HTTP proxy, empty for none.
    pub proxy: String,
    /// Seconds; bounds every HTTP request and the login wait.
    pub timeout: i64,
    /// Empty = `mcrs/<version>`.
    pub user_agent: String,
}

impl Default for RequestConfig {
    fn default() -> Self {
        Self { proxy: String::new(), timeout: 10, user_agent: String::new() }
    }
}

impl RequestConfig {
    /// Timeout as a duration (never zero).
    pub fn timeout_duration(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.timeout.clamp(1, 300) as u64)
    }

    /// The `User-Agent` to send.
    pub fn effective_user_agent(&self) -> String {
        let ua = self.user_agent.trim();
        if ua.is_empty() { default_user_agent() } else { ua.to_owned() }
    }

    /// Parsed `(host, port)` of the proxy.
    pub fn parsed_proxy(&self) -> Option<(String, u16)> {
        parse_proxy(&self.proxy).ok().flatten()
    }
}

/// TTL cache setting of a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    pub enabled: bool,
    /// Seconds an entry stays valid.
    pub duration: i64,
}

impl CacheConfig {
    pub const fn new(enabled: bool, duration: i64) -> Self {
        Self { enabled, duration }
    }

    /// Effective TTL; zero when caching is off.
    pub fn ttl(&self) -> std::time::Duration {
        if self.enabled { std::time::Duration::from_secs(self.duration.max(0) as u64) } else { std::time::Duration::ZERO }
    }
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self { enabled: true, duration: 60 }
    }
}

/// Mojang: name → UUID → signed `textures` from the session server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MojangConfig {
    pub enabled: bool,
    /// Name used in `/skin set <name>` and in the config (alias of `mojang`).
    pub name: String,
    pub cache: CacheConfig,
}

impl Default for MojangConfig {
    fn default() -> Self {
        Self { enabled: true, name: names::MOJANG.into(), cache: CacheConfig::new(true, 60) }
    }
}

/// Ely.by skin system.
///
/// **Caveat:** vanilla clients only accept texture properties signed by Mojang and
/// only from Mojang texture domains (`textures.minecraft.net`). Ely.by skins are signed
/// with Ely.by's own key and hosted on `ely.by`, so an unmodified client rejects them
/// and shows the default skin. This provider is only useful with authlib-injector
/// style setups; it is therefore **disabled by default**.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ElyByConfig {
    pub enabled: bool,
    pub name: String,
    pub cache: CacheConfig,
}

impl Default for ElyByConfig {
    fn default() -> Self {
        Self { enabled: false, name: names::ELY_BY.into(), cache: CacheConfig::new(true, 60) }
    }
}

/// Web (URL) skins, signed through MineSkin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MineskinConfig {
    pub enabled: bool,
    pub name: String,
    pub cache: CacheConfig,
    /// MineSkin API key (`Authorization: Bearer`). A secret: see [`SkinsConfig::redacted`].
    pub api_key: String,
    /// Allowed hosts (`example.com`, `*.example.com`); empty = any public host.
    pub allowed_domains: Vec<String>,
}

impl Default for MineskinConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            name: names::WEB.into(),
            cache: CacheConfig::new(true, 300),
            api_key: String::new(),
            allowed_domains: Vec::new(),
        }
    }
}

/// One entry of the collection: a PNG file (relative to the skins config directory)
/// or a URL, signed through MineSkin on first use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CollectionSource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<SkinVariant>,
    /// Name usable as the `/skin set collection <name>` argument.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A fixed set of skins; the argument picks one by name or by hashing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollectionConfig {
    pub enabled: bool,
    pub name: String,
    pub cache: CacheConfig,
    pub sources: Vec<CollectionSource>,
    /// Optional directory (relative to the skins config directory) with pre-signed
    /// property files `<id>.json` (`{"value": "...", "signature": "..."}`); `<id>` is
    /// the argument. These need no MineSkin round trip.
    pub directory: String,
}

impl Default for CollectionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            name: names::COLLECTION.into(),
            cache: CacheConfig::new(true, 604_800),
            sources: Vec::new(),
            directory: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProvidersConfig {
    pub mojang: MojangConfig,
    pub ely_by: ElyByConfig,
    pub mineskin: MineskinConfig,
    pub collection: CollectionConfig,
}

/// The built-in provider a config name refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Mojang,
    ElyBy,
    Web,
    Collection,
    Empty,
}

impl ProviderKind {
    /// Canonical name stored in skin files.
    pub fn canonical(self) -> &'static str {
        match self {
            ProviderKind::Mojang => names::MOJANG,
            ProviderKind::ElyBy => names::ELY_BY,
            ProviderKind::Web => names::WEB,
            ProviderKind::Collection => names::COLLECTION,
            ProviderKind::Empty => names::EMPTY,
        }
    }

    /// Whether the provider takes a player name (auto-fetch capable).
    pub fn is_username_type(self) -> bool {
        matches!(self, ProviderKind::Mojang | ProviderKind::ElyBy | ProviderKind::Collection)
    }
}

impl ProvidersConfig {
    /// Resolve a provider name or configured alias to its built-in provider.
    pub fn resolve(&self, name: &str) -> Option<ProviderKind> {
        match name {
            names::MOJANG => Some(ProviderKind::Mojang),
            names::ELY_BY => Some(ProviderKind::ElyBy),
            names::WEB => Some(ProviderKind::Web),
            names::COLLECTION => Some(ProviderKind::Collection),
            names::EMPTY => Some(ProviderKind::Empty),
            _ if name == self.mojang.name => Some(ProviderKind::Mojang),
            _ if name == self.ely_by.name => Some(ProviderKind::ElyBy),
            _ if name == self.mineskin.name => Some(ProviderKind::Web),
            _ if name == self.collection.name => Some(ProviderKind::Collection),
            _ => None,
        }
    }
}

/// `[skins] enabled`: `true` / `false` / `"auto"` (TOML and JSON; plain booleans of older files
/// keep their meaning). The default `auto` is active exactly when the server runs with
/// `online-mode=false`: offline (cracked) servers get no textures from Mojang, so players would
/// all be Steve/Alex, while online-mode servers already receive the player's own signed skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Enabled {
    #[default]
    Auto,
    On,
    Off,
}

impl Enabled {
    /// Whether skin restoring runs on a server with this `online-mode`.
    pub fn is_active(self, online_mode: bool) -> bool {
        match self {
            Enabled::On => true,
            Enabled::Off => false,
            Enabled::Auto => !online_mode,
        }
    }
    /// `"auto"` / `"on"` / `"off"` (labels; the stored form is `"auto"` / `true` / `false`).
    pub fn as_str(self) -> &'static str {
        match self {
            Enabled::Auto => "auto",
            Enabled::On => "on",
            Enabled::Off => "off",
        }
    }
}

impl From<bool> for Enabled {
    fn from(b: bool) -> Self {
        if b { Enabled::On } else { Enabled::Off }
    }
}

impl Serialize for Enabled {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Enabled::Auto => s.serialize_str("auto"),
            Enabled::On => s.serialize_bool(true),
            Enabled::Off => s.serialize_bool(false),
        }
    }
}

impl<'de> Deserialize<'de> for Enabled {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Enabled;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("true, false or \"auto\"")
            }
            fn visit_bool<E: serde::de::Error>(self, b: bool) -> Result<Enabled, E> {
                Ok(b.into())
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Enabled, E> {
                if v.trim().eq_ignore_ascii_case("auto") {
                    Ok(Enabled::Auto)
                } else {
                    Err(E::invalid_value(serde::de::Unexpected::Str(v), &self))
                }
            }
        }
        d.deserialize_any(V)
    }
}

/// What `enabled` means on a given server (`mcrs:skins/config` → `effective`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectiveState {
    /// Skin restoring runs (fetches at login, applies at join, `/skin set`).
    pub active: bool,
    /// The configured value (`true` / `false` / `"auto"`).
    pub configured: Enabled,
    /// The server's `online-mode`.
    pub online_mode: bool,
    /// Why, for people: e.g. "Active because online-mode is off ...".
    pub reason: String,
}

/// The whole `[skins]` section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinsConfig {
    /// Master switch (`true` / `false` / `"auto"`, see [`Enabled`]). Inactive: no fetching, no
    /// applying; original textures are restored.
    pub enabled: Enabled,
    pub command: CommandConfig,
    pub storage: StorageConfig,
    pub join: JoinConfig,
    pub request: RequestConfig,
    pub providers: ProvidersConfig,
}

impl Default for SkinsConfig {
    fn default() -> Self {
        Self {
            enabled: Enabled::Auto,
            command: CommandConfig::default(),
            storage: StorageConfig::default(),
            join: JoinConfig::default(),
            request: RequestConfig::default(),
            providers: ProvidersConfig::default(),
        }
    }
}

/// Wrapper for a whole `mcrs.toml` document (only `[skins]` is read).
#[derive(Deserialize, Default)]
struct TomlRoot {
    #[serde(default)]
    skins: SkinsConfig,
}

#[derive(Serialize)]
struct TomlRootRef<'a> {
    skins: &'a SkinsConfig,
}

impl SkinsConfig {
    /// Parse the `[skins]` table out of a full `mcrs.toml` document (missing table = defaults).
    pub fn from_toml_document(doc: &str) -> Result<Self, ConfigError> {
        let root: TomlRoot = toml::from_str(doc).map_err(|e| ConfigError::Toml(e.to_string()))?;
        Ok(root.skins)
    }

    /// Parse a bare `[skins]` table body (keys without the `[skins]` header).
    pub fn from_toml_table(body: &str) -> Result<Self, ConfigError> {
        toml::from_str(body).map_err(|e| ConfigError::Toml(e.to_string()))
    }

    /// Serialize as a `[skins]` TOML section (including the header).
    pub fn to_toml_section(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(&TomlRootRef { skins: self }).map_err(|e| ConfigError::Toml(e.to_string()))
    }

    /// Parse the JSON form used over RPC.
    pub fn from_json(value: serde_json::Value) -> Result<Self, ConfigError> {
        serde_json::from_value(value).map_err(|e| ConfigError::Json(e.to_string()))
    }

    /// JSON form used over RPC (**includes the API key**; use [`Self::redacted`] for display).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// The effective state of `enabled` on a server with this `online-mode`.
    pub fn effective(&self, online_mode: bool) -> EffectiveState {
        let active = self.enabled.is_active(online_mode);
        let reason = match (self.enabled, online_mode) {
            (Enabled::Auto, false) => "Active because online-mode is off (players would otherwise appear as Steve/Alex)",
            (Enabled::Auto, true) => "Inactive because online-mode is on (Mojang already provides the players' skins)",
            (Enabled::On, false) => "Active (forced on)",
            (Enabled::On, true) => "Active (forced on although online-mode is on)",
            (Enabled::Off, _) => "Inactive (forced off)",
        };
        EffectiveState { active, configured: self.enabled, online_mode, reason: reason.into() }
    }

    /// Copy safe to show in the panel: the API key is replaced by [`REDACTED_SECRET`].
    #[must_use]
    pub fn redacted(&self) -> Self {
        let mut c = self.clone();
        if !c.providers.mineskin.api_key.is_empty() {
            c.providers.mineskin.api_key = REDACTED_SECRET.into();
        }
        c
    }

    /// After the panel posts a config back: a redacted API key means "unchanged".
    pub fn keep_secrets_from(&mut self, previous: &SkinsConfig) {
        if self.providers.mineskin.api_key == REDACTED_SECRET {
            self.providers.mineskin.api_key = previous.providers.mineskin.api_key.clone();
        }
    }

    /// Directory holding the skin files for a given world.
    ///
    /// `world` → `<world_dir>/skinrestorer`; `global` → `global_directory`
    /// (resolved against `server_dir` when relative).
    pub fn storage_dir(&self, world_dir: &Path, server_dir: &Path) -> PathBuf {
        match self.storage.location {
            StorageLocation::World => world_dir.join("skinrestorer"),
            StorageLocation::Global => {
                let p = Path::new(self.storage.global_directory.trim());
                if p.is_absolute() { p.to_path_buf() } else { server_dir.join(p) }
            }
        }
    }

    /// Lenient normalisation mirroring the mod's `gsonPostProcess` (clamps and trims
    /// instead of failing). Run it after loading a file; RPC input is
    /// [`validate`](Self::validate)d first.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        let c = &mut self.command;
        c.permission_level = c.permission_level.clamp(MIN_PERMISSION_LEVEL, MAX_PERMISSION_LEVEL);
        c.targets_permission_level = c.targets_permission_level.clamp(MIN_PERMISSION_LEVEL, MAX_PERMISSION_LEVEL);
        if self.request.timeout <= 0 {
            self.request.timeout = 10;
        }
        self.request.timeout = self.request.timeout.min(300);
        if self.join.apply_delay < 0 {
            self.join.apply_delay = 0;
        }
        self.join.skip_refresh_providers.retain(|p| !p.trim().is_empty());
        for p in &mut self.join.skip_refresh_providers {
            *p = p.trim().to_owned();
        }
        let af = &mut self.join.auto_fetch;
        let normalized: Vec<String> = af
            .providers
            .iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| normalize_provider_name(p))
            .collect();
        af.providers = if normalized.is_empty() { vec![names::MOJANG.into()] } else { normalized };

        let p = &mut self.providers;
        sanitize_provider(&mut p.mojang.name, &mut p.mojang.cache, names::MOJANG, CacheConfig::new(true, 60));
        sanitize_provider(&mut p.ely_by.name, &mut p.ely_by.cache, names::ELY_BY, CacheConfig::new(true, 60));
        sanitize_provider(&mut p.mineskin.name, &mut p.mineskin.cache, names::WEB, CacheConfig::new(true, 300));
        sanitize_provider(&mut p.collection.name, &mut p.collection.cache, names::COLLECTION, CacheConfig::new(true, 604_800));
        p.mineskin.api_key = p.mineskin.api_key.trim().to_owned();
        p.mineskin.allowed_domains = p
            .mineskin
            .allowed_domains
            .iter()
            .filter(|d| !d.trim().is_empty())
            .map(|d| d.trim().to_ascii_lowercase())
            .collect();
        for s in &mut p.collection.sources {
            if s.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                s.name = None;
            }
        }
        self
    }

    /// Strict validation for config coming from the panel / RPC. Empty = valid.
    pub fn validate(&self) -> Vec<FieldError> {
        let mut errs = Vec::new();
        let mut err = |f: &str, m: &str| errs.push(FieldError::new(f, m));

        for (field, v) in [
            ("command.permission_level", self.command.permission_level),
            ("command.targets_permission_level", self.command.targets_permission_level),
        ] {
            if !(MIN_PERMISSION_LEVEL..=MAX_PERMISSION_LEVEL).contains(&v) {
                err(field, "must be between 0 and 4");
            }
        }
        if !(0..=1200).contains(&self.join.apply_delay) {
            err("join.apply_delay", "must be between 0 and 1200 ticks");
        }
        if !(1..=300).contains(&self.request.timeout) {
            err("request.timeout", "must be between 1 and 300 seconds");
        }
        if let Err(m) = parse_proxy(&self.request.proxy) {
            err("request.proxy", &m);
        }
        let ua = &self.request.user_agent;
        if ua.len() > 200 || ua.chars().any(char::is_control) {
            err("request.user_agent", "must be at most 200 characters without control characters");
        }
        if self.storage.location == StorageLocation::Global {
            validate_path("storage.global_directory", &self.storage.global_directory, true, &mut errs);
        }

        // Provider names / aliases.
        let provider_names = [
            ("providers.mojang.name", &self.providers.mojang.name, names::MOJANG),
            ("providers.ely_by.name", &self.providers.ely_by.name, names::ELY_BY),
            ("providers.mineskin.name", &self.providers.mineskin.name, names::WEB),
            ("providers.collection.name", &self.providers.collection.name, names::COLLECTION),
        ];
        for (i, (field, name, default)) in provider_names.iter().enumerate() {
            if !valid_provider_name(name) {
                errs.push(FieldError::new(*field, "must be 1-32 characters of letters, digits, '.', '_' or '-'"));
                continue;
            }
            // An alias must not shadow another built-in or another alias.
            if name != default && names::BUILTIN.contains(&name.as_str()) {
                errs.push(FieldError::new(*field, format!("conflicts with the built-in provider '{name}'")));
            }
            for (_, other, _) in provider_names.iter().skip(i + 1) {
                if name == other {
                    errs.push(FieldError::new(*field, format!("'{name}' is used by two providers")));
                }
            }
        }
        for (field, c) in [
            ("providers.mojang.cache.duration", &self.providers.mojang.cache),
            ("providers.ely_by.cache.duration", &self.providers.ely_by.cache),
            ("providers.mineskin.cache.duration", &self.providers.mineskin.cache),
            ("providers.collection.cache.duration", &self.providers.collection.cache),
        ] {
            if !(1..=31_536_000).contains(&c.duration) {
                errs.push(FieldError::new(field, "must be between 1 second and 1 year"));
            }
        }
        let key = &self.providers.mineskin.api_key;
        if key.len() > 256 || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            errs.push(FieldError::new(
                "providers.mineskin.api_key",
                "must be at most 256 characters without whitespace",
            ));
        }
        for (i, d) in self.providers.mineskin.allowed_domains.iter().enumerate() {
            if !valid_domain_pattern(d) {
                errs.push(FieldError::new(
                    format!("providers.mineskin.allowed_domains[{i}]"),
                    "expected 'host.tld' or '*.host.tld' (no scheme, port or path)",
                ));
            }
        }

        // Join section: provider names.
        for (i, p) in self.join.skip_refresh_providers.iter().enumerate() {
            if p.trim().is_empty() {
                errs.push(FieldError::new(format!("join.skip_refresh_providers[{i}]"), "must not be blank"));
            }
        }
        if self.join.auto_fetch.providers.is_empty() {
            errs.push(FieldError::new("join.auto_fetch.providers", "at least one provider is required"));
        }
        for (i, p) in self.join.auto_fetch.providers.iter().enumerate() {
            let field = format!("join.auto_fetch.providers[{i}]");
            match self.providers.resolve(&normalize_provider_name(p)) {
                None => errs.push(FieldError::new(field, format!("unknown provider '{p}'"))),
                Some(k) if !k.is_username_type() => {
                    errs.push(FieldError::new(field, format!("provider '{p}' does not take a username")));
                }
                Some(_) => {}
            }
        }

        // Collection.
        let col = &self.providers.collection;
        if !col.directory.trim().is_empty() {
            validate_path("providers.collection.directory", &col.directory, false, &mut errs);
        }
        let mut seen = std::collections::HashSet::new();
        for (i, s) in col.sources.iter().enumerate() {
            let base = format!("providers.collection.sources[{i}]");
            match (&s.url, &s.path) {
                (Some(_), Some(_)) | (None, None) => {
                    errs.push(FieldError::new(&base, "exactly one of 'url' or 'path' is required"));
                }
                (Some(u), None) => match reqwest::Url::parse(u) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {}
                    _ => errs.push(FieldError::new(format!("{base}.url"), "must be an http(s) URL")),
                },
                (None, Some(p)) => {
                    validate_path(&format!("{base}.path"), p, false, &mut errs);
                    if !p.to_ascii_lowercase().ends_with(".png") {
                        errs.push(FieldError::new(format!("{base}.path"), "must be a .png file"));
                    }
                }
            }
            if let Some(n) = &s.name {
                if n.trim().is_empty() || n.len() > 64 || n.chars().any(char::is_control) {
                    errs.push(FieldError::new(format!("{base}.name"), "must be 1-64 printable characters"));
                } else if !seen.insert(n.clone()) {
                    errs.push(FieldError::new(format!("{base}.name"), format!("duplicate collection skin name '{n}'")));
                }
            }
        }
        errs
    }

    /// Non-fatal observations (the mod logs these as warnings).
    pub fn warnings(&self) -> Vec<FieldError> {
        let mut w = Vec::new();
        if self.providers.ely_by.enabled {
            w.push(FieldError::new(
                "providers.ely_by.enabled",
                "vanilla clients reject Ely.by textures (non-Mojang signature and domain); only useful with authlib-injector setups",
            ));
        }
        if self.providers.mineskin.api_key.is_empty() {
            w.push(FieldError::new(
                "providers.mineskin.api_key",
                "no MineSkin API key: `/skin set web` and collection URL/PNG sources may be rate limited or refused; create a key at https://account.mineskin.org/keys",
            ));
        }
        w
    }
}

/// `AutoFetchConfig.normalizeProvider`.
pub fn normalize_provider_name(value: &str) -> String {
    let n = value.trim().to_ascii_lowercase();
    match n.as_str() {
        "mojang" => names::MOJANG.into(),
        "ely.by" | "ely_by" => names::ELY_BY.into(),
        "collection" => names::COLLECTION.into(),
        _ => value.trim().to_owned(),
    }
}

fn sanitize_provider(name: &mut String, cache: &mut CacheConfig, default_name: &str, default_cache: CacheConfig) {
    let trimmed = name.trim();
    *name = if trimmed.is_empty() { default_name.to_owned() } else { trimmed.to_owned() };
    if cache.duration <= 0 {
        cache.duration = default_cache.duration;
    }
}

fn valid_provider_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `host` or `*.host`: labels of letters/digits/hyphens, at least one dot after the wildcard.
fn valid_domain_pattern(d: &str) -> bool {
    let d = d.trim();
    let host = d.strip_prefix("*.").unwrap_or(d);
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

fn validate_path(field: &str, value: &str, allow_absolute: bool, errs: &mut Vec<FieldError>) {
    let v = value.trim();
    if v.is_empty() {
        errs.push(FieldError::new(field, "must not be empty"));
        return;
    }
    if v.contains('\0') {
        errs.push(FieldError::new(field, "must not contain NUL"));
        return;
    }
    let p = Path::new(v);
    if !allow_absolute && p.is_absolute() {
        errs.push(FieldError::new(field, "must be a relative path"));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        errs.push(FieldError::new(field, "must not contain '..'"));
    }
}

/// Parse `host:port`; empty input = no proxy. Mirrors `Proxy.parse` plus host checks.
pub fn parse_proxy(s: &str) -> Result<Option<(String, u16)>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let (host, port) = s.rsplit_once(':').ok_or("expected host:port")?;
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c == '/' || c == '@') {
        return Err("invalid host".into());
    }
    let port: u32 = port.parse().map_err(|_| "port is not a number".to_owned())?;
    if !(1..=65535).contains(&port) {
        return Err(format!("port out of range: {port}"));
    }
    Ok(Some((host.to_owned(), port as u16)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_skinrestorer() {
        let c = SkinsConfig::default();
        assert_eq!(c.enabled, Enabled::Auto, "auto: active exactly on offline-mode servers");
        assert!(c.command.enabled);
        assert_eq!((c.command.permission_level, c.command.targets_permission_level), (0, 2));
        assert_eq!(c.storage.location, StorageLocation::World);
        assert!(c.join.refresh_skin);
        assert!(c.join.skip_refresh_providers.is_empty());
        assert_eq!(c.join.apply_delay, 0);
        assert!(c.join.auto_fetch.enabled);
        assert!(!c.join.auto_fetch.override_existing);
        assert_eq!(c.join.auto_fetch.providers, vec!["mojang"]);
        assert_eq!(c.request.timeout, 10);
        assert_eq!(c.request.proxy, "");
        assert_eq!(c.providers.mojang.cache, CacheConfig::new(true, 60));
        assert_eq!(c.providers.mineskin.cache, CacheConfig::new(true, 300));
        assert_eq!(c.providers.collection.cache, CacheConfig::new(true, 604_800));
        assert!(c.providers.mojang.enabled && c.providers.mineskin.enabled);
        assert!(!c.providers.collection.enabled);
        assert!(!c.providers.ely_by.enabled, "ely.by is disabled by default");
        assert_eq!(c.providers.mineskin.name, "web");
        assert!(c.providers.mineskin.api_key.is_empty());
        assert!(c.providers.mineskin.allowed_domains.is_empty());
        assert!(c.validate().is_empty(), "{:?}", c.validate());
    }

    #[test]
    fn missing_table_and_partial_tables_use_defaults() {
        assert_eq!(SkinsConfig::from_toml_document("[server]\nport = 1\n").unwrap(), SkinsConfig::default());
        let c = SkinsConfig::from_toml_document("[skins]\nenabled = false\n[skins.join]\napply_delay = 5\n").unwrap();
        assert_eq!(c.enabled, Enabled::Off);
        assert_eq!(c.join.apply_delay, 5);
        assert!(c.join.refresh_skin);
        assert_eq!(c.command, CommandConfig::default());
    }

    #[test]
    fn toml_round_trip() {
        let mut c = SkinsConfig::default();
        c.providers.mineskin.api_key = "msk_secret".into();
        c.providers.mineskin.allowed_domains = vec!["*.imgur.com".into(), "i.example.org".into()];
        c.providers.collection.sources = vec![
            CollectionSource { url: Some("https://example.com/a.png".into()), variant: Some(SkinVariant::Slim), name: Some("a".into()), ..Default::default() },
            CollectionSource { path: Some("skins/b.png".into()), ..Default::default() },
        ];
        let text = c.to_toml_section().unwrap();
        assert!(text.starts_with("[skins]"), "{text}");
        let back = SkinsConfig::from_toml_document(&text).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn json_round_trip_and_unknown_keys_ignored() {
        let c = SkinsConfig::default();
        let back = SkinsConfig::from_json(c.to_json()).unwrap();
        assert_eq!(back, c);
        let with_extra = serde_json::json!({"enabled": false, "future_option": 1});
        assert_eq!(SkinsConfig::from_json(with_extra).unwrap().enabled, Enabled::Off);
        assert!(SkinsConfig::from_json(serde_json::json!({"enabled": "yes"})).is_err());
    }

    #[test]
    fn validation_reports_field_errors() {
        let mut c = SkinsConfig::default();
        c.command.permission_level = 9;
        c.command.targets_permission_level = -1;
        c.request.timeout = 0;
        c.request.proxy = "noport".into();
        c.join.apply_delay = -3;
        c.join.auto_fetch.providers = vec!["web".into(), "nope".into()];
        c.providers.mojang.cache.duration = 0;
        c.providers.mineskin.allowed_domains = vec!["https://evil.com/".into(), "*.ok.com".into()];
        c.providers.mineskin.api_key = "has space".into();
        c.providers.mojang.name = "ely.by".into();
        let fields: Vec<String> = c.validate().into_iter().map(|e| e.field).collect();
        for expected in [
            "command.permission_level",
            "command.targets_permission_level",
            "request.timeout",
            "request.proxy",
            "join.apply_delay",
            "join.auto_fetch.providers[0]",
            "join.auto_fetch.providers[1]",
            "providers.mojang.cache.duration",
            "providers.mineskin.allowed_domains[0]",
            "providers.mineskin.api_key",
            "providers.mojang.name",
        ] {
            assert!(fields.iter().any(|f| f == expected), "missing {expected} in {fields:?}");
        }
        assert!(!fields.iter().any(|f| f == "providers.mineskin.allowed_domains[1]"));
    }

    #[test]
    fn alias_rules() {
        let mut c = SkinsConfig::default();
        c.providers.mojang.name = "mc".into();
        assert!(c.validate().is_empty());
        assert_eq!(c.providers.resolve("mc"), Some(ProviderKind::Mojang));
        assert_eq!(c.providers.resolve("mojang"), Some(ProviderKind::Mojang));
        c.join.auto_fetch.providers = vec!["mc".into()];
        assert!(c.validate().is_empty());
        c.providers.ely_by.name = "mc".into();
        assert!(c.validate().iter().any(|e| e.message.contains("two providers")));
    }

    #[test]
    fn collection_source_rules() {
        let mut c = SkinsConfig::default();
        c.providers.collection.sources = vec![
            CollectionSource::default(),
            CollectionSource { path: Some("../x.png".into()), ..Default::default() },
            CollectionSource { path: Some("a.txt".into()), ..Default::default() },
            CollectionSource { url: Some("ftp://x/y.png".into()), ..Default::default() },
            CollectionSource { url: Some("https://x/y.png".into()), name: Some("dup".into()), ..Default::default() },
            CollectionSource { url: Some("https://x/z.png".into()), name: Some("dup".into()), ..Default::default() },
        ];
        let errs = c.validate();
        assert!(errs.iter().any(|e| e.field == "providers.collection.sources[0]"));
        assert!(errs.iter().any(|e| e.field == "providers.collection.sources[1].path"));
        assert!(errs.iter().any(|e| e.field == "providers.collection.sources[2].path"));
        assert!(errs.iter().any(|e| e.field == "providers.collection.sources[3].url"));
        assert!(errs.iter().any(|e| e.field == "providers.collection.sources[5].name"));
    }

    #[test]
    fn sanitize_mirrors_the_mod() {
        let mut c = SkinsConfig::default();
        c.command.permission_level = 17;
        c.command.targets_permission_level = -4;
        c.request.timeout = -1;
        c.join.apply_delay = -1;
        c.join.auto_fetch.providers = vec![" ".into(), "ELY_BY".into(), "Mojang".into(), "custom".into()];
        c.providers.mojang.name = "  ".into();
        c.providers.mineskin.cache.duration = 0;
        c.providers.mineskin.allowed_domains = vec![" Foo.COM ".into(), "".into()];
        let s = c.sanitized();
        assert_eq!((s.command.permission_level, s.command.targets_permission_level), (4, 0));
        assert_eq!(s.request.timeout, 10);
        assert_eq!(s.join.apply_delay, 0);
        assert_eq!(s.join.auto_fetch.providers, vec!["ely.by", "mojang", "custom"]);
        assert_eq!(s.providers.mojang.name, "mojang");
        assert_eq!(s.providers.mineskin.cache.duration, 300);
        assert_eq!(s.providers.mineskin.allowed_domains, vec!["foo.com"]);
        let mut empty = SkinsConfig::default();
        empty.join.auto_fetch.providers.clear();
        assert_eq!(empty.sanitized().join.auto_fetch.providers, vec!["mojang"]);
    }

    #[test]
    fn secrets_are_redacted_and_restored() {
        let mut c = SkinsConfig::default();
        c.providers.mineskin.api_key = "msk_abc".into();
        let shown = c.redacted();
        assert_eq!(shown.providers.mineskin.api_key, REDACTED_SECRET);
        assert!(!serde_json::to_string(&shown).unwrap().contains("msk_abc"));
        let mut posted = shown;
        posted.keep_secrets_from(&c);
        assert_eq!(posted.providers.mineskin.api_key, "msk_abc");
        let mut changed = c.redacted();
        changed.providers.mineskin.api_key = "msk_new".into();
        changed.keep_secrets_from(&c);
        assert_eq!(changed.providers.mineskin.api_key, "msk_new");
        assert_eq!(SkinsConfig::default().redacted().providers.mineskin.api_key, "");
    }

    #[test]
    fn storage_dirs() {
        let mut c = SkinsConfig::default();
        let w = Path::new("/srv/world");
        let s = Path::new("/srv");
        assert_eq!(c.storage_dir(w, s), Path::new("/srv/world/skinrestorer"));
        c.storage.location = StorageLocation::Global;
        assert_eq!(c.storage_dir(w, s), Path::new("/srv/skinrestorer/saved_skins"));
        c.storage.global_directory = "/data/skins".into();
        assert_eq!(c.storage_dir(w, s), Path::new("/data/skins"));
    }

    #[test]
    fn proxy_parsing() {
        assert_eq!(parse_proxy("").unwrap(), None);
        assert_eq!(parse_proxy("proxy.local:3128").unwrap(), Some(("proxy.local".into(), 3128)));
        assert!(parse_proxy("proxy.local").is_err());
        assert!(parse_proxy("proxy.local:99999").is_err());
        assert!(parse_proxy(":80").is_err());
    }

    #[test]
    fn warnings_cover_ely_by_and_missing_key() {
        let mut c = SkinsConfig::default();
        assert!(c.warnings().iter().any(|w| w.field == "providers.mineskin.api_key"));
        assert!(!c.warnings().iter().any(|w| w.field == "providers.ely_by.enabled"));
        c.providers.ely_by.enabled = true;
        assert!(c.warnings().iter().any(|w| w.field == "providers.ely_by.enabled"));
    }
}
