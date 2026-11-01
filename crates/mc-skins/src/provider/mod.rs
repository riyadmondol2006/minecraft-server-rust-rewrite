//! Skin providers: where a signed `textures` property comes from.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;

use crate::config::{ProviderKind, SkinsConfig, names};
use crate::error::SkinError;
use crate::http::{Downloader, HttpSettings, build_api_client};
use crate::property::Property;
use crate::value::SkinVariant;

pub mod collection;
pub mod ely_by;
pub mod empty;
pub mod mineskin;
pub mod mojang;
pub(crate) mod profile;

pub use collection::CollectionProvider;
pub use ely_by::ElyByProvider;
pub use empty::EmptyProvider;
pub use mineskin::{MineSkinClient, MineSkinProvider};
pub use mojang::MojangProvider;

/// What the provider's argument means (`SkinProviderParameterType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterType {
    /// A player name — usable for auto-fetch on join.
    Username,
    /// An image URL.
    Url,
    /// Anything else (the `empty` provider ignores its argument).
    Custom,
}

/// A source of signed skin properties.
#[async_trait]
pub trait SkinProvider: Send + Sync {
    /// Canonical name (what is stored in skin files).
    fn name(&self) -> &'static str;
    fn parameter_type(&self) -> ParameterType;
    /// Name of the argument in the command grammar (`username`, `url`, `seed`, ...).
    fn argument_name(&self) -> &'static str;
    fn has_variant_support(&self) -> bool;
    /// Fetch the skin. `Ok(None)` = the source knows the argument but has no skin
    /// (the player gets the default skin); errors are failures to ask.
    async fn fetch(&self, argument: &str, variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError>;
    /// Tab-completion candidates for the argument.
    fn argument_suggestions(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Entry {
    provider: Arc<dyn SkinProvider>,
    public: bool,
}

/// Name → provider (`SkinProviderRegistry`). `public` controls visibility in `/skin set`.
/// Lookups work for every registered name, public or not, like the mod.
#[derive(Default)]
pub struct ProviderRegistry {
    entries: HashMap<String, Entry>,
    mineskin: Option<Arc<MineSkinClient>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// First registration of a name wins.
    pub fn register(&mut self, name: impl Into<String>, provider: Arc<dyn SkinProvider>, public: bool) {
        self.entries.entry(name.into()).or_insert(Entry { provider, public });
    }

    /// The MineSkin client used by `web`/`collection` (also for uploaded PNGs).
    pub fn mineskin(&self) -> Option<Arc<MineSkinClient>> {
        self.mineskin.clone()
    }

    pub fn set_mineskin(&mut self, client: Arc<MineSkinClient>) {
        self.mineskin = Some(client);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn SkinProvider>> {
        self.entries.get(name).map(|e| e.provider.clone())
    }

    /// Names offered by `/skin set`, sorted.
    pub fn public_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.entries.iter().filter(|(_, e)| e.public).map(|(n, _)| n.clone()).collect();
        v.sort();
        v
    }

    pub fn is_public(&self, name: &str) -> bool {
        self.entries.get(name).is_some_and(|e| e.public)
    }

    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.entries.keys().cloned().collect();
        v.sort();
        v
    }

    /// Build the registry for a config (`SkinRestorer.onInitialize` registration order:
    /// `empty` hidden, then each built-in under its default name, plus its configured alias).
    pub fn from_config(
        cfg: &SkinsConfig,
        env: &ProviderEnv,
    ) -> Result<Self, SkinError> {
        let settings = HttpSettings::from_config(&cfg.request);
        let api = build_api_client(&settings)?;
        let downloader = Downloader::new(&settings)?;
        let mineskin = Arc::new(MineSkinClient::new(api.clone(), &cfg.providers.mineskin.api_key, settings.timeout));
        let mut reg = Self::new();
        reg.set_mineskin(mineskin.clone());
        reg.register(names::EMPTY, Arc::new(EmptyProvider), false);

        let p = &cfg.providers;
        let mojang: Arc<dyn SkinProvider> = Arc::new(MojangProvider::new(api.clone(), p.mojang.cache));
        let ely: Arc<dyn SkinProvider> = Arc::new(ElyByProvider::new(api, p.ely_by.cache));
        let web: Arc<dyn SkinProvider> = Arc::new(MineSkinProvider::new(
            downloader.clone(),
            mineskin.clone(),
            p.mineskin.cache,
            p.mineskin.allowed_domains.clone(),
        ));
        let collection: Arc<dyn SkinProvider> = Arc::new(CollectionProvider::new(
            &p.collection,
            &env.skins_config_dir,
            downloader,
            mineskin,
        ));
        for (kind, provider, enabled, alias) in [
            (ProviderKind::Mojang, mojang, p.mojang.enabled, &p.mojang.name),
            (ProviderKind::ElyBy, ely, p.ely_by.enabled, &p.ely_by.name),
            (ProviderKind::Web, web, p.mineskin.enabled, &p.mineskin.name),
            (ProviderKind::Collection, collection, p.collection.enabled, &p.collection.name),
        ] {
            reg.register_builtin(kind.canonical(), provider, enabled, alias);
        }
        Ok(reg)
    }

    /// `registerDefaultSkinProvider`.
    fn register_builtin(&mut self, default_name: &str, provider: Arc<dyn SkinProvider>, enabled: bool, alias: &str) {
        let is_default = alias == default_name;
        self.register(default_name, provider.clone(), enabled && is_default);
        if !is_default && !names::BUILTIN.contains(&alias) {
            self.register(alias, provider, enabled);
        }
    }
}

/// Filesystem context for providers that read local files.
#[derive(Debug, Clone)]
pub struct ProviderEnv {
    /// Directory that relative collection paths resolve against (`<server>/skinrestorer`).
    pub skins_config_dir: std::path::PathBuf,
}

/// Java `String.hashCode()` (UTF-16 code units, wrapping).
pub(crate) fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)))
}

/// Vanilla `StringUtil.isValidPlayerName` (length ≤ 16, all chars in 33..=126) plus non-empty.
pub fn is_valid_player_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 16 && name.chars().all(|c| (c as u32) > 32 && (c as u32) < 127)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_hash_matches_jvm() {
        assert_eq!(java_string_hash(""), 0);
        assert_eq!(java_string_hash("a"), 97);
        assert_eq!(java_string_hash("hello"), 99_162_322);
        // overflow case: "polygenelubricants".hashCode() == Integer.MIN_VALUE
        assert_eq!(java_string_hash("polygenelubricants"), i32::MIN);
        // surrogate pair is hashed as two UTF-16 units
        assert_eq!(java_string_hash("😀"), 0xD83D * 31 + 0xDE00);
    }

    #[test]
    fn player_names() {
        assert!(is_valid_player_name("Notch"));
        assert!(is_valid_player_name("a_b-1.2"));
        assert!(!is_valid_player_name(""));
        assert!(!is_valid_player_name("seventeen_chars__"));
        assert!(!is_valid_player_name("has space"));
        assert!(!is_valid_player_name("naïve"));
        assert!(!is_valid_player_name("a/b\n"));
    }

    struct Dummy(&'static str);
    #[async_trait]
    impl SkinProvider for Dummy {
        fn name(&self) -> &'static str { self.0 }
        fn parameter_type(&self) -> ParameterType { ParameterType::Username }
        fn argument_name(&self) -> &'static str { "username" }
        fn has_variant_support(&self) -> bool { false }
        async fn fetch(&self, _: &str, _: Option<SkinVariant>) -> Result<Option<Property>, SkinError> { Ok(None) }
    }

    #[test]
    fn registry_registration_rules() {
        let mut r = ProviderRegistry::new();
        let d: Arc<dyn SkinProvider> = Arc::new(Dummy("mojang"));
        // renamed alias: default name hidden, alias public
        r.register_builtin("mojang", d.clone(), true, "mc");
        assert!(r.get("mojang").is_some() && r.get("mc").is_some());
        assert!(!r.is_public("mojang"));
        assert!(r.is_public("mc"));
        // disabled: reachable but not public
        let mut r = ProviderRegistry::new();
        r.register_builtin("ely.by", Arc::new(Dummy("ely.by")), false, "ely.by");
        assert!(r.get("ely.by").is_some());
        assert!(r.public_names().is_empty());
        // alias equal to another builtin name is not registered twice
        let mut r = ProviderRegistry::new();
        r.register_builtin("mojang", d, true, "web");
        assert!(r.get("web").is_none());
        // first registration wins
        let mut r = ProviderRegistry::new();
        r.register("x", Arc::new(Dummy("one")), true);
        r.register("x", Arc::new(Dummy("two")), true);
        assert_eq!(r.get("x").unwrap().name(), "one");
    }
}
