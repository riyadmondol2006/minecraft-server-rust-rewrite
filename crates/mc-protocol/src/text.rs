//! Chat components (vanilla `network/chat/Component`, `ComponentSerialization`, `Style`).
//!
//! Encoded as JSON for status/login and as network NBT in configuration/play
//! (`ComponentSerialization.TRUSTED_STREAM_CODEC`). Like vanilla, a text component without style
//! or siblings encodes as a bare string.

use mc_nbt::{Compound, List, Tag};
use serde_json::{Map, Value};

use crate::codec::{Decode, Encode, ProtoError, Reader, Result};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Component {
    pub content: Content,
    pub style: Style,
    pub extra: Vec<Component>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    Translatable { key: String, fallback: Option<String>, with: Vec<Component> },
    Keybind(String),
}

impl Default for Content {
    fn default() -> Self {
        Content::Text(String::new())
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Style {
    /// Named color (`yellow`) or `#rrggbb`.
    pub color: Option<String>,
    pub shadow_color: Option<i32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub strikethrough: Option<bool>,
    pub obfuscated: Option<bool>,
    pub click_event: Option<ClickEvent>,
    pub hover_event: Option<HoverEvent>,
    pub insertion: Option<String>,
    pub font: Option<String>,
}

impl Style {
    pub fn is_empty(&self) -> bool {
        *self == Style::default()
    }
}

/// vanilla: ClickEvent (dispatch on `action`).
#[derive(Clone, Debug, PartialEq)]
pub enum ClickEvent {
    OpenUrl(String),
    RunCommand(String),
    SuggestCommand(String),
    CopyToClipboard(String),
    ChangePage(i32),
}

/// vanilla: HoverEvent (`show_text`, `show_entity`).
#[derive(Clone, Debug, PartialEq)]
pub enum HoverEvent {
    ShowText(Box<Component>),
    /// vanilla `HoverEvent.ShowEntity(EntityTooltipInfo(type, uuid, name))` (`Entity.getDisplayName`)
    ShowEntity {
        id: String,
        uuid: [i32; 4],
        name: Option<Box<Component>>,
    },
}

impl Component {
    pub fn text(s: impl Into<String>) -> Self {
        Component { content: Content::Text(s.into()), ..Default::default() }
    }
    pub fn translatable(key: impl Into<String>, with: Vec<Component>) -> Self {
        Component { content: Content::Translatable { key: key.into(), fallback: None, with }, ..Default::default() }
    }
    pub fn color(mut self, c: &str) -> Self {
        self.style.color = Some(c.to_owned());
        self
    }
    pub fn bold(mut self, b: bool) -> Self {
        self.style.bold = Some(b);
        self
    }
    pub fn italic(mut self, b: bool) -> Self {
        self.style.italic = Some(b);
        self
    }
    pub fn click(mut self, e: ClickEvent) -> Self {
        self.style.click_event = Some(e);
        self
    }
    pub fn hover_text(mut self, c: Component) -> Self {
        self.style.hover_event = Some(HoverEvent::ShowText(Box::new(c)));
        self
    }
    pub fn append(mut self, c: Component) -> Self {
        self.extra.push(c);
        self
    }

    fn is_plain_text(&self) -> bool {
        matches!(self.content, Content::Text(_)) && self.style.is_empty() && self.extra.is_empty()
    }

    /// Flatten to plain text (translation keys are rendered with an English fallback for the
    /// handful of keys the server uses itself, otherwise as the key with arguments).
    pub fn to_plain(&self) -> String {
        let mut s = String::new();
        self.write_plain(&mut s);
        s
    }

    fn write_plain(&self, out: &mut String) {
        match &self.content {
            Content::Text(t) => out.push_str(t),
            Content::Keybind(k) => out.push_str(k),
            Content::Translatable { key, fallback, with } => {
                let args: Vec<String> = with.iter().map(|c| c.to_plain()).collect();
                match english(key).or(fallback.as_deref()) {
                    Some(fmt) => out.push_str(&format_translation(fmt, &args)),
                    None => {
                        out.push_str(key);
                        if !args.is_empty() {
                            out.push('[');
                            out.push_str(&args.join(", "));
                            out.push(']');
                        }
                    }
                }
            }
        }
        for e in &self.extra {
            e.write_plain(out);
        }
    }

    // ---- JSON ---------------------------------------------------------------------------

    pub fn to_json(&self) -> Value {
        if self.is_plain_text()
            && let Content::Text(t) = &self.content
        {
            return Value::String(t.clone());
        }
        let mut m = Map::new();
        match &self.content {
            Content::Text(t) => {
                m.insert("text".into(), Value::String(t.clone()));
            }
            Content::Translatable { key, fallback, with } => {
                m.insert("translate".into(), Value::String(key.clone()));
                if let Some(f) = fallback {
                    m.insert("fallback".into(), Value::String(f.clone()));
                }
                if !with.is_empty() {
                    m.insert("with".into(), Value::Array(with.iter().map(|c| c.to_json()).collect()));
                }
            }
            Content::Keybind(k) => {
                m.insert("keybind".into(), Value::String(k.clone()));
            }
        }
        let st = &self.style;
        if let Some(c) = &st.color {
            m.insert("color".into(), Value::String(c.clone()));
        }
        if let Some(c) = st.shadow_color {
            m.insert("shadow_color".into(), Value::from(c));
        }
        for (k, v) in [
            ("bold", st.bold),
            ("italic", st.italic),
            ("underlined", st.underlined),
            ("strikethrough", st.strikethrough),
            ("obfuscated", st.obfuscated),
        ] {
            if let Some(v) = v {
                m.insert(k.into(), Value::Bool(v));
            }
        }
        if let Some(e) = &st.click_event {
            let mut c = Map::new();
            let (action, key, val) = e.parts();
            c.insert("action".into(), Value::String(action.into()));
            c.insert(key.into(), val);
            m.insert("click_event".into(), Value::Object(c));
        }
        if let Some(HoverEvent::ShowText(t)) = &st.hover_event {
            let mut h = Map::new();
            h.insert("action".into(), Value::String("show_text".into()));
            h.insert("value".into(), t.to_json());
            m.insert("hover_event".into(), Value::Object(h));
        }
        if let Some(HoverEvent::ShowEntity { id, uuid, name }) = &st.hover_event {
            let mut h = Map::new();
            if let Some(n) = name {
                h.insert("name".into(), n.to_json());
            }
            h.insert("action".into(), Value::String("show_entity".into()));
            h.insert("id".into(), Value::String(id.clone()));
            h.insert("uuid".into(), Value::Array(uuid.iter().map(|v| Value::from(*v)).collect()));
            m.insert("hover_event".into(), Value::Object(h));
        }
        if let Some(i) = &st.insertion {
            m.insert("insertion".into(), Value::String(i.clone()));
        }
        if let Some(f) = &st.font {
            m.insert("font".into(), Value::String(f.clone()));
        }
        if !self.extra.is_empty() {
            m.insert("extra".into(), Value::Array(self.extra.iter().map(|c| c.to_json()).collect()));
        }
        Value::Object(m)
    }

    /// Lenient JSON parse (strings, numbers, booleans, arrays and objects like vanilla).
    pub fn from_json(v: &Value) -> Result<Component> {
        Ok(match v {
            Value::String(s) => Component::text(s.clone()),
            Value::Number(n) => Component::text(n.to_string()),
            Value::Bool(b) => Component::text(b.to_string()),
            Value::Array(a) => {
                let mut it = a.iter();
                let mut first = Component::from_json(it.next().ok_or_else(|| json_err("empty component list"))?)?;
                for e in it {
                    first.extra.push(Component::from_json(e)?);
                }
                first
            }
            Value::Object(m) => {
                let content = if let Some(t) = m.get("text") {
                    Content::Text(json_string(t)?)
                } else if let Some(k) = m.get("translate") {
                    let with = match m.get("with") {
                        Some(Value::Array(a)) => a.iter().map(Component::from_json).collect::<Result<_>>()?,
                        _ => Vec::new(),
                    };
                    let fallback = m.get("fallback").and_then(|f| f.as_str()).map(str::to_owned);
                    Content::Translatable { key: json_string(k)?, fallback, with }
                } else if let Some(k) = m.get("keybind") {
                    Content::Keybind(json_string(k)?)
                } else {
                    Content::Text(String::new())
                };
                let mut style = Style {
                    color: m.get("color").and_then(|v| v.as_str()).map(str::to_owned),
                    shadow_color: m.get("shadow_color").and_then(|v| v.as_i64()).map(|v| v as i32),
                    bold: m.get("bold").and_then(|v| v.as_bool()),
                    italic: m.get("italic").and_then(|v| v.as_bool()),
                    underlined: m.get("underlined").and_then(|v| v.as_bool()),
                    strikethrough: m.get("strikethrough").and_then(|v| v.as_bool()),
                    obfuscated: m.get("obfuscated").and_then(|v| v.as_bool()),
                    insertion: m.get("insertion").and_then(|v| v.as_str()).map(str::to_owned),
                    font: m.get("font").and_then(|v| v.as_str()).map(str::to_owned),
                    ..Default::default()
                };
                if let Some(Value::Object(c)) = m.get("click_event") {
                    style.click_event = ClickEvent::from_parts(
                        c.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                        |k| c.get(k).and_then(|v| v.as_str()).map(str::to_owned),
                        |k| c.get(k).and_then(|v| v.as_i64()).map(|v| v as i32),
                    );
                }
                if let Some(Value::Object(h)) = m.get("hover_event")
                    && h.get("action").and_then(|v| v.as_str()) == Some("show_text")
                    && let Some(v) = h.get("value")
                {
                    style.hover_event = Some(HoverEvent::ShowText(Box::new(Component::from_json(v)?)));
                }
                let extra = match m.get("extra") {
                    Some(Value::Array(a)) => a.iter().map(Component::from_json).collect::<Result<_>>()?,
                    _ => Vec::new(),
                };
                Component { content, style, extra }
            }
            Value::Null => return Err(json_err("null component")),
        })
    }

    // ---- NBT ----------------------------------------------------------------------------

    pub fn to_nbt(&self) -> Tag {
        if self.is_plain_text()
            && let Content::Text(t) = &self.content
        {
            return Tag::String(t.clone());
        }
        let mut m = Compound::new();
        match &self.content {
            Content::Text(t) => {
                m.insert("text".into(), Tag::String(t.clone()));
            }
            Content::Translatable { key, fallback, with } => {
                m.insert("translate".into(), Tag::String(key.clone()));
                if let Some(f) = fallback {
                    m.insert("fallback".into(), Tag::String(f.clone()));
                }
                if !with.is_empty() {
                    m.insert("with".into(), Tag::List(List::from_tags(with.iter().map(|c| c.to_nbt()).collect())));
                }
            }
            Content::Keybind(k) => {
                m.insert("keybind".into(), Tag::String(k.clone()));
            }
        }
        let st = &self.style;
        if let Some(c) = &st.color {
            m.insert("color".into(), Tag::String(c.clone()));
        }
        if let Some(c) = st.shadow_color {
            m.insert("shadow_color".into(), Tag::Int(c));
        }
        for (k, v) in [
            ("bold", st.bold),
            ("italic", st.italic),
            ("underlined", st.underlined),
            ("strikethrough", st.strikethrough),
            ("obfuscated", st.obfuscated),
        ] {
            if let Some(v) = v {
                m.insert(k.into(), Tag::Byte(v as i8));
            }
        }
        if let Some(e) = &st.click_event {
            let mut c = Compound::new();
            let (action, key, val) = e.parts();
            c.insert("action".into(), Tag::String(action.into()));
            c.insert(
                key.into(),
                match val {
                    Value::Number(n) => Tag::Int(n.as_i64().unwrap_or(0) as i32),
                    other => Tag::String(other.as_str().unwrap_or("").to_owned()),
                },
            );
            m.insert("click_event".into(), Tag::Compound(c));
        }
        if let Some(HoverEvent::ShowText(t)) = &st.hover_event {
            let mut h = Compound::new();
            h.insert("action".into(), Tag::String("show_text".into()));
            h.insert("value".into(), t.to_nbt());
            m.insert("hover_event".into(), Tag::Compound(h));
        }
        if let Some(HoverEvent::ShowEntity { id, uuid, name }) = &st.hover_event {
            let mut h = Compound::new();
            if let Some(n) = name {
                h.insert("name".into(), n.to_nbt());
            }
            h.insert("action".into(), Tag::String("show_entity".into()));
            h.insert("id".into(), Tag::String(id.clone()));
            h.insert("uuid".into(), Tag::IntArray(uuid.to_vec()));
            m.insert("hover_event".into(), Tag::Compound(h));
        }
        if let Some(i) = &st.insertion {
            m.insert("insertion".into(), Tag::String(i.clone()));
        }
        if let Some(f) = &st.font {
            m.insert("font".into(), Tag::String(f.clone()));
        }
        if !self.extra.is_empty() {
            m.insert("extra".into(), Tag::List(List::from_tags(self.extra.iter().map(|c| c.to_nbt()).collect())));
        }
        Tag::Compound(m)
    }

    /// Lenient NBT parse (mirrors `from_json`; handles vanilla's `{"": value}` list wrapping).
    pub fn from_nbt(t: &Tag) -> Result<Component> {
        Ok(match t {
            Tag::String(s) => Component::text(s.clone()),
            Tag::Byte(v) => Component::text(v.to_string()),
            Tag::Short(v) => Component::text(v.to_string()),
            Tag::Int(v) => Component::text(v.to_string()),
            Tag::Long(v) => Component::text(v.to_string()),
            Tag::Float(v) => Component::text(v.to_string()),
            Tag::Double(v) => Component::text(v.to_string()),
            Tag::List(l) => {
                let mut items = l.iter();
                let mut first = Component::from_nbt(&items.next().ok_or_else(|| json_err("empty list"))?)?;
                for e in items {
                    first.extra.push(Component::from_nbt(&e)?);
                }
                first
            }
            Tag::Compound(m) => {
                if m.len() == 1
                    && let Some(inner) = m.get("")
                {
                    return Component::from_nbt(inner);
                }
                let s = |k: &str| m.get(k).and_then(|v| v.as_str()).map(str::to_owned);
                let b = |k: &str| m.get(k).and_then(|v| v.as_bool());
                let list = |k: &str| -> Result<Vec<Component>> {
                    match m.get(k) {
                        Some(Tag::List(l)) => l.iter().map(|e| Component::from_nbt(&e)).collect(),
                        _ => Ok(Vec::new()),
                    }
                };
                let content = if let Some(t) = m.get("text") {
                    Content::Text(
                        t.as_str().map(str::to_owned).unwrap_or_else(|| Component::from_nbt(t).map(|c| c.to_plain()).unwrap_or_default()),
                    )
                } else if let Some(k) = s("translate") {
                    Content::Translatable { key: k, fallback: s("fallback"), with: list("with")? }
                } else if let Some(k) = s("keybind") {
                    Content::Keybind(k)
                } else {
                    Content::Text(String::new())
                };
                let mut style = Style {
                    color: s("color"),
                    shadow_color: m.get("shadow_color").and_then(|v| v.as_i32()),
                    bold: b("bold"),
                    italic: b("italic"),
                    underlined: b("underlined"),
                    strikethrough: b("strikethrough"),
                    obfuscated: b("obfuscated"),
                    insertion: s("insertion"),
                    font: s("font"),
                    ..Default::default()
                };
                if let Some(Tag::Compound(c)) = m.get("click_event") {
                    style.click_event = ClickEvent::from_parts(
                        c.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                        |k| c.get(k).and_then(|v| v.as_str()).map(str::to_owned),
                        |k| c.get(k).and_then(|v| v.as_i32()),
                    );
                }
                if let Some(Tag::Compound(h)) = m.get("hover_event")
                    && h.get("action").and_then(|v| v.as_str()) == Some("show_text")
                    && let Some(v) = h.get("value")
                {
                    style.hover_event = Some(HoverEvent::ShowText(Box::new(Component::from_nbt(v)?)));
                }
                if let Some(Tag::Compound(h)) = m.get("hover_event")
                    && h.get("action").and_then(|v| v.as_str()) == Some("show_entity")
                    && let (Some(Tag::String(id)), Some(Tag::IntArray(u))) = (h.get("id"), h.get("uuid"))
                    && u.len() == 4
                {
                    let name = match h.get("name") {
                        Some(n) => Some(Box::new(Component::from_nbt(n)?)),
                        None => None,
                    };
                    style.hover_event = Some(HoverEvent::ShowEntity { id: id.clone(), uuid: [u[0], u[1], u[2], u[3]], name });
                }
                Component { content, style, extra: list("extra")? }
            }
            _ => return Err(ProtoError::Other("unsupported NBT type for component".into())),
        })
    }
}

impl ClickEvent {
    fn parts(&self) -> (&'static str, &'static str, Value) {
        match self {
            ClickEvent::OpenUrl(u) => ("open_url", "url", Value::String(u.clone())),
            ClickEvent::RunCommand(c) => ("run_command", "command", Value::String(c.clone())),
            ClickEvent::SuggestCommand(c) => ("suggest_command", "command", Value::String(c.clone())),
            ClickEvent::CopyToClipboard(v) => ("copy_to_clipboard", "value", Value::String(v.clone())),
            ClickEvent::ChangePage(p) => ("change_page", "page", Value::from(*p)),
        }
    }
    fn from_parts(action: &str, s: impl Fn(&str) -> Option<String>, i: impl Fn(&str) -> Option<i32>) -> Option<ClickEvent> {
        Some(match action {
            "open_url" => ClickEvent::OpenUrl(s("url")?),
            "run_command" => ClickEvent::RunCommand(s("command")?),
            "suggest_command" => ClickEvent::SuggestCommand(s("command")?),
            "copy_to_clipboard" => ClickEvent::CopyToClipboard(s("value")?),
            "change_page" => ClickEvent::ChangePage(i("page")?),
            _ => return None,
        })
    }
}

fn json_err(m: &str) -> ProtoError {
    ProtoError::Json(m.to_owned())
}

fn json_string(v: &Value) -> Result<String> {
    Ok(match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return Err(json_err("expected string")),
    })
}

/// Java `String.format`-style `%s` / `%1$s` substitution used by translations.
pub fn format_translation(fmt: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut next = 0usize;
    let b = fmt.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 1 < b.len() {
            if b[i + 1] == b'%' {
                out.push('%');
                i += 2;
                continue;
            }
            if b[i + 1] == b's' {
                out.push_str(args.get(next).map(String::as_str).unwrap_or(""));
                next += 1;
                i += 2;
                continue;
            }
            // %N$s
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j + 1 < b.len() && j > i + 1 && b[j] == b'$' && b[j + 1] == b's' {
                let n: usize = fmt[i + 1..j].parse().unwrap_or(1);
                out.push_str(args.get(n.wrapping_sub(1)).map(String::as_str).unwrap_or(""));
                i = j + 2;
                continue;
            }
        }
        let ch = fmt[i..].chars().next().unwrap_or('?');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

static LANGUAGE: std::sync::OnceLock<std::collections::HashMap<String, String>> = std::sync::OnceLock::new();

/// Install the translation table used by [`Component::to_plain`] (vanilla loads `en_us.json`
/// from the server jar for console output). Can be set once.
pub fn set_language(map: std::collections::HashMap<String, String>) {
    let _ = LANGUAGE.set(map);
}

/// English for a translation key: the installed language table, else a small built-in fallback.
fn english(key: &str) -> Option<&'static str> {
    if let Some(v) = LANGUAGE.get().and_then(|m| m.get(key)) {
        return Some(v.as_str());
    }
    Some(match key {
        "multiplayer.player.joined" => "%s joined the game",
        "multiplayer.player.joined.renamed" => "%s (formerly known as %s) joined the game",
        "multiplayer.player.left" => "%s left the game",
        "multiplayer.disconnect.duplicate_login" => "You logged in from another location",
        "multiplayer.disconnect.server_shutdown" => "Server closed",
        "multiplayer.disconnect.not_whitelisted" => "You are not white-listed on this server!",
        "multiplayer.disconnect.server_full" => "The server is full!",
        "multiplayer.disconnect.timeout" => "Timed out",
        "multiplayer.disconnect.slow_login" => "Took too long to log in",
        "multiplayer.disconnect.kicked" => "Kicked by an operator",
        "multiplayer.disconnect.unverified_username" => "Failed to verify username!",
        "multiplayer.disconnect.authservers_down" => "Authentication servers are down. Please try again later, sorry!",
        "multiplayer.disconnect.banned" => "You are banned from this server",
        "multiplayer.disconnect.banned.reason" => "You are banned from this server.\nReason: %s",
        "multiplayer.disconnect.banned_ip.reason" => "Your IP address is banned from this server.\nReason: %s",
        "multiplayer.disconnect.invalid_player_movement" => "Invalid move player packet received",
        "multiplayer.disconnect.outdated_client" => "Incompatible client! Please use %s",
        "disconnect.timeout" => "Timed out",
        "disconnect.genericReason" => "%s",
        "chat.type.text" => "<%s> %s",
        "chat.type.announcement" => "[%s] %s",
        "chat.type.admin" => "[%s: %s]",
        "chat.type.emote" => "* %s %s",
        _ => return None,
    })
}

impl Encode for Component {
    /// Network NBT (`TRUSTED_STREAM_CODEC`).
    fn encode(&self, w: &mut Vec<u8>) {
        mc_nbt::write_network(w, &self.to_nbt());
    }
}

impl Decode for Component {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        match r.nbt()? {
            Some(t) => Component::from_nbt(&t),
            None => Err(ProtoError::Other("missing component".into())),
        }
    }
}

impl From<&str> for Component {
    fn from(s: &str) -> Self {
        Component::text(s)
    }
}
impl From<String> for Component {
    fn from(s: String) -> Self {
        Component::text(s)
    }
}

/// JSON-string field codec for components (`ByteBufCodecs.lenientJson(max)` over the component
/// codec), used by status and login-disconnect packets.
pub struct JsonComponent<const MAX: usize>;
impl<const MAX: usize> crate::codec::FieldCodec<Component> for JsonComponent<MAX> {
    fn enc(v: &Component, w: &mut Vec<u8>) {
        crate::codec::WriteExt::put_str(w, &v.to_json().to_string());
    }
    fn dec(r: &mut Reader<'_>) -> Result<Component> {
        let s = r.string(MAX)?;
        let v: Value = serde_json::from_str(&s).map_err(|e| ProtoError::Json(e.to_string()))?;
        Component::from_json(&v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_is_string() {
        assert_eq!(Component::text("hi").to_json(), Value::String("hi".into()));
        assert_eq!(Component::text("hi").to_nbt(), Tag::String("hi".into()));
    }

    #[test]
    fn matches_vanilla_disconnect_bytes() {
        // Captured from the official 26.3 server: play/disconnect for a decode error.
        let reason = "Internal Exception: io.netty.handler.codec.DecoderException: Failed to decode packet 'serverbound/minecraft:accept_teleportation'";
        let c = Component::translatable("disconnect.genericReason", vec![Component::text(reason)]);
        let mut w = Vec::new();
        c.encode(&mut w);
        let mut expected = vec![0x0a, 0x09, 0x00, 0x04];
        expected.extend_from_slice(b"with");
        expected.extend_from_slice(&[0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x81]);
        expected.extend_from_slice(reason.as_bytes());
        expected.extend_from_slice(&[0x08, 0x00, 0x09]);
        expected.extend_from_slice(b"translate");
        expected.extend_from_slice(&[0x00, 0x18]);
        expected.extend_from_slice(b"disconnect.genericReason");
        expected.push(0x00);
        // Vanilla writes "with" before "translate"; NBT compounds are unordered, so compare
        // after decoding both.
        let a = Component::decode(&mut Reader::new(&w)).unwrap();
        let b = Component::decode(&mut Reader::new(&expected)).unwrap();
        assert_eq!(a, b);
        assert_eq!(w.len(), expected.len());
    }

    #[test]
    fn json_round_trip() {
        let c = Component::text("Hello ")
            .color("yellow")
            .bold(true)
            .append(Component::translatable("chat.type.text", vec!["Steve".into(), "hi".into()]))
            .click(ClickEvent::SuggestCommand("/tp".into()));
        let j = c.to_json();
        assert_eq!(Component::from_json(&j).unwrap(), c);
        assert_eq!(Component::from_nbt(&c.to_nbt()).unwrap(), c);
        assert_eq!(c.to_plain(), "Hello <Steve> hi");
    }

    #[test]
    fn translation_format() {
        assert_eq!(format_translation("%2$s %1$s %%", &["a".into(), "b".into()]), "b a %");
    }
}
