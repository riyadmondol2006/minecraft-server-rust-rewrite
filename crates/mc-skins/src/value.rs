//! `SkinValue`, `SkinVariant`, `SkinContext` — the unit that is saved per player.

use serde::{Deserialize, Serialize};

use crate::property::Property;

/// Provider name of the "empty" provider (removes the skin).
pub const EMPTY_PROVIDER: &str = "empty";
/// Provider name recorded for skins signed from an uploaded PNG; there is no source to
/// re-fetch from, so these are never refreshed on join.
pub const UPLOAD_PROVIDER: &str = "upload";

/// Skin model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkinVariant {
    Classic,
    Slim,
}

impl SkinVariant {
    /// Lower-case name used in commands, RPC and the MineSkin API.
    pub fn as_str(self) -> &'static str {
        match self {
            SkinVariant::Classic => "classic",
            SkinVariant::Slim => "slim",
        }
    }

    /// Case-insensitive parse of `classic` / `slim`.
    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("classic") {
            Some(Self::Classic)
        } else if s.eq_ignore_ascii_case("slim") {
            Some(Self::Slim)
        } else {
            None
        }
    }

    /// Gson writes the Java enum constant name (`SkinRestorer` has no `@SerializedName`).
    pub(crate) fn java_name(self) -> &'static str {
        match self {
            SkinVariant::Classic => "CLASSIC",
            SkinVariant::Slim => "SLIM",
        }
    }
}

impl std::fmt::Display for SkinVariant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which provider to ask, with which argument (`SkinProviderContext`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SkinContext {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<SkinVariant>,
}

impl SkinContext {
    pub fn new(provider: impl Into<String>, argument: Option<String>, variant: Option<SkinVariant>) -> Self {
        Self { provider: provider.into(), argument, variant }
    }

    /// The context behind `/skin clear`.
    pub fn empty() -> Self {
        Self::new(EMPTY_PROVIDER, None, None)
    }
}

/// What is stored per player (`<uuid>.json`): where the skin came from, the signed
/// property to put into the profile, and the profile's own skin before we touched it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinValue {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<SkinVariant>,
    /// `None` = "no textures" (the client shows the default Steve/Alex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Property>,
    /// The player's own textures before the first restore; what `reset` brings back.
    #[serde(default, rename = "originalValue", skip_serializing_if = "Option::is_none")]
    pub original_value: Option<Property>,
}

impl SkinValue {
    /// `SkinValue.EMPTY`.
    pub fn empty() -> Self {
        Self { provider: EMPTY_PROVIDER.into(), argument: None, variant: None, value: None, original_value: None }
    }

    /// `SkinValue.fromProviderContextWithValue`.
    pub fn from_context(ctx: &SkinContext, value: Option<Property>) -> Self {
        Self {
            provider: ctx.provider.clone(),
            argument: ctx.argument.clone(),
            variant: ctx.variant,
            value,
            original_value: None,
        }
    }

    /// `SkinValue.toProviderContext`.
    pub fn context(&self) -> SkinContext {
        SkinContext::new(self.provider.clone(), self.argument.clone(), self.variant)
    }

    /// `SkinValue.setOriginalValue`.
    #[must_use]
    pub fn with_original(mut self, original: Option<Property>) -> Self {
        self.original_value = original;
        self
    }

    /// `SkinValue.replaceValueWithOriginal`: the value becomes the original textures.
    #[must_use]
    pub fn replace_value_with_original(mut self) -> Self {
        self.value = self.original_value.clone();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_parse_and_names() {
        assert_eq!(SkinVariant::parse("SLIM"), Some(SkinVariant::Slim));
        assert_eq!(SkinVariant::parse("Classic"), Some(SkinVariant::Classic));
        assert_eq!(SkinVariant::parse("auto"), None);
        assert_eq!(SkinVariant::Slim.java_name(), "SLIM");
        assert_eq!(SkinVariant::Slim.to_string(), "slim");
    }

    #[test]
    fn reset_value_is_original() {
        let o = Property::textures("o", None);
        let v = SkinValue::from_context(&SkinContext::new("mojang", Some("x".into()), None), Some(Property::textures("n", None)))
            .with_original(Some(o.clone()));
        let r = v.replace_value_with_original();
        assert_eq!(r.value, Some(o.clone()));
        assert_eq!(r.original_value, Some(o));
    }

    #[test]
    fn rpc_json_uses_camel_original_value() {
        let v = SkinValue::empty().with_original(Some(Property::textures("o", None)));
        let s = serde_json::to_value(&v).unwrap();
        assert!(s.get("originalValue").is_some());
        assert!(s.get("value").is_none());
    }
}
