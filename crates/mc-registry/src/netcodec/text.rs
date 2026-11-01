//! `ComponentSerialization.CODEC` (JSON text component -> NBT), 26.3.
//!
//! Supported: literal, translatable (with args/fallback), keybind, score, selector, `extra`,
//! array form, and styles (color, shadow_color, bold/italic/underlined/strikethrough/obfuscated,
//! insertion, font). `nbt`/`object` contents and click/hover events are refused explicitly.
use super::{err, normalize_id};
use crate::data::{Error, Result};
use mc_nbt::{Compound, Tag};
use serde_json::{Map, Value};

const NAMED_COLORS: [(&str, u32); 16] = [
    ("black", 0x000000),
    ("dark_blue", 0x0000AA),
    ("dark_green", 0x00AA00),
    ("dark_aqua", 0x00AAAA),
    ("dark_red", 0xAA0000),
    ("dark_purple", 0xAA00AA),
    ("gold", 0xFFAA00),
    ("gray", 0xAAAAAA),
    ("dark_gray", 0x555555),
    ("blue", 0x5555FF),
    ("green", 0x55FF55),
    ("aqua", 0x55FFFF),
    ("red", 0xFF5555),
    ("light_purple", 0xFF55FF),
    ("yellow", 0xFFFF55),
    ("white", 0xFFFFFF),
];

#[derive(Clone, Debug, PartialEq)]
enum Contents {
    Text(String),
    Translatable { key: String, fallback: Option<String>, args: Vec<Tag> },
    Keybind(String),
    Score { name: String, objective: String },
    Selector { selector: String, separator: Option<Box<Comp>> },
}

#[derive(Clone, Debug, PartialEq)]
struct Comp {
    contents: Contents,
    extra: Vec<Comp>,
    style: Compound,
}

fn as_str<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str)
}

fn parse(v: &Value) -> Result<Comp> {
    match v {
        Value::String(s) => Ok(Comp { contents: Contents::Text(s.clone()), extra: vec![], style: Compound::new() }),
        Value::Array(a) => {
            let mut it = a.iter();
            let mut first = parse(it.next().ok_or_else(|| Error("empty text component list".into()))?)?;
            for e in it {
                first.extra.push(parse(e)?);
            }
            Ok(first)
        }
        Value::Object(o) => {
            let contents = parse_contents(o)?;
            let extra = match o.get("extra") {
                None | Some(Value::Null) => vec![],
                Some(Value::Array(a)) if a.is_empty() => return err("extra must not be empty"),
                Some(Value::Array(a)) => a.iter().map(parse).collect::<Result<Vec<_>>>()?,
                Some(_) => return err("extra must be a list"),
            };
            Ok(Comp { contents, extra, style: parse_style(o)? })
        }
        _ => err(format!("invalid text component {v}")),
    }
}

fn parse_contents(o: &Map<String, Value>) -> Result<Contents> {
    // typed: the "type" field selects; fuzzy: the first content codec whose required keys exist
    let ty = match o.get("type") {
        Some(Value::String(t)) => Some(normalize_id(t)?.trim_start_matches("minecraft:").to_string()),
        Some(_) => return err("text component type must be a string"),
        None => None,
    };
    let kinds: &[&str] = &["text", "translatable", "keybind", "score", "selector", "nbt", "object"];
    let pick = match &ty {
        Some(t) => kinds.iter().find(|k| *k == t).copied().ok_or_else(|| Error(format!("unknown text type {t}")))?,
        None => ["text", "translatable", "keybind", "score", "selector", "nbt", "object"]
            .into_iter()
            .find(|k| match *k {
                "text" => o.contains_key("text"),
                "translatable" => o.contains_key("translate"),
                "keybind" => o.contains_key("keybind"),
                "score" => o.get("score").is_some_and(|s| s.get("name").is_some() && s.get("objective").is_some()),
                "selector" => o.contains_key("selector"),
                "nbt" => o.contains_key("nbt"),
                _ => false,
            })
            .ok_or_else(|| Error("No matching codec found".into()))?,
    };
    Ok(match pick {
        "text" => Contents::Text(as_str(o, "text").ok_or_else(|| Error("text component without text".into()))?.to_string()),
        "translatable" => {
            let key = as_str(o, "translate").ok_or_else(|| Error("missing translate".into()))?.to_string();
            let fallback = as_str(o, "fallback").map(str::to_string);
            let args = match o.get("with") {
                None | Some(Value::Null) => vec![],
                Some(Value::Array(a)) => a.iter().map(arg).collect::<Result<Vec<_>>>()?,
                Some(_) => return err("with must be a list"),
            };
            Contents::Translatable { key, fallback, args }
        }
        "keybind" => Contents::Keybind(as_str(o, "keybind").ok_or_else(|| Error("missing keybind".into()))?.to_string()),
        "score" => {
            let s = o
                .get("score")
                .and_then(Value::as_object)
                .ok_or_else(|| Error("score must be an object".into()))?;
            Contents::Score {
                name: as_str(s, "name").ok_or_else(|| Error("score.name".into()))?.to_string(),
                objective: as_str(s, "objective").ok_or_else(|| Error("score.objective".into()))?.to_string(),
            }
        }
        "selector" => Contents::Selector {
            selector: as_str(o, "selector").ok_or_else(|| Error("missing selector".into()))?.to_string(),
            separator: o.get("separator").filter(|s| !s.is_null()).map(|s| parse(s).map(Box::new)).transpose()?,
        },
        other => return err(format!("unsupported: text component contents {other}")),
    })
}

/// `TranslatableContents.ARG_CODEC`: primitives go through `ExtraCodecs.JAVA` (JSON -> NBT
/// narrowing), components collapse to a string when plain.
fn arg(v: &Value) -> Result<Tag> {
    match v {
        Value::String(_) | Value::Bool(_) | Value::Number(_) => super::json_to_nbt(v),
        other => Ok(to_tag(&parse(other)?)?),
    }
}

fn parse_style(o: &Map<String, Value>) -> Result<Compound> {
    let mut s = Compound::new();
    if let Some(c) = o.get("color").filter(|c| !c.is_null()) {
        let c = c.as_str().ok_or_else(|| Error("color must be a string".into()))?;
        s.insert("color".into(), Tag::String(color(c)?));
    }
    if let Some(c) = o.get("shadow_color").filter(|c| !c.is_null()) {
        s.insert("shadow_color".into(), Tag::Int(argb(c)?));
    }
    for k in ["bold", "italic", "underlined", "strikethrough", "obfuscated"] {
        if let Some(b) = o.get(k).filter(|b| !b.is_null()) {
            let b = match b {
                Value::Bool(b) => *b,
                Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
                _ => return err(format!("{k} must be a boolean")),
            };
            s.insert(k.into(), Tag::Byte(b as i8));
        }
    }
    if o.get("click_event").is_some_and(|v| !v.is_null()) || o.get("hover_event").is_some_and(|v| !v.is_null()) {
        return err("unsupported: click/hover events in text components");
    }
    if let Some(i) = o.get("insertion").filter(|i| !i.is_null()) {
        s.insert("insertion".into(), Tag::String(i.as_str().ok_or_else(|| Error("insertion must be a string".into()))?.to_string()));
    }
    if let Some(f) = o.get("font").filter(|f| !f.is_null()) {
        let f = f.as_str().ok_or_else(|| Error("unsupported: object font descriptions".into()))?;
        s.insert("font".into(), Tag::String(normalize_id(f)?));
    }
    Ok(s)
}

/// `TextColor.CODEC`: named colors by name, anything else as upper-case `#RRGGBB`.
fn color(c: &str) -> Result<String> {
    if let Some(hex) = c.strip_prefix('#') {
        if hex.len() == 6
            && let Ok(rgb) = u32::from_str_radix(hex, 16) {
                // parseColor -> TextColor.fromRgb; a value equal to a named color keeps the raw rgb form
                return Ok(format!("#{rgb:06X}"));
            }
        return err(format!("invalid color {c}"));
    }
    if NAMED_COLORS.iter().any(|(n, _)| *n == c) {
        Ok(c.to_string())
    } else {
        err(format!("invalid color {c}"))
    }
}

fn argb(v: &Value) -> Result<i32> {
    match v {
        Value::Number(n) => Ok(n.as_i64().map(|i| i as i32).unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i32)),
        Value::Array(a) if a.len() == 4 => {
            let f = |i: usize| a[i].as_f64().map(|x| x as f32).ok_or_else(|| Error("color component".into()));
            let q = |x: f32| {
                // ARGB.as8BitChannel = Mth.floor(f * 255.0f)
                let t = x * 255.0f32;
                let i = t as i32;
                (if (i as f32) > t { i - 1 } else { i }) & 0xFF
            };
            Ok((q(f(3)?) << 24) | (q(f(0)?) << 16) | (q(f(1)?) << 8) | q(f(2)?))
        }
        _ => err("invalid color"),
    }
}

fn to_tag(c: &Comp) -> Result<Tag> {
    // tryCollapseToString: plain literal without siblings or style
    if let Contents::Text(t) = &c.contents
        && c.extra.is_empty() && c.style.is_empty() {
            return Ok(Tag::String(t.clone()));
        }
    let mut out = Compound::new();
    match &c.contents {
        Contents::Text(t) => {
            out.insert("text".into(), Tag::String(t.clone()));
        }
        Contents::Translatable { key, fallback, args } => {
            out.insert("translate".into(), Tag::String(key.clone()));
            if let Some(f) = fallback {
                out.insert("fallback".into(), Tag::String(f.clone()));
            }
            if !args.is_empty() {
                out.insert("with".into(), super::list_tag(args.clone()));
            }
        }
        Contents::Keybind(k) => {
            out.insert("keybind".into(), Tag::String(k.clone()));
        }
        Contents::Score { name, objective } => {
            let mut s = Compound::new();
            s.insert("name".into(), Tag::String(name.clone()));
            s.insert("objective".into(), Tag::String(objective.clone()));
            out.insert("score".into(), Tag::Compound(s));
        }
        Contents::Selector { selector, separator } => {
            out.insert("selector".into(), Tag::String(selector.clone()));
            if let Some(s) = separator {
                out.insert("separator".into(), to_tag(s)?);
            }
        }
    }
    if !c.extra.is_empty() {
        out.insert("extra".into(), super::list_tag(c.extra.iter().map(to_tag).collect::<Result<Vec<_>>>()?));
    }
    for (k, v) in &c.style {
        out.insert(k.clone(), v.clone());
    }
    Ok(Tag::Compound(out))
}

/// Encode a JSON text component like `ComponentSerialization.CODEC` on `NbtOps`.
pub fn encode_component(v: &Value) -> Result<Tag> {
    to_tag(&parse(v)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn plain_and_styled() {
        assert_eq!(encode_component(&json!("hi")).unwrap(), Tag::String("hi".into()));
        assert_eq!(encode_component(&json!({"text": "hi"})).unwrap(), Tag::String("hi".into()));
        let t = encode_component(&json!({"translate": "a.b", "color": "#ff00aa", "bold": true})).unwrap();
        let c = t.as_compound().unwrap();
        assert_eq!(c["translate"], Tag::String("a.b".into()));
        assert_eq!(c["color"], Tag::String("#FF00AA".into()));
        assert_eq!(c["bold"], Tag::Byte(1));
        // array form: first component with siblings
        let t = encode_component(&json!(["a", {"text": "b", "color": "red"}])).unwrap();
        let c = t.as_compound().unwrap();
        assert_eq!(c["text"], Tag::String("a".into()));
        assert!(matches!(&c["extra"], Tag::List(_)));
        assert!(encode_component(&json!([])).is_err());
        assert!(encode_component(&json!({"color": "red"})).is_err());
        assert!(encode_component(&json!({"text": "x", "click_event": {"action": "open_url"}})).is_err());
    }
}
