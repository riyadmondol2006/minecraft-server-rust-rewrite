//! Text-component argument helpers (vanilla `ComponentArgument`, `ChatFormatting`/`TeamColor`).
//!
//! OWNERSHIP: agent C.

use mc_nbt::Tag;

/// vanilla `TeamColor` names (the 16 chat colours)
pub const COLORS: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];

pub fn is_named_color(s: &str) -> bool {
    COLORS.contains(&s)
}

/// Content keys of `ComponentSerialization` (one of them decides the content type).
const CONTENT_KEYS: [&str; 7] = ["text", "translate", "score", "selector", "keybind", "nbt", "object"];

/// Loose validation of a text component in its NBT form (vanilla `ComponentSerialization.CODEC`):
/// strings, non-empty lists of components, compounds with a content key or a `type`. Returns the
/// tag unchanged when it is acceptable. (The full codec, e.g. style field types, is not checked.)
pub fn tag_to_text(t: &Tag) -> Option<Tag> {
    fn ok(t: &Tag) -> bool {
        match t {
            Tag::String(_) => true,
            Tag::List(l) => !l.is_empty() && l.iter().all(|e| ok(&e)),
            Tag::Compound(c) => {
                if let Some(Tag::List(extra)) = c.get("extra")
                    && (extra.is_empty() || !extra.iter().all(|e| ok(&e)))
                {
                    return false;
                }
                CONTENT_KEYS.iter().any(|k| c.contains_key(*k)) || matches!(c.get("type"), Some(Tag::String(_)))
            }
            // vanilla accepts primitive values as their string form (lenient text codec)
            Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_) => true,
            _ => false,
        }
    }
    ok(t).then(|| t.clone())
}

/// Plain rendering of a text tag for console output (text/translate keys only).
pub fn tag_plain(t: &Tag) -> String {
    match t {
        Tag::String(s) => s.clone(),
        Tag::List(l) => l.iter().map(|e| tag_plain(&e)).collect(),
        Tag::Compound(c) => {
            let mut s = match (c.get("text"), c.get("translate")) {
                (Some(Tag::String(x)), _) => x.clone(),
                (_, Some(Tag::String(k))) => k.clone(),
                _ => String::new(),
            };
            if let Some(Tag::List(extra)) = c.get("extra") {
                for e in extra.iter() {
                    s.push_str(&tag_plain(&e));
                }
            }
            s
        }
        other => mc_nbt::to_snbt(other),
    }
}
