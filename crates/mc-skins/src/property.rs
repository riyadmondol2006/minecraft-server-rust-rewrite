//! `Property` (authlib's signed profile property) and helpers for the `textures` property.

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::value::SkinVariant;

/// Property name holding the skin/cape textures.
pub const TEXTURES_KEY: &str = "textures";

/// Largest `textures` value we are willing to decode (real values are ~0.5-2 KiB).
const MAX_TEXTURES_VALUE_LEN: usize = 64 * 1024;

/// authlib `Property`: `{"name","value","signature"}`; `signature` is omitted when absent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Property {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl Property {
    pub fn new(name: impl Into<String>, value: impl Into<String>, signature: Option<String>) -> Self {
        Self { name: name.into(), value: value.into(), signature }
    }

    /// A `textures` property.
    pub fn textures(value: impl Into<String>, signature: Option<String>) -> Self {
        Self::new(TEXTURES_KEY, value, signature)
    }
}

/// First `textures` property of a profile's property list (vanilla `PlayerUtils.getPlayerSkin`).
pub fn first_textures(properties: &[Property]) -> Option<&Property> {
    properties.iter().find(|p| p.name == TEXTURES_KEY)
}

/// Replace every `textures` property by `skin` (or remove them when `None`)
/// — `PlayerUtils.applyRestoredSkin`. Other properties keep their order.
pub fn replace_textures(properties: &mut Vec<Property>, skin: Option<Property>) {
    properties.retain(|p| p.name != TEXTURES_KEY);
    if let Some(skin) = skin {
        properties.push(skin);
    }
}

/// Java's `Base64.getDecoder()` accepts missing padding; mirror that.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Decode a textures property value (base64 → JSON). `None` when it is not valid.
pub fn decode_textures_json(value: &str) -> Option<Value> {
    if value.len() > MAX_TEXTURES_VALUE_LEN {
        return None;
    }
    let bytes = LENIENT.decode(value.trim()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Everything the panel needs to preview a skin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TexturesInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_url: Option<String>,
    /// `classic` unless the texture metadata says `slim`.
    pub model: SkinVariant,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cape_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    /// `timestamp` field (milliseconds since the epoch) when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<i64>,
}

/// Decode a `textures` property to skin URL / cape URL / model for previews.
///
/// Returns `None` when the value is not base64 JSON. A profile without a `SKIN`
/// texture yields `skin_url: None` (the client then shows the default skin).
pub fn decode_textures(property: &Property) -> Option<TexturesInfo> {
    let json = decode_textures_json(&property.value)?;
    let obj = json.as_object()?;
    let textures = obj.get("textures").and_then(Value::as_object);
    let skin = textures.and_then(|t| t.get("SKIN")).and_then(Value::as_object);
    let skin_url = skin.and_then(|s| s.get("url")).and_then(Value::as_str).map(str::to_owned);
    let model = match skin
        .and_then(|s| s.get("metadata"))
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
    {
        Some("slim") => SkinVariant::Slim,
        _ => SkinVariant::Classic,
    };
    let cape_url = textures
        .and_then(|t| t.get("CAPE"))
        .and_then(|c| c.get("url"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(TexturesInfo {
        skin_url,
        model,
        cape_url,
        profile_id: obj.get("profileId").and_then(Value::as_str).map(str::to_owned),
        profile_name: obj.get("profileName").and_then(Value::as_str).map(str::to_owned),
        timestamp: obj.get("timestamp").and_then(Value::as_i64),
    })
}

/// `(skin url, variant)` of a textures property — `PlayerUtils.getSkinUrl`.
pub fn skin_url_and_variant(property: &Property) -> Option<(String, SkinVariant)> {
    let info = decode_textures(property)?;
    Some((info.skin_url?, info.model))
}

/// Decoded JSON with the volatile `timestamp` removed (`JsonUtils.skinPropertyToJson`).
fn comparable_json(property: &Property) -> Option<Value> {
    let mut json = decode_textures_json(&property.value)?;
    if let Some(obj) = json.as_object_mut() {
        obj.remove("timestamp");
    }
    Some(json)
}

/// `PlayerUtils.areSkinPropertiesEquals`: equal properties, or equal decoded
/// texture JSON ignoring `timestamp` (the signature is not compared in that case).
pub fn skin_properties_equal(x: Option<&Property>, y: Option<&Property>) -> bool {
    match (x, y) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            if x == y {
                return true;
            }
            match (comparable_json(x), comparable_json(y)) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            }
        }
        _ => false,
    }
}

/// Encode a textures JSON document (test helper / collection files).
pub fn encode_textures_json(value: &Value) -> String {
    general_purpose::STANDARD.encode(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prop(json: Value, sig: Option<&str>) -> Property {
        Property::textures(encode_textures_json(&json), sig.map(str::to_owned))
    }

    #[test]
    fn serde_matches_authlib_layout() {
        let p = Property::textures("abc=", Some("sig=".into()));
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"name":"textures","value":"abc=","signature":"sig="}"#
        );
        let unsigned = Property::textures("abc=", None);
        assert_eq!(serde_json::to_string(&unsigned).unwrap(), r#"{"name":"textures","value":"abc="}"#);
        let back: Property = serde_json::from_str(r#"{"name":"textures","value":"v"}"#).unwrap();
        assert_eq!(back.signature, None);
    }

    #[test]
    fn decodes_skin_cape_and_model() {
        let p = prop(
            json!({"timestamp": 5, "profileId": "abc", "profileName": "Notch", "textures": {
                "SKIN": {"url": "http://textures.minecraft.net/texture/aa", "metadata": {"model": "slim"}},
                "CAPE": {"url": "http://textures.minecraft.net/texture/bb"}}}),
            Some("s"),
        );
        let info = decode_textures(&p).unwrap();
        assert_eq!(info.skin_url.as_deref(), Some("http://textures.minecraft.net/texture/aa"));
        assert_eq!(info.model, SkinVariant::Slim);
        assert_eq!(info.cape_url.as_deref(), Some("http://textures.minecraft.net/texture/bb"));
        assert_eq!(info.profile_name.as_deref(), Some("Notch"));
        assert_eq!(info.timestamp, Some(5));
    }

    #[test]
    fn classic_is_default_and_garbage_is_none() {
        let p = prop(json!({"textures": {"SKIN": {"url": "http://x/y"}}}), None);
        assert_eq!(decode_textures(&p).unwrap().model, SkinVariant::Classic);
        assert!(decode_textures(&Property::textures("!!!notbase64", None)).is_none());
        let no_skin = prop(json!({"textures": {}}), None);
        assert_eq!(decode_textures(&no_skin).unwrap().skin_url, None);
        assert!(skin_url_and_variant(&no_skin).is_none());
    }

    #[test]
    fn java_decoder_accepts_missing_padding() {
        let json = json!({"textures": {}});
        let padded = encode_textures_json(&json);
        let unpadded = padded.trim_end_matches('=').to_owned();
        assert!(decode_textures_json(&unpadded).is_some());
    }

    #[test]
    fn equality_ignores_timestamp_and_signature_when_json_matches() {
        let a = prop(json!({"timestamp": 1, "textures": {"SKIN": {"url": "u"}}}), Some("a"));
        let b = prop(json!({"timestamp": 2, "textures": {"SKIN": {"url": "u"}}}), Some("b"));
        let c = prop(json!({"timestamp": 2, "textures": {"SKIN": {"url": "other"}}}), Some("b"));
        assert!(skin_properties_equal(Some(&a), Some(&b)));
        assert!(!skin_properties_equal(Some(&a), Some(&c)));
        assert!(skin_properties_equal(None, None));
        assert!(!skin_properties_equal(Some(&a), None));
        let bad1 = Property::textures("@@", None);
        let bad2 = Property::textures("##", None);
        assert!(!skin_properties_equal(Some(&bad1), Some(&bad2)));
        assert!(skin_properties_equal(Some(&bad1), Some(&bad1.clone())));
    }

    #[test]
    fn replace_textures_keeps_other_properties() {
        let mut props = vec![
            Property::new("other", "x", None),
            Property::textures("old", None),
            Property::textures("old2", None),
        ];
        replace_textures(&mut props, Some(Property::textures("new", Some("s".into()))));
        assert_eq!(props.len(), 2);
        assert_eq!(first_textures(&props).unwrap().value, "new");
        replace_textures(&mut props, None);
        assert_eq!(props, vec![Property::new("other", "x", None)]);
    }
}
