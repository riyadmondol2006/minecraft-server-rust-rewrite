//! `SkinService`: the one object the server holds. It owns the live config, the provider
//! registry and the skin store, applies config changes atomically, and exposes the
//! operations the server hooks need. Everything here is independent of server internals:
//! callers pass in the player's UUID/name and current `textures` property and receive
//! plans describing what to change.

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;
use serde::Serialize;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::command::{CommandSyntax, ParseError, SkinCommand, parse};
use crate::config::{FieldError, SkinsConfig};
use crate::error::SkinError;
use crate::logic::{ApplyPlan, LoginEnv, fetch_value, on_login, plan_apply, plan_reset, refresh_context};
use crate::png::validate_skin_png;
use crate::property::{Property, TexturesInfo, decode_textures};
use crate::provider::{ProviderEnv, ProviderRegistry};
use crate::store::SkinStore;
use crate::value::{SkinContext, SkinValue, SkinVariant, UPLOAD_PROVIDER};

/// Concurrent provider fetches (logins + commands).
const MAX_CONCURRENT_FETCHES: usize = 8;

/// Where things live on disk.
#[derive(Debug, Clone)]
pub struct ServiceDirs {
    /// The server directory (relative paths in the config resolve against it).
    pub server_dir: PathBuf,
    /// The world directory (`<world>/skinrestorer` holds the skins for `storage.location = world`).
    pub world_dir: PathBuf,
}

impl ServiceDirs {
    /// Directory for collection PNGs / presigned files: `<server>/skinrestorer`.
    pub fn skins_config_dir(&self) -> PathBuf {
        self.server_dir.join("skinrestorer")
    }
}

struct State {
    config: Arc<SkinsConfig>,
    providers: Arc<ProviderRegistry>,
    store: Arc<SkinStore>,
}

/// Why [`SkinService::reload`] refused a config.
#[derive(Debug, thiserror::Error)]
pub enum ReloadError {
    #[error("invalid skins configuration")]
    Invalid(Vec<FieldError>),
    #[error(transparent)]
    Build(#[from] SkinError),
}

/// A saved skin plus decoded previews (RPC `skins/get`).
#[derive(Debug, Clone, Serialize)]
pub struct SkinDetails {
    pub uuid: Uuid,
    #[serde(flatten)]
    pub skin: SkinValue,
    /// Skin/cape URLs and model of `value`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub textures: Option<TexturesInfo>,
    /// ... and of `originalValue`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_textures: Option<TexturesInfo>,
}

impl SkinDetails {
    pub fn new(uuid: Uuid, skin: SkinValue) -> Self {
        let textures = skin.value.as_ref().and_then(decode_textures);
        let original_textures = skin.original_value.as_ref().and_then(decode_textures);
        Self { uuid, skin, textures, original_textures }
    }
}

pub struct SkinService {
    dirs: ServiceDirs,
    state: RwLock<Arc<State>>,
    permits: Arc<Semaphore>,
    /// The server's `online-mode` (resolves `enabled = "auto"`); `false` until set.
    online_mode: std::sync::atomic::AtomicBool,
}

impl SkinService {
    /// Build the service from a config (validated strictly, then normalised).
    pub fn new(config: SkinsConfig, dirs: ServiceDirs) -> Result<Self, ReloadError> {
        let state = Self::build_state(config, &dirs, None)?;
        Ok(Self {
            dirs,
            state: RwLock::new(Arc::new(state)),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES)),
            online_mode: Default::default(),
        })
    }

    /// Assemble from ready parts (tests, custom providers).
    pub fn from_parts(config: SkinsConfig, providers: ProviderRegistry, store: SkinStore, dirs: ServiceDirs) -> Self {
        let state = State { config: Arc::new(config), providers: Arc::new(providers), store: Arc::new(store) };
        Self {
            dirs,
            state: RwLock::new(Arc::new(state)),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES)),
            online_mode: Default::default(),
        }
    }

    fn build_state(config: SkinsConfig, dirs: &ServiceDirs, keep_store: Option<&Arc<SkinStore>>) -> Result<State, ReloadError> {
        // Validate what was given (strict); only then normalise (trim, lower-case domains, ...).
        // Configs read from a file should go through `SkinsConfig::sanitized` first, which
        // clamps out-of-range values like the mod does.
        let errors = config.validate();
        if !errors.is_empty() {
            return Err(ReloadError::Invalid(errors));
        }
        let config = config.sanitized();
        let providers = ProviderRegistry::from_config(&config, &ProviderEnv { skins_config_dir: dirs.skins_config_dir() })?;
        let dir = config.storage_dir(&dirs.world_dir, &dirs.server_dir);
        let store = match keep_store {
            Some(s) if s.dir() == dir => s.clone(),
            _ => Arc::new(SkinStore::new(dir)),
        };
        for w in config.warnings() {
            tracing::warn!("skins config: {w}");
        }
        Ok(State { config: Arc::new(config), providers: Arc::new(providers), store })
    }

    fn state(&self) -> Arc<State> {
        self.state.read().clone()
    }

    // ---- configuration ---------------------------------------------------------------------

    pub fn config(&self) -> Arc<SkinsConfig> {
        self.state().config.clone()
    }

    /// Effectively active: `enabled` resolved against the server's `online-mode`
    /// ([`Self::set_online_mode`]; `"auto"` = active exactly when online-mode is off).
    pub fn is_enabled(&self) -> bool {
        self.active(&self.state())
    }

    fn active(&self, st: &State) -> bool {
        st.config.enabled.is_active(self.online_mode())
    }

    /// The server's `online-mode` (fixed for the life of a server process).
    pub fn set_online_mode(&self, online_mode: bool) {
        self.online_mode.store(online_mode, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn online_mode(&self) -> bool {
        self.online_mode.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Configured value, effective state and the reason (`mcrs:skins/config`).
    pub fn effective(&self) -> crate::config::EffectiveState {
        self.state().config.effective(self.online_mode())
    }

    /// Replace the config (validated first; providers and caches are rebuilt, the store is
    /// kept when its directory did not change). Returns non-fatal warnings.
    pub fn reload(&self, config: SkinsConfig) -> Result<Vec<FieldError>, ReloadError> {
        let current = self.state();
        let next = Self::build_state(config, &self.dirs, Some(&current.store))?;
        let warnings = next.config.warnings();
        *self.state.write() = Arc::new(next);
        Ok(warnings)
    }

    /// Syntax of `/skin set` for the current providers.
    pub fn command_syntax(&self) -> CommandSyntax {
        CommandSyntax::from_registry(&self.state().providers)
    }

    /// Parse a `/skin` command line against the current providers.
    pub fn parse_command(&self, input: &str) -> Result<SkinCommand, ParseError> {
        parse(input, &self.command_syntax())
    }

    /// Argument suggestions for a provider (tab completion).
    pub fn suggestions(&self, provider: &str) -> Vec<String> {
        self.state().providers.get(provider).map(|p| p.argument_suggestions()).unwrap_or_default()
    }

    pub fn store(&self) -> Arc<SkinStore> {
        self.state().store.clone()
    }

    pub fn providers(&self) -> Arc<ProviderRegistry> {
        self.state().providers.clone()
    }

    // ---- login / join / disconnect ----------------------------------------------------------

    /// Login hook (after authentication, before the player is admitted). Waits at most
    /// `request.timeout`; on timeout the login continues with whatever is saved. Never fails.
    pub async fn on_login(&self, uuid: Uuid, name: &str, current: Option<&Property>) -> Option<SkinValue> {
        let st = self.state();
        if !self.active(&st) {
            return None;
        }
        let env = LoginEnv { active: true, config: &st.config, store: &st.store, providers: &st.providers };
        // Waiting for a fetch permit counts towards `request.timeout` (a burst of logins must not
        // queue for several timeouts in a row).
        let work = async {
            let _permit = self.permits.acquire().await.ok()?;
            Some(on_login(&env, uuid, name, current).await)
        };
        match tokio::time::timeout(st.config.request.timeout_duration(), work).await {
            Ok(None) => None,
            Ok(Some(Ok(v))) => v,
            Ok(Some(Err(e))) => {
                tracing::warn!("skin login step failed for {name}: {e}");
                None
            }
            Err(_) => {
                tracing::warn!("skin fetch for {name} timed out; continuing the login");
                st.store.get(uuid)
            }
        }
    }

    /// Join hook (`PlayerList.placeNewPlayer` head, after `join.apply_delay` ticks): what to
    /// put into the player's profile before the player info is broadcast. `None` = nothing saved
    /// or service disabled. No refresh packets are needed at this point (the player is not
    /// connected yet); for a delayed apply on a connected player run the refresh sequence.
    pub fn on_join(&self, uuid: Uuid, current: Option<&Property>) -> Option<ApplyPlan> {
        let st = self.state();
        if !self.active(&st) {
            return None;
        }
        let saved = st.store.get(uuid)?;
        match self.apply_online(uuid, current, saved, true) {
            Ok(plan) => Some(plan),
            Err(e) => {
                tracing::error!("failed to apply saved skin of {uuid}: {e}");
                None
            }
        }
    }

    /// Disconnect hook: drop the in-memory entry (the file stays).
    pub fn on_disconnect(&self, uuid: Uuid) {
        self.state().store.evict(uuid);
    }

    /// Plan to give an online player back their own textures without deleting the saved skin
    /// (used when the master switch is turned off). `None` when nothing is saved.
    pub fn on_disable(&self, uuid: Uuid, current: Option<&Property>) -> Option<ApplyPlan> {
        let saved = self.state().store.get(uuid)?;
        Some(plan_apply(true, current, plan_reset(&saved)))
    }

    // ---- commands / RPC -----------------------------------------------------------------------

    /// Ask a provider (bounded concurrency and total time).
    pub async fn fetch(&self, ctx: &SkinContext) -> Result<SkinValue, SkinError> {
        let st = self.state();
        if !self.active(&st) {
            return Err(SkinError::Disabled);
        }
        let _permit = self.permits.acquire().await.map_err(|_| SkinError::Disabled)?;
        let limit = (st.config.request.timeout_duration() * 6).max(std::time::Duration::from_secs(45));
        match tokio::time::timeout(limit, fetch_value(&st.providers, ctx)).await {
            Ok(r) => r,
            Err(_) => Err(SkinError::Timeout),
        }
    }

    /// Sign an uploaded PNG (panel upload) through MineSkin and return the value to apply or
    /// save for a player. The PNG must be 64×64 or 64×32 and at most 1 MiB. The value uses the
    /// `upload` provider, which is never refreshed on join (there is nothing to re-fetch).
    pub async fn sign_png(&self, png: Vec<u8>, variant: Option<SkinVariant>) -> Result<SkinValue, SkinError> {
        let st = self.state();
        if !self.active(&st) {
            return Err(SkinError::Disabled);
        }
        validate_skin_png(&png)?;
        let client = st.providers.mineskin().ok_or_else(|| SkinError::Provider("no MineSkin client configured".into()))?;
        let _permit = self.permits.acquire().await.map_err(|_| SkinError::Disabled)?;
        let property = client.generate(png, variant).await?;
        Ok(SkinValue { provider: UPLOAD_PROVIDER.into(), argument: None, variant, value: Some(property), original_value: None })
    }

    /// `SkinService.applySkin` for an online player; see [`plan_apply`]. With `save`, a change
    /// is persisted before this returns. The caller then replaces the profile's textures with
    /// [`ApplyPlan::Change::new_textures`] and runs the refresh packet sequence.
    pub fn apply_online(&self, uuid: Uuid, current: Option<&Property>, value: SkinValue, save: bool) -> Result<ApplyPlan, SkinError> {
        let st = self.state();
        let plan = plan_apply(st.store.has_saved(uuid), current, value);
        if save && let ApplyPlan::Change { saved, .. } = &plan {
            st.store.set(uuid, saved.clone(), true)?;
        }
        Ok(plan)
    }

    /// Save a skin for an offline player (`saveOfflineSkin`): `true` when the file changed.
    pub fn save_offline(&self, uuid: Uuid, value: SkinValue) -> Result<bool, SkinError> {
        self.state().store.set(uuid, value, false)
    }

    /// `/skin reset` for one target: `None` when no skin is saved ("no changes"); otherwise the
    /// saved file is deleted and the returned plan restores the original textures of an online
    /// player (`current = Some`) — pass `None` for an offline target and ignore the plan.
    pub fn reset(&self, uuid: Uuid, current: Option<&Property>) -> Result<Option<ApplyPlan>, SkinError> {
        let st = self.state();
        let Some(saved) = st.store.get_uncached(uuid) else { return Ok(None) };
        let plan = plan_apply(true, current, plan_reset(&saved));
        st.store.delete(uuid)?;
        Ok(Some(plan))
    }

    /// `/skin refresh`: which context to re-fetch and whether to save. See [`refresh_context`].
    pub fn refresh_context(&self, uuid: Uuid, profile_name: &str, profile_has_textures: bool) -> Option<(SkinContext, bool)> {
        let saved = self.state().store.get(uuid);
        refresh_context(saved.as_ref(), profile_has_textures, profile_name)
    }

    // ---- inspection ---------------------------------------------------------------------------

    /// Saved skin with decoded previews.
    pub fn describe(&self, uuid: Uuid) -> Option<SkinDetails> {
        self.state().store.get_uncached(uuid).map(|s| SkinDetails::new(uuid, s))
    }

    /// All saved skins (bounded), for the panel list.
    pub fn list(&self) -> Vec<SkinDetails> {
        self.state().store.list().into_iter().map(|(u, s)| SkinDetails::new(u, s)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::tests::{Mock, tex};
    use crate::provider::ParameterType;

    fn service() -> (SkinService, Arc<Mock>, tempfile::TempDir) {
        service_cfg(SkinsConfig::default())
    }

    /// A service with mock providers (`reload` would replace them with real ones).
    fn service_cfg(cfg: SkinsConfig) -> (SkinService, Arc<Mock>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mojang = Mock::new("mojang", ParameterType::Username);
        let mut reg = ProviderRegistry::new();
        reg.register("mojang", mojang.clone(), true);
        reg.register("empty", Arc::new(crate::provider::EmptyProvider), false);
        let dirs = ServiceDirs { server_dir: dir.path().into(), world_dir: dir.path().join("world") };
        let store = SkinStore::new(cfg.storage_dir(&dirs.world_dir, &dirs.server_dir));
        (SkinService::from_parts(cfg, reg, store, dirs), mojang, dir)
    }

    const ID: Uuid = Uuid::from_u128(77);

    #[tokio::test]
    async fn login_then_join_flow() {
        let (svc, mojang, _d) = service();
        mojang.ok("Steve", Some(tex("steve")));
        let saved = svc.on_login(ID, "Steve", None).await.unwrap();
        assert_eq!(saved.value, Some(tex("steve")));
        // join: the profile (offline, no textures) gets the saved skin
        match svc.on_join(ID, None).unwrap() {
            ApplyPlan::Change { new_textures, saved } => {
                assert_eq!(new_textures, Some(tex("steve")));
                assert_eq!(saved.original_value, None);
            }
            other => panic!("{other:?}"),
        }
        // after the profile was replaced a second join step is a no-op
        assert_eq!(svc.on_join(ID, Some(&tex("steve"))), Some(ApplyPlan::Unchanged));
        svc.on_disconnect(ID);
        assert_eq!(svc.store().cached_len(), 0);
        assert!(svc.store().has_saved(ID));
    }

    #[tokio::test]
    async fn auto_follows_online_mode() {
        use crate::config::Enabled;
        let (svc, mojang, _d) = service();
        mojang.ok("Notch", Some(tex("notch")));
        assert_eq!(svc.config().enabled, Enabled::Auto, "default");
        // online-mode server: Mojang already gave the profile its own skin; nothing is touched
        svc.set_online_mode(true);
        assert!(!svc.is_enabled());
        let e = svc.effective();
        assert!(!e.active && e.online_mode && e.reason.contains("online-mode is on"), "{e:?}");
        let own = tex("own-from-mojang");
        assert_eq!(svc.on_login(ID, "Notch", Some(&own)).await, None);
        assert_eq!(svc.on_join(ID, Some(&own)), None);
        assert_eq!(mojang.call_count(), 0, "no lookups on online-mode servers");
        assert!(!svc.store().has_saved(ID));
        assert!(matches!(svc.fetch(&SkinContext::new("mojang", Some("Notch".into()), None)).await, Err(SkinError::Disabled)));
        // forced on: active even in online mode
        let (on, _m, _d2) = service_cfg(SkinsConfig { enabled: Enabled::On, ..SkinsConfig::default() });
        on.set_online_mode(true);
        assert!(on.is_enabled());
        assert_eq!(on.effective().reason, "Active (forced on although online-mode is on)");
        // offline-mode server with auto: active, restores the player's own Mojang skin
        svc.set_online_mode(false);
        assert!(svc.is_enabled());
        assert!(svc.effective().reason.contains("online-mode is off"));
        assert_eq!(svc.on_login(ID, "Notch", None).await.unwrap().value, Some(tex("notch")));
        assert!(matches!(svc.on_join(ID, None), Some(ApplyPlan::Change { .. })));
    }

    #[test]
    fn enabled_accepts_bool_and_auto() {
        use crate::config::Enabled;
        for (j, want) in [
            (serde_json::json!(true), Enabled::On),
            (serde_json::json!(false), Enabled::Off),
            (serde_json::json!("auto"), Enabled::Auto),
            (serde_json::json!("AUTO"), Enabled::Auto),
        ] {
            assert_eq!(SkinsConfig::from_json(serde_json::json!({ "enabled": j })).unwrap().enabled, want);
        }
        assert!(SkinsConfig::from_json(serde_json::json!({"enabled": "on"})).is_err());
        assert!(SkinsConfig::from_json(serde_json::json!({"enabled": 1})).is_err());
        for (t, want) in
            [("enabled = true", Enabled::On), ("enabled = false", Enabled::Off), ("enabled = \"auto\"", Enabled::Auto), ("", Enabled::Auto)]
        {
            assert_eq!(SkinsConfig::from_toml_document(&format!("[skins]\n{t}\n")).unwrap().enabled, want, "{t}");
        }
        for e in [Enabled::On, Enabled::Off, Enabled::Auto] {
            let c = SkinsConfig { enabled: e, ..SkinsConfig::default() };
            assert_eq!(SkinsConfig::from_toml_document(&c.to_toml_section().unwrap()).unwrap().enabled, e);
            assert_eq!(SkinsConfig::from_json(c.to_json()).unwrap().enabled, e);
        }
        assert_eq!(SkinsConfig::default().to_json()["enabled"], "auto");
    }

    #[tokio::test]
    async fn disabled_service_is_inert_and_restores_originals() {
        let (svc, mojang, _d) = service();
        mojang.ok("Steve", Some(tex("steve")));
        let own = tex("own");
        // saved skin with a recorded original
        let v = SkinValue::from_context(&SkinContext::new("mojang", Some("Steve".into()), None), Some(tex("steve")))
            .with_original(Some(own.clone()));
        svc.store().set(ID, v, true).unwrap();
        let mut cfg = (*svc.config()).clone();
        cfg.enabled = crate::config::Enabled::Off;
        svc.reload(cfg).unwrap();
        assert!(!svc.is_enabled());
        assert_eq!(svc.on_login(ID, "Steve", None).await, None);
        assert_eq!(svc.on_join(ID, None), None);
        assert!(matches!(svc.fetch(&SkinContext::empty()).await, Err(SkinError::Disabled)));
        // turning it off gives an online player their own textures back, keeping the file
        match svc.on_disable(ID, Some(&tex("steve"))).unwrap() {
            ApplyPlan::Change { new_textures, .. } => assert_eq!(new_textures, Some(own)),
            other => panic!("{other:?}"),
        }
        assert!(svc.store().has_saved(ID));
    }

    #[tokio::test]
    async fn set_reset_and_clear() {
        let (svc, mojang, _d) = service();
        mojang.ok("Notch", Some(tex("notch")));
        let own = tex("own");
        // /skin set mojang Notch on an online player
        let value = svc.fetch(&SkinContext::new("mojang", Some("Notch".into()), None)).await.unwrap();
        let plan = svc.apply_online(ID, Some(&own), value, true).unwrap();
        assert!(plan.is_change());
        assert_eq!(svc.describe(ID).unwrap().skin.original_value, Some(own.clone()));
        // /skin clear
        let cleared = svc.fetch(&SkinContext::empty()).await.unwrap();
        match svc.apply_online(ID, Some(&tex("notch")), cleared, true).unwrap() {
            ApplyPlan::Change { new_textures, saved } => {
                assert_eq!(new_textures, None);
                assert_eq!(saved.original_value, None, "applySkin does not touch the stored original once saved");
            }
            other => panic!("{other:?}"),
        }
        // the store keeps the original from the first save
        assert_eq!(svc.store().get(ID).unwrap().original_value, Some(own.clone()));
        // /skin reset
        match svc.reset(ID, None).unwrap().unwrap() {
            ApplyPlan::Change { new_textures, .. } => assert_eq!(new_textures, Some(own)),
            ApplyPlan::Unchanged => panic!("expected the original to be restored"),
        }
        assert!(!svc.store().has_saved(ID));
        assert!(svc.reset(ID, None).unwrap().is_none(), "second reset reports no changes");
    }

    #[tokio::test]
    async fn offline_targets_are_saved_without_caching() {
        let (svc, mojang, _d) = service();
        mojang.ok("Notch", Some(tex("notch")));
        let value = svc.fetch(&SkinContext::new("mojang", Some("Notch".into()), None)).await.unwrap();
        assert!(svc.save_offline(ID, value.clone()).unwrap());
        assert!(!svc.save_offline(ID, value).unwrap(), "unchanged");
        assert_eq!(svc.store().cached_len(), 0);
        assert!(svc.describe(ID).is_some());
        assert_eq!(svc.list().len(), 1);
    }

    #[test]
    fn reload_validates_and_keeps_the_store() {
        let (svc, _m, _d) = service();
        let mut bad = SkinsConfig::default();
        bad.command.permission_level = 99;
        match svc.reload(bad) {
            Err(ReloadError::Invalid(errs)) => assert!(errs.iter().any(|e| e.field == "command.permission_level")),
            other => panic!("{other:?}"),
        }
        assert_eq!(svc.config().command.permission_level, 0, "failed reload leaves the config untouched");
    }

    #[test]
    fn new_builds_real_providers() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = ServiceDirs { server_dir: dir.path().into(), world_dir: dir.path().join("world") };
        // building the HTTP clients needs a runtime-free context; no network access happens here
        let svc = SkinService::new(SkinsConfig::default(), dirs).unwrap();
        let names = svc.providers().public_names();
        assert_eq!(names, vec!["mojang", "web"], "ely.by and collection are disabled by default");
        assert!(svc.providers().get("ely.by").is_some() && svc.providers().get("empty").is_some());
        assert_eq!(svc.store().dir(), dir.path().join("world").join("skinrestorer"));
        assert!(svc.parse_command("set mojang Notch").is_ok());
        assert!(svc.parse_command("set ely.by Notch").is_err());
    }

    #[tokio::test]
    async fn uploaded_png_is_validated_then_signed() {
        use crate::provider::mineskin::MineSkinClient;
        use axum::Router;
        use axum::routing::post;
        let ((mut reg, dirs, store), _m, _d) = service_parts();
        let base =
            crate::provider::mojang::tests::serve(Router::new().route(
                "/v2/queue",
                post(|| async { r#"{"success":true,"skin":{"texture":{"data":{"value":"dg==","signature":"cw=="}}}}"# }),
            ))
            .await;
        reg.set_mineskin(Arc::new(MineSkinClient::with_base(reqwest::Client::new(), "", std::time::Duration::from_secs(5), base)));
        let svc = SkinService::from_parts(SkinsConfig::default(), reg, store, dirs);
        let v = svc.sign_png(crate::png::test_png(64, 64), Some(SkinVariant::Slim)).await.unwrap();
        assert_eq!((v.provider.as_str(), v.variant), ("upload", Some(SkinVariant::Slim)));
        assert_eq!(v.value.unwrap().signature.as_deref(), Some("cw=="));
        assert!(matches!(svc.sign_png(crate::png::test_png(10, 10), None).await, Err(SkinError::InvalidArgument(_))));
        assert!(matches!(svc.sign_png(b"nope".to_vec(), None).await, Err(SkinError::InvalidArgument(_))));
    }

    fn service_parts() -> ((ProviderRegistry, ServiceDirs, SkinStore), Arc<Mock>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mojang = Mock::new("mojang", ParameterType::Username);
        let mut reg = ProviderRegistry::new();
        reg.register("mojang", mojang.clone(), true);
        let dirs = ServiceDirs { server_dir: dir.path().into(), world_dir: dir.path().join("world") };
        let store = SkinStore::new(dir.path().join("skins"));
        ((reg, dirs, store), mojang, dir)
    }

    #[test]
    fn details_decode_previews() {
        let skin = SkinValue::from_context(&SkinContext::empty(), Some(tex("http://textures.minecraft.net/texture/abc")));
        let d = SkinDetails::new(ID, skin);
        assert_eq!(d.textures.unwrap().skin_url.as_deref(), Some("http://textures.minecraft.net/texture/abc"));
        let json = serde_json::to_value(SkinDetails::new(ID, SkinValue::empty())).unwrap();
        assert_eq!(json["provider"], "empty");
        assert!(json.get("textures").is_none());
    }
}
