//! The decision logic of SkinRestorer as functions that can be tested without a server.
//!
//! * [`on_login`] — `ServerLoginPacketListenerImplMixin.waitForSkin`;
//! * [`plan_apply`] — `SkinService.applySkin(player, value, save)` minus the packet part;
//! * [`plan_reset`], [`refresh_context`] — `/skin reset` and `/skin refresh`.

use uuid::Uuid;

use crate::config::SkinsConfig;
use crate::error::SkinError;
use crate::property::{Property, skin_properties_equal};
use crate::provider::{ParameterType, ProviderRegistry};
use crate::store::SkinStore;
use crate::value::{SkinContext, SkinValue, UPLOAD_PROVIDER};

/// What [`on_login`] needs.
pub struct LoginEnv<'a> {
    /// Effective master switch (`config.enabled` resolved against the server's `online-mode`).
    pub active: bool,
    pub config: &'a SkinsConfig,
    pub store: &'a SkinStore,
    pub providers: &'a ProviderRegistry,
}

/// Ask the provider named in `ctx` (`SkinService.setSkinAsync` / `skinrestorer$fetchSkin`).
pub async fn fetch_value(providers: &ProviderRegistry, ctx: &SkinContext) -> Result<SkinValue, SkinError> {
    let provider = providers.get(&ctx.provider).ok_or_else(|| SkinError::UnknownProvider(ctx.provider.clone()))?;
    let property = provider.fetch(ctx.argument.as_deref().unwrap_or(""), ctx.variant).await?;
    Ok(SkinValue::from_context(ctx, property))
}

/// Login decision tree. Runs after authentication, before the player is admitted.
///
/// `current_textures` is the first `textures` property of the authenticated profile
/// (`None` for offline-mode players). Returns the skin saved for the player *after* the
/// decision (what the join step will apply), or `None` when nothing is saved.
///
/// 1. Saved skin exists → record the profile's own textures as `originalValue` (if it has
///    any); then, if `join.refresh_skin` and the saved provider is not in
///    `join.skip_refresh_providers`, re-fetch from the saved provider/argument/variant and save.
/// 2. Otherwise auto-fetch applies when `(no textures && auto_fetch.enabled)` or
///    `(has textures && auto_fetch.override_existing)`; each *username-type* provider in
///    `auto_fetch.providers` is tried with the player's name, the first success is saved.
/// 3. Fetch failures are logged and swallowed — the login continues with what the profile has.
///
/// Deviation from the mod: when auto-fetch overrides existing textures the profile's own
/// textures are recorded as `originalValue` so `/skin reset` can restore them (the mod loses them).
///
/// Never returns `Err` for provider failures; `Err` is reserved for a disabled service.
pub async fn on_login(
    env: &LoginEnv<'_>,
    uuid: Uuid,
    name: &str,
    current_textures: Option<&Property>,
) -> Result<Option<SkinValue>, SkinError> {
    let cfg = env.config;
    if !env.active {
        return Err(SkinError::Disabled);
    }
    let store = env.store;
    let original = current_textures;

    if store.has_saved(uuid) {
        if let Some(original) = original
            && let Some(saved) = store.get(uuid)
        {
            persist(store, uuid, saved.with_original(Some(original.clone())));
        }
        if cfg.join.refresh_skin
            && let Some(saved) = store.get(uuid)
            && saved.provider != UPLOAD_PROVIDER
            && !cfg.join.skip_refresh_providers.contains(&saved.provider)
        {
            let ctx = saved.context();
            fetch_and_save(env, uuid, name, &ctx, None).await;
        }
        return Ok(store.get(uuid));
    }

    let af = &cfg.join.auto_fetch;
    let should_fetch = (original.is_none() && af.enabled) || (original.is_some() && af.override_existing);
    if !should_fetch {
        return Ok(None);
    }
    for provider_name in &af.providers {
        let Some(provider) = env.providers.get(provider_name) else {
            tracing::warn!("skipping first join skin fetch for '{name}': provider '{provider_name}' is not registered");
            continue;
        };
        if provider.parameter_type() != ParameterType::Username {
            tracing::warn!("skipping first join skin fetch for '{name}': provider '{provider_name}' does not accept a username");
            continue;
        }
        let ctx = SkinContext::new(provider_name.clone(), Some(name.to_owned()), None);
        if fetch_and_save(env, uuid, name, &ctx, original.cloned()).await {
            break;
        }
    }
    Ok(store.get(uuid))
}

fn persist(store: &SkinStore, uuid: Uuid, value: SkinValue) {
    if let Err(e) = store.set(uuid, value, true) {
        tracing::error!("failed to save skin for {uuid}: {e}");
    }
}

async fn fetch_and_save(
    env: &LoginEnv<'_>,
    uuid: Uuid,
    name: &str,
    ctx: &SkinContext,
    original: Option<Property>,
) -> bool {
    tracing::debug!("fetching {name}'s skin from '{}'", ctx.provider);
    match fetch_value(env.providers, ctx).await {
        Ok(value) => {
            let value = if original.is_some() { value.with_original(original) } else { value };
            match env.store.set(uuid, value, true) {
                Ok(_) => true,
                Err(e) => {
                    tracing::error!("failed to save skin for {name}: {e}");
                    // The fetch itself succeeded; do not try further providers.
                    true
                }
            }
        }
        Err(e) => {
            tracing::warn!(
                "failed to fetch skin '{}:{}' for {name}: {e}",
                ctx.provider,
                ctx.argument.as_deref().unwrap_or("")
            );
            false
        }
    }
}

/// Result of [`plan_apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // short-lived value, boxing would only complicate callers
pub enum ApplyPlan {
    /// The profile already carries this skin: nothing to do (no packets either).
    Unchanged,
    /// Put `new_textures` into the profile (`None` removes `textures`) and, when the caller
    /// asked to save, persist `saved`.
    Change { new_textures: Option<Property>, saved: SkinValue },
}

impl ApplyPlan {
    pub fn is_change(&self) -> bool {
        matches!(self, ApplyPlan::Change { .. })
    }
}

/// `SkinService.applySkin(player, value, save)` without side effects.
///
/// * If nothing is saved yet for the player, the profile's current textures become the
///   value's `originalValue` (so `reset` can restore them);
/// * if the value's property equals the current one (ignoring `timestamp`) → [`ApplyPlan::Unchanged`].
pub fn plan_apply(has_saved: bool, current: Option<&Property>, value: SkinValue) -> ApplyPlan {
    let value = if has_saved { value } else { value.with_original(current.cloned()) };
    if skin_properties_equal(value.value.as_ref(), current) {
        return ApplyPlan::Unchanged;
    }
    ApplyPlan::Change { new_textures: value.value.clone(), saved: value }
}

/// `/skin reset`: the saved value is replaced by its original textures (applied with
/// `save = false`), and the saved file is deleted by the caller afterwards.
pub fn plan_reset(saved: &SkinValue) -> SkinValue {
    saved.clone().replace_value_with_original()
}

/// `/skin refresh` (`SkinCommand.refreshSubcommand`): which context to re-fetch and whether
/// to save the result. `None` = nothing to refresh.
///
/// * saved skin → its own provider/argument/variant, saved;
/// * no saved skin but the profile has textures → `mojang:<name>`, **not** saved.
pub fn refresh_context(saved: Option<&SkinValue>, profile_has_textures: bool, profile_name: &str) -> Option<(SkinContext, bool)> {
    match saved {
        Some(s) if s.provider == UPLOAD_PROVIDER => None,
        Some(s) => Some((s.context(), true)),
        None if profile_has_textures => {
            Some((SkinContext::new(crate::config::names::MOJANG, Some(profile_name.to_owned()), None), false))
        }
        None => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::property::encode_textures_json;
    use crate::provider::SkinProvider;
    use crate::value::SkinVariant;
    use async_trait::async_trait;
    use parking_lot::Mutex;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Arc;

    pub(crate) fn tex(url: &str) -> Property {
        Property::textures(
            encode_textures_json(&json!({"timestamp": 1, "textures": {"SKIN": {"url": url}}})),
            Some(format!("sig-{url}")),
        )
    }

    /// Scripted provider: `results[argument]` is the outcome; calls are recorded.
    pub(crate) struct Mock {
        pub name: &'static str,
        pub kind: ParameterType,
        pub results: Mutex<HashMap<String, Result<Option<Property>, String>>>,
        pub calls: Mutex<Vec<(String, Option<SkinVariant>)>>,
    }

    impl Mock {
        pub fn new(name: &'static str, kind: ParameterType) -> Arc<Self> {
            Arc::new(Self { name, kind, results: Mutex::new(HashMap::new()), calls: Mutex::new(Vec::new()) })
        }
        pub fn ok(&self, arg: &str, p: Option<Property>) {
            self.results.lock().insert(arg.into(), Ok(p));
        }
        pub fn fail(&self, arg: &str) {
            self.results.lock().insert(arg.into(), Err("boom".into()));
        }
        pub fn call_count(&self) -> usize {
            self.calls.lock().len()
        }
    }

    #[async_trait]
    impl SkinProvider for Mock {
        fn name(&self) -> &'static str {
            self.name
        }
        fn parameter_type(&self) -> ParameterType {
            self.kind
        }
        fn argument_name(&self) -> &'static str {
            "username"
        }
        fn has_variant_support(&self) -> bool {
            false
        }
        async fn fetch(&self, argument: &str, variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError> {
            self.calls.lock().push((argument.to_owned(), variant));
            match self.results.lock().get(argument) {
                Some(Ok(p)) => Ok(p.clone()),
                Some(Err(m)) => Err(SkinError::Http(m.clone())),
                None => Err(SkinError::NotFound("no such profile".into())),
            }
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        store: SkinStore,
        registry: ProviderRegistry,
        cfg: SkinsConfig,
        mojang: Arc<Mock>,
        ely: Arc<Mock>,
        web: Arc<Mock>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = SkinStore::new(dir.path());
            let mojang = Mock::new("mojang", ParameterType::Username);
            let ely = Mock::new("ely.by", ParameterType::Username);
            let web = Mock::new("web", ParameterType::Url);
            let mut registry = ProviderRegistry::new();
            registry.register("mojang", mojang.clone(), true);
            registry.register("ely.by", ely.clone(), true);
            registry.register("web", web.clone(), true);
            registry.register("empty", Arc::new(crate::provider::EmptyProvider), false);
            Self { _dir: dir, store, registry, cfg: SkinsConfig::default(), mojang, ely, web }
        }

        async fn login(&self, id: Uuid, name: &str, current: Option<&Property>) -> Result<Option<SkinValue>, SkinError> {
            let env = LoginEnv { active: self.cfg.enabled.is_active(false), config: &self.cfg, store: &self.store, providers: &self.registry };
            on_login(&env, id, name, current).await
        }
    }

    const ID: Uuid = Uuid::from_u128(0xabc);

    fn saved(provider: &str, arg: Option<&str>, value: Option<Property>, original: Option<Property>) -> SkinValue {
        SkinValue { provider: provider.into(), argument: arg.map(Into::into), variant: None, value, original_value: original }
    }

    // ---- no saved skin -------------------------------------------------------------------

    #[tokio::test]
    async fn auto_fetches_for_players_without_textures() {
        let f = Fixture::new();
        f.mojang.ok("Steve", Some(tex("mojang-steve")));
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.provider, "mojang");
        assert_eq!(got.argument.as_deref(), Some("Steve"));
        assert_eq!(got.value, Some(tex("mojang-steve")));
        assert_eq!(got.original_value, None);
        assert!(f.store.io().exists(ID), "persisted");
    }

    #[tokio::test]
    async fn leaves_players_with_textures_alone_by_default() {
        let f = Fixture::new();
        f.mojang.ok("Steve", Some(tex("mojang-steve")));
        let own = tex("own");
        assert_eq!(f.login(ID, "Steve", Some(&own)).await.unwrap(), None);
        assert_eq!(f.mojang.call_count(), 0);
        assert!(!f.store.has_saved(ID));
    }

    #[tokio::test]
    async fn auto_fetch_disabled_does_nothing() {
        let mut f = Fixture::new();
        f.cfg.join.auto_fetch.enabled = false;
        f.mojang.ok("Steve", Some(tex("x")));
        assert_eq!(f.login(ID, "Steve", None).await.unwrap(), None);
        assert_eq!(f.mojang.call_count(), 0);
    }

    #[tokio::test]
    async fn override_existing_replaces_and_remembers_the_original() {
        let mut f = Fixture::new();
        f.cfg.join.auto_fetch.override_existing = true;
        f.mojang.ok("Steve", Some(tex("mojang-steve")));
        let own = tex("own");
        let got = f.login(ID, "Steve", Some(&own)).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("mojang-steve")));
        assert_eq!(got.original_value, Some(own), "deviation from the mod: the original is kept for /skin reset");
    }

    #[tokio::test]
    async fn override_existing_alone_does_not_fetch_for_textureless_players_when_disabled() {
        let mut f = Fixture::new();
        f.cfg.join.auto_fetch.enabled = false;
        f.cfg.join.auto_fetch.override_existing = true;
        f.mojang.ok("Steve", Some(tex("m")));
        assert_eq!(f.login(ID, "Steve", None).await.unwrap(), None, "no textures && !enabled => no fetch");
        assert!(f.login(ID, "Steve", Some(&tex("own"))).await.unwrap().is_some(), "has textures && override => fetch");
    }

    #[tokio::test]
    async fn first_successful_provider_wins_and_failures_fall_through() {
        let mut f = Fixture::new();
        f.cfg.join.auto_fetch.providers = vec!["mojang".into(), "ely.by".into()];
        f.mojang.fail("Steve");
        f.ely.ok("Steve", Some(tex("ely-steve")));
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.provider, "ely.by");
        assert_eq!((f.mojang.call_count(), f.ely.call_count()), (1, 1));

        // first success short-circuits
        let id2 = Uuid::from_u128(2);
        f.mojang.ok("Alex", Some(tex("mojang-alex")));
        f.ely.ok("Alex", Some(tex("ely-alex")));
        let got = f.login(id2, "Alex", None).await.unwrap().unwrap();
        assert_eq!(got.provider, "mojang");
        assert_eq!(f.ely.call_count(), 1);
    }

    #[tokio::test]
    async fn unregistered_and_non_username_providers_are_skipped() {
        let mut f = Fixture::new();
        f.cfg.join.auto_fetch.providers = vec!["nope".into(), "web".into(), "mojang".into()];
        f.mojang.ok("Steve", Some(tex("m")));
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.provider, "mojang");
        assert_eq!(f.web.call_count(), 0, "URL provider is never called with a username");
    }

    #[tokio::test]
    async fn all_failures_continue_the_login_without_a_saved_skin() {
        let f = Fixture::new();
        f.mojang.fail("Steve");
        assert_eq!(f.login(ID, "Steve", None).await.unwrap(), None);
        assert!(!f.store.has_saved(ID));
    }

    #[tokio::test]
    async fn provider_with_no_skin_saves_an_empty_value() {
        let f = Fixture::new();
        f.mojang.ok("Steve", None);
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, None);
        assert!(f.store.has_saved(ID));
    }

    // ---- saved skin ------------------------------------------------------------------------

    #[tokio::test]
    async fn saved_skin_records_original_and_refreshes() {
        let f = Fixture::new();
        f.store.set(ID, saved("mojang", Some("Steve"), Some(tex("old")), None), true).unwrap();
        f.mojang.ok("Steve", Some(tex("new")));
        let own = tex("own");
        let got = f.login(ID, "Steve", Some(&own)).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("new")), "refreshed");
        assert_eq!(got.original_value, Some(own), "profile's own textures recorded");
        assert_eq!(f.mojang.call_count(), 1);
    }

    #[tokio::test]
    async fn saved_skin_without_profile_textures_keeps_existing_original() {
        let f = Fixture::new();
        let orig = tex("orig");
        f.store.set(ID, saved("mojang", Some("Steve"), Some(tex("old")), Some(orig.clone())), true).unwrap();
        f.mojang.ok("Steve", Some(tex("new")));
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.original_value, Some(orig));
    }

    #[tokio::test]
    async fn refresh_disabled_keeps_the_saved_value() {
        let mut f = Fixture::new();
        f.cfg.join.refresh_skin = false;
        f.store.set(ID, saved("mojang", Some("Steve"), Some(tex("old")), None), true).unwrap();
        f.mojang.ok("Steve", Some(tex("new")));
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("old")));
        assert_eq!(f.mojang.call_count(), 0);
    }

    #[tokio::test]
    async fn skip_refresh_providers_are_honoured() {
        let mut f = Fixture::new();
        f.cfg.join.skip_refresh_providers = vec!["web".into()];
        let mut v = saved("web", Some("https://x/a.png"), Some(tex("old")), None);
        v.variant = Some(SkinVariant::Slim);
        f.store.set(ID, v, true).unwrap();
        f.web.ok("https://x/a.png", Some(tex("new")));
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("old")));
        assert_eq!(f.web.call_count(), 0);
    }

    #[tokio::test]
    async fn refresh_uses_the_saved_argument_and_variant() {
        let f = Fixture::new();
        let mut v = saved("web", Some("https://x/a.png"), Some(tex("old")), None);
        v.variant = Some(SkinVariant::Slim);
        f.store.set(ID, v, true).unwrap();
        f.web.ok("https://x/a.png", Some(tex("new")));
        let got = f.login(ID, "Whoever", None).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("new")));
        assert_eq!(f.web.calls.lock()[0], ("https://x/a.png".to_string(), Some(SkinVariant::Slim)));
    }

    #[tokio::test]
    async fn uploaded_skins_are_never_refreshed() {
        let f = Fixture::new();
        f.store.set(ID, saved(UPLOAD_PROVIDER, None, Some(tex("up")), None), true).unwrap();
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("up")));
        assert_eq!(refresh_context(Some(&got), true, "Steve"), None);
    }

    #[tokio::test]
    async fn refresh_failure_keeps_the_old_skin() {
        let f = Fixture::new();
        f.store.set(ID, saved("mojang", Some("Steve"), Some(tex("old")), None), true).unwrap();
        f.mojang.fail("Steve");
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("old")));
    }

    #[tokio::test]
    async fn saved_skin_blocks_auto_fetch_even_with_override() {
        let mut f = Fixture::new();
        f.cfg.join.auto_fetch.override_existing = true;
        f.cfg.join.refresh_skin = false;
        f.store.set(ID, saved("web", Some("u"), Some(tex("chosen")), None), true).unwrap();
        f.mojang.ok("Steve", Some(tex("mojang")));
        let got = f.login(ID, "Steve", Some(&tex("own"))).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("chosen")));
        assert_eq!(f.mojang.call_count(), 0);
    }

    #[tokio::test]
    async fn unregistered_saved_provider_is_tolerated() {
        let f = Fixture::new();
        f.store.set(ID, saved("custom-removed", Some("x"), Some(tex("old")), None), true).unwrap();
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, Some(tex("old")));
    }

    #[tokio::test]
    async fn empty_provider_refresh_clears_the_value() {
        let f = Fixture::new();
        f.store.set(ID, saved("empty", None, Some(tex("stale")), None), true).unwrap();
        let got = f.login(ID, "Steve", None).await.unwrap().unwrap();
        assert_eq!(got.value, None);
    }

    #[tokio::test]
    async fn disabled_service_does_not_touch_anything() {
        let mut f = Fixture::new();
        f.cfg.enabled = crate::config::Enabled::Off;
        f.mojang.ok("Steve", Some(tex("m")));
        assert!(matches!(f.login(ID, "Steve", None).await, Err(SkinError::Disabled)));
        assert_eq!(f.mojang.call_count(), 0);
        assert!(!f.store.io().exists(ID));
    }

    // ---- apply / reset / refresh --------------------------------------------------------------

    #[test]
    fn apply_records_original_only_for_first_save() {
        let own = tex("own");
        let v = saved("mojang", Some("X"), Some(tex("x")), None);
        match plan_apply(false, Some(&own), v.clone()) {
            ApplyPlan::Change { new_textures, saved } => {
                assert_eq!(new_textures, Some(tex("x")));
                assert_eq!(saved.original_value, Some(own.clone()));
            }
            other => panic!("{other:?}"),
        }
        // already saved: original is not overwritten by the (already replaced) profile textures
        match plan_apply(true, Some(&tex("x")), v.clone().with_original(Some(own.clone()))) {
            ApplyPlan::Unchanged => {}
            other => panic!("{other:?}"),
        }
        match plan_apply(true, Some(&own), v.clone()) {
            ApplyPlan::Change { saved, .. } => assert_eq!(saved.original_value, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn apply_is_a_no_op_when_the_profile_already_has_the_skin() {
        let cur = tex("same");
        let mut equal = cur.clone();
        equal.value = encode_textures_json(&json!({"timestamp": 99, "textures": {"SKIN": {"url": "same"}}}));
        let v = saved("mojang", Some("X"), Some(equal), None);
        assert_eq!(plan_apply(false, Some(&cur), v), ApplyPlan::Unchanged);
        assert_eq!(plan_apply(false, None, saved("empty", None, None, None)), ApplyPlan::Unchanged);
    }

    #[test]
    fn apply_can_remove_textures() {
        let cur = tex("cur");
        match plan_apply(true, Some(&cur), SkinValue::empty()) {
            ApplyPlan::Change { new_textures, .. } => assert_eq!(new_textures, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reset_restores_the_original_value() {
        let orig = tex("orig");
        let s = saved("web", Some("u"), Some(tex("custom")), Some(orig.clone()));
        let r = plan_reset(&s);
        assert_eq!(r.value, Some(orig));
        // no original => textures removed
        assert_eq!(plan_reset(&saved("web", Some("u"), Some(tex("c")), None)).value, None);
    }

    #[test]
    fn refresh_context_rules() {
        let s = saved("web", Some("u"), None, None);
        assert_eq!(refresh_context(Some(&s), true, "N"), Some((s.context(), true)));
        let (ctx, save) = refresh_context(None, true, "Notch").unwrap();
        assert_eq!((ctx.provider.as_str(), ctx.argument.as_deref(), save), ("mojang", Some("Notch"), false));
        assert_eq!(refresh_context(None, false, "Notch"), None);
    }

    #[tokio::test]
    async fn fetch_value_reports_unknown_providers() {
        let f = Fixture::new();
        let e = fetch_value(&f.registry, &SkinContext::new("nope", None, None)).await.unwrap_err();
        assert!(matches!(e, SkinError::UnknownProvider(n) if n == "nope"));
        let v = fetch_value(&f.registry, &SkinContext::empty()).await.unwrap();
        assert_eq!(v.value, None);
        assert_eq!(v.provider, "empty");
    }
}
