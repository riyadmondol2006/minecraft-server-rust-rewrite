//! `ely.by`: `GET skinsystem.ely.by/textures/signed/{name}?unsigned=false`.
//!
//! **Caveat:** the returned property is signed with Ely.by's key and points at `ely.by`
//! texture URLs; vanilla clients only accept Mojang-signed textures from Mojang domains and
//! will silently show the default skin. Disabled by default; kept for authlib-injector setups.

use async_trait::async_trait;
use reqwest::Client;

use super::mojang::urlencode;
use super::profile::{MAX_PROFILE_BYTES, ProfileWithProperties};
use super::{ParameterType, SkinProvider, is_valid_player_name};
use crate::cache::{Backoff, Found, MAX_CACHE_SIZE, TtlCache};
use crate::config::{CacheConfig, names};
use crate::error::SkinError;
use crate::http::{read_limited, retry_after, status_error};
use crate::property::Property;
use crate::value::SkinVariant;

pub struct ElyByProvider {
    client: Client,
    base: String,
    cache: TtlCache<String, Found<Option<Property>>>,
    backoff: Backoff,
}

impl ElyByProvider {
    pub fn new(client: Client, cache: CacheConfig) -> Self {
        Self::with_base(client, cache, "https://skinsystem.ely.by".into())
    }

    pub fn with_base(client: Client, cache: CacheConfig, base: String) -> Self {
        Self { client, base, cache: TtlCache::new(cache.ttl(), MAX_CACHE_SIZE), backoff: Backoff::default() }
    }

    async fn load(&self, name: &str) -> Result<Found<Option<Property>>, SkinError> {
        self.backoff.check(&self.base)?;
        let url = format!("{}/textures/signed/{}?unsigned=false", self.base, urlencode(name));
        let resp = self.client.get(&url).send().await.map_err(SkinError::from_reqwest)?;
        let status = resp.status();
        if status == reqwest::StatusCode::NO_CONTENT || status == reqwest::StatusCode::NOT_FOUND {
            return Ok(Found::Missing);
        }
        if !status.is_success() {
            let e = status_error(status, retry_after(resp.headers()));
            self.backoff.note(&self.base, &e);
            return Err(e);
        }
        let body = read_limited(resp, MAX_PROFILE_BYTES).await?;
        let profile: ProfileWithProperties =
            serde_json::from_slice(&body).map_err(|e| SkinError::Http(format!("unparsable response: {e}")))?;
        Ok(Found::Yes(profile.textures()))
    }
}

#[async_trait]
impl SkinProvider for ElyByProvider {
    fn name(&self) -> &'static str {
        names::ELY_BY
    }
    fn parameter_type(&self) -> ParameterType {
        ParameterType::Username
    }
    fn argument_name(&self) -> &'static str {
        "username"
    }
    fn has_variant_support(&self) -> bool {
        false
    }

    async fn fetch(&self, argument: &str, _variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError> {
        if !is_valid_player_name(argument) {
            return Err(SkinError::InvalidArgument("invalid username".into()));
        }
        match self.cache.get_or_load(argument.to_ascii_lowercase(), || self.load(argument)).await? {
            Found::Yes(textures) => Ok(textures),
            Found::Missing => Err(SkinError::NotFound(format!("no profile with name {argument}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::mojang::tests::serve;
    use axum::Router;
    use axum::extract::{Path, RawQuery};
    use axum::http::StatusCode as S;
    use axum::routing::get;

    #[tokio::test]
    async fn fetches_signed_textures() {
        let app = Router::new().route(
            "/textures/signed/{name}",
            get(|Path(name): Path<String>, RawQuery(q): RawQuery| async move {
                assert_eq!(q.as_deref(), Some("unsigned=false"));
                if name == "Ely" {
                    (S::OK, r#"{"id":"x","name":"Ely","properties":[{"name":"textures","value":"dg==","signature":"cw=="}]}"#.to_string())
                } else {
                    (S::NO_CONTENT, String::new())
                }
            }),
        );
        let base = serve(app).await;
        let p = ElyByProvider::with_base(Client::new(), CacheConfig::default(), base);
        let got = p.fetch("Ely", None).await.unwrap().unwrap();
        assert_eq!(got.signature.as_deref(), Some("cw=="));
        assert!(matches!(p.fetch("Missing", None).await, Err(SkinError::NotFound(_))));
        assert!(matches!(p.fetch("bad name", None).await, Err(SkinError::InvalidArgument(_))));
    }
}
