//! `server.properties` reader/writer with `java.util.Properties` semantics.
//!
//! Parsing follows `Properties.load(Reader)` (logical lines, `\` continuations, `#`/`!` comments,
//! key terminators `=`/`:`/whitespace, `\uXXXX` escapes). Writing follows `Properties.store`
//! (`saveConvert` with `escUnicode = false`). Unlike vanilla (which rewrites the file sorted),
//! untouched lines are preserved byte-for-byte so comments and order survive panel edits.

use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// Comment, blank line or anything else that is not a key/value pair; kept verbatim.
    Raw(String),
    /// A key/value entry. `raw` holds the original physical lines (None once modified).
    Entry {
        key: String,
        value: String,
        raw: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropertiesFile {
    lines: Vec<Line>,
    /// Whether the source ended with a newline (preserved on write).
    trailing_newline: bool,
}

impl PropertiesFile {
    pub fn new() -> Self {
        PropertiesFile { lines: Vec::new(), trailing_newline: true }
    }

    /// Parse text. Never fails: like Java, malformed escapes are tolerated where Java tolerates
    /// them; a malformed `\u` escape (which makes Java throw) is kept literally.
    pub fn parse(text: &str) -> Self {
        let mut lines = Vec::new();
        let physical: Vec<&str> = split_lines(text);
        let mut i = 0;
        while i < physical.len() {
            let first = physical[i];
            let trimmed = first.trim_start_matches([' ', '\t', '\x0c']);
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                lines.push(Line::Raw(first.to_string()));
                i += 1;
                continue;
            }
            // Collect the logical line: continuation while the line ends with an odd number of
            // backslashes. Continuation lines have leading whitespace stripped.
            let mut raw = first.to_string();
            let mut logical = trimmed.to_string();
            while ends_with_odd_backslashes(&logical) && i + 1 < physical.len() {
                logical.pop();
                i += 1;
                raw.push('\n');
                raw.push_str(physical[i]);
                logical.push_str(physical[i].trim_start_matches([' ', '\t', '\x0c']));
            }
            if ends_with_odd_backslashes(&logical) {
                // Continuation at EOF: Java drops the trailing backslash.
                logical.pop();
            }
            i += 1;
            let (key, value) = split_key_value(&logical);
            lines.push(Line::Entry { key: unescape(key), value: unescape(value), raw: Some(raw) });
        }
        PropertiesFile { lines, trailing_newline: text.is_empty() || text.ends_with('\n') || text.ends_with('\r') }
    }

    /// Value of `key` (last occurrence wins, as in `Properties.load`).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().rev().find_map(|l| match l {
            Line::Entry { key: k, value, .. } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    /// Set a value. Updates the last existing occurrence in place (other duplicates are removed),
    /// or appends a new entry.
    pub fn set(&mut self, key: &str, value: &str) {
        let mut found = false;
        for idx in (0..self.lines.len()).rev() {
            if let Line::Entry { key: k, value: v, raw } = &mut self.lines[idx]
                && k == key {
                    if !found {
                        found = true;
                        if v != value {
                            *v = value.to_string();
                            *raw = None;
                        }
                    } else {
                        self.lines.remove(idx);
                    }
                }
        }
        if !found {
            self.lines.push(Line::Entry { key: key.to_string(), value: value.to_string(), raw: None });
        }
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.lines.len();
        self.lines.retain(|l| !matches!(l, Line::Entry { key: k, .. } if k == key));
        before != self.lines.len()
    }

    /// All entries in file order (duplicates collapsed to the last value, first position).
    pub fn entries(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for l in &self.lines {
            if let Line::Entry { key, value, .. } = l {
                if let Some(e) = out.iter_mut().find(|(k, _)| k == key) {
                    e.1 = value.clone();
                } else {
                    out.push((key.clone(), value.clone()));
                }
            }
        }
        out
    }

    pub fn to_string_preserving(&self) -> String {
        let mut out = String::new();
        for (i, l) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            match l {
                Line::Raw(s) => out.push_str(s),
                Line::Entry { raw: Some(r), .. } => out.push_str(r),
                Line::Entry { key, value, raw: None } => {
                    out.push_str(&escape(key, true));
                    out.push('=');
                    out.push_str(&escape(value, false));
                }
            }
        }
        if self.trailing_newline && !self.lines.is_empty() {
            out.push('\n');
        }
        out
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    // Java accepts \n, \r and \r\n as terminators.
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(&text[start..i]);
                start = i + 1;
            }
            b'\r' => {
                out.push(&text[start..i]);
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

fn ends_with_odd_backslashes(s: &str) -> bool {
    s.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// Split a logical line into (escaped key, escaped value) like `Properties.load0`.
fn split_key_value(line: &str) -> (&str, &str) {
    let b = line.as_bytes();
    let mut key_len = 0;
    let mut value_start = b.len();
    let mut has_sep = false;
    let mut preceding_backslash = false;
    while key_len < b.len() {
        let c = b[key_len];
        if (c == b'=' || c == b':') && !preceding_backslash {
            value_start = key_len + 1;
            has_sep = true;
            break;
        } else if (c == b' ' || c == b'\t' || c == b'\x0c') && !preceding_backslash {
            value_start = key_len + 1;
            break;
        }
        preceding_backslash = c == b'\\' && !preceding_backslash;
        key_len += 1;
    }
    while value_start < b.len() {
        let c = b[value_start];
        if c != b' ' && c != b'\t' && c != b'\x0c' {
            if !has_sep && (c == b'=' || c == b':') {
                has_sep = true;
            } else {
                break;
            }
        }
        value_start += 1;
    }
    (&line[..key_len], &line[value_start.min(line.len())..])
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            None => {}
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\x0c'),
            Some('u') => {
                let hex: String = chars.clone().take(4).collect();
                if hex.len() == 4
                    && let Ok(v) = u16::from_str_radix(&hex, 16) {
                        for _ in 0..4 {
                            chars.next();
                        }
                        // Surrogate pairs come as two escapes.
                        if (0xD800..0xDC00).contains(&v) {
                            let mut look = chars.clone();
                            if look.next() == Some('\\') && look.next() == Some('u') {
                                let lo: String = look.clone().take(4).collect();
                                if let Ok(lo) = u16::from_str_radix(&lo, 16)
                                    && (0xDC00..0xE000).contains(&lo) {
                                        for _ in 0..6 {
                                            chars.next();
                                        }
                                        let cp = 0x10000 + (((v as u32) - 0xD800) << 10) + (lo as u32 - 0xDC00);
                                        out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                        continue;
                                    }
                            }
                        }
                        out.push(char::from_u32(v as u32).unwrap_or('\u{FFFD}'));
                        continue;
                    }
                // Java throws "Malformed \uxxxx encoding"; keep it literally instead.
                out.push_str("\\u");
            }
            Some(other) => out.push(other),
        }
    }
    out
}

/// `Properties.saveConvert` with `escUnicode = false`.
fn escape(s: &str, is_key: bool) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        match c {
            ' ' if i == 0 || is_key => out.push_str("\\ "),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '=' | ':' | '#' | '!' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vanilla_file() {
        let text = "#Minecraft server properties\n#Sun Nov 01 23:18:35 GMT+06:00 2026\nlevel-type=minecraft\\:normal\nmotd=A Minecraft Server\ngenerator-settings={}\nlevel-seed=\n";
        let p = PropertiesFile::parse(text);
        assert_eq!(p.get("level-type"), Some("minecraft:normal"));
        assert_eq!(p.get("motd"), Some("A Minecraft Server"));
        assert_eq!(p.get("level-seed"), Some(""));
        assert_eq!(p.to_string_preserving(), text);
    }

    #[test]
    fn java_load_semantics() {
        let p = PropertiesFile::parse("  a b\nc:d\ne = f \\\n   g\n! bang\nh\\=x=1\nuni=\\u00e9\\uD83D\\uDE00\nsp=  lead\nk\n");
        assert_eq!(p.get("a"), Some("b"));
        assert_eq!(p.get("c"), Some("d"));
        assert_eq!(p.get("e"), Some("f g"));
        assert_eq!(p.get("h=x"), Some("1"));
        assert_eq!(p.get("uni"), Some("é😀"));
        assert_eq!(p.get("sp"), Some("lead"));
        assert_eq!(p.get("k"), Some(""));
        assert_eq!(p.get("! bang"), None);
    }

    #[test]
    fn round_trip_preserves_comments_and_order() {
        let text = "# my comment\n\nb=2\n# keep me\na=1\r\nz = 26\n";
        let mut p = PropertiesFile::parse(text);
        p.set("a", "one: two");
        p.set("new key", " x");
        let out = p.to_string_preserving();
        assert_eq!(out, "# my comment\n\nb=2\n# keep me\na=one\\: two\nz = 26\nnew\\ key=\\ x\n");
        let again = PropertiesFile::parse(&out);
        assert_eq!(again.get("a"), Some("one: two"));
        assert_eq!(again.get("new key"), Some(" x"));
        assert_eq!(again.get("z"), Some("26"));
        assert_eq!(again.entries().iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["b", "a", "z", "new key"]);
    }

    #[test]
    fn duplicates_last_wins_and_set_collapses() {
        let mut p = PropertiesFile::parse("a=1\nb=2\na=3\n");
        assert_eq!(p.get("a"), Some("3"));
        p.set("a", "4");
        assert_eq!(p.to_string_preserving(), "b=2\na=4\n");
        assert!(p.remove("b"));
        assert_eq!(p.to_string_preserving(), "a=4\n");
    }

    #[test]
    fn escape_round_trip_fuzzish() {
        let samples = ["", " ", "a=b", "#x", "!y", "tab\tnl\nret\r", "ünï©ødé", "\\\\", "trailing\\", "\u{1}"];
        for k in samples.iter().filter(|k| !k.is_empty()) {
            for v in samples {
                let mut p = PropertiesFile::new();
                p.set(k, v);
                let q = PropertiesFile::parse(&p.to_string_preserving());
                assert_eq!(q.get(k), Some(v), "key {k:?} value {v:?}");
            }
        }
    }

    #[test]
    fn unchanged_set_keeps_raw() {
        let mut p = PropertiesFile::parse("a = 1\n");
        p.set("a", "1");
        assert_eq!(p.to_string_preserving(), "a = 1\n");
    }
}
