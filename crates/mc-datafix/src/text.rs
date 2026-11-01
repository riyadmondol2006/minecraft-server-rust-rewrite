//! Gson-compatible JSON (as used by the text component fixes) and
//! `LegacyComponentDataFixUtils`.
//!
//! - [`parse_lenient`] = `LenientJsonParser.parse` (`JsonParser.parseString`: lenient reader,
//!   then the whole document must be consumed), [`parse_strict`] = `StrictJsonParser.parse`.
//! - Numbers keep their lexical form like Gson's `LazilyParsedNumber`.
//! - [`to_stable_string`] = `GsonHelper.toStableString` (keys sorted by UTF-16 order, Gson
//!   `JsonWriter` escaping without HTML escaping).
//! - [`json_to_value`] = `JsonOps.convertTo(NbtOps, json)`.

use crate::value::{Map, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// Lexical form (`LazilyParsedNumber`) or a Java number's `toString`.
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, k: &str) -> Option<&Json> {
        match self {
            Json::Object(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn is_primitive(&self) -> bool {
        matches!(self, Json::Bool(_) | Json::Number(_) | Json::String(_))
    }
    /// `JsonElement.getAsString` of a primitive.
    pub fn primitive_string(&self) -> Option<String> {
        match self {
            Json::Bool(b) => Some(b.to_string()),
            Json::Number(n) => Some(n.clone()),
            Json::String(s) => Some(s.clone()),
            _ => None,
        }
    }
    /// `JsonObject.add` (replaces an existing key in place).
    pub fn obj_put(m: &mut Vec<(String, Json)>, k: String, v: Json) {
        if let Some(e) = m.iter_mut().find(|(n, _)| *n == k) {
            e.1 = v;
        } else {
            m.push((k, v));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Lenient,
    Strict,
}

struct Reader<'a> {
    s: &'a [char],
    pos: usize,
    mode: Mode,
}

type R<T> = Result<T, String>;

impl Reader<'_> {
    fn lenient(&self) -> bool {
        self.mode == Mode::Lenient
    }
    fn err<T>(&self, m: &str) -> R<T> {
        Err(format!("{m} at {}", self.pos))
    }
    fn check_lenient(&self) -> R<()> {
        if self.lenient() { Ok(()) } else { self.err("malformed JSON (lenient syntax)") }
    }
    fn peek_char(&self) -> Option<char> {
        self.s.get(self.pos).copied()
    }
    /// Gson nextNonWhitespace (comments are lenient-only).
    fn skip_ws(&mut self) -> R<Option<char>> {
        loop {
            let Some(c) = self.peek_char() else { return Ok(None) };
            match c {
                ' ' | '\n' | '\t' | '\r' => self.pos += 1,
                '/' => {
                    match self.s.get(self.pos + 1) {
                        Some('*') => {
                            self.check_lenient()?;
                            let start = self.pos + 2;
                            let mut i = start;
                            loop {
                                if i + 1 >= self.s.len() {
                                    return self.err("Unterminated comment");
                                }
                                if self.s[i] == '*' && self.s[i + 1] == '/' {
                                    break;
                                }
                                i += 1;
                            }
                            self.pos = i + 2;
                        }
                        Some('/') => {
                            self.check_lenient()?;
                            self.skip_line();
                        }
                        _ => return Ok(Some(c)),
                    }
                }
                '#' => {
                    self.check_lenient()?;
                    self.skip_line();
                }
                _ => return Ok(Some(c)),
            }
        }
    }
    fn skip_line(&mut self) {
        while let Some(c) = self.peek_char() {
            self.pos += 1;
            if c == '\n' || c == '\r' {
                break;
            }
        }
    }
    fn is_literal(c: char) -> bool {
        !matches!(c, '/' | '\\' | ';' | '#' | '=' | '{' | '}' | '[' | ']' | ':' | ',' | ' ' | '\t' | '\u{c}' | '\r' | '\n')
    }

    fn value(&mut self) -> R<Json> {
        let Some(c) = self.skip_ws()? else { return self.err("End of input") };
        match c {
            '{' => {
                self.pos += 1;
                self.object()
            }
            '[' => {
                self.pos += 1;
                self.array()
            }
            '"' => {
                self.pos += 1;
                Ok(Json::String(self.quoted('"')?))
            }
            '\'' => {
                self.check_lenient()?;
                self.pos += 1;
                Ok(Json::String(self.quoted('\'')?))
            }
            _ => self.literal_value(),
        }
    }

    /// keyword, number, or (lenient) unquoted string
    fn literal_value(&mut self) -> R<Json> {
        if let Some(k) = self.keyword() {
            return Ok(k);
        }
        let start = self.pos;
        while self.peek_char().is_some_and(Self::is_literal) {
            self.pos += 1;
        }
        let lit: String = self.s[start..self.pos].iter().collect();
        if lit.is_empty() {
            return self.err("Expected value");
        }
        if let Some(c) = self.peek_char()
            && matches!(c, '/' | '\\' | ';' | '#' | '=')
        {
            self.check_lenient()?;
        }
        if is_json_number(&lit) {
            return Ok(Json::Number(lit));
        }
        self.check_lenient()?;
        Ok(Json::String(lit))
    }

    fn keyword(&mut self) -> Option<Json> {
        let c = self.peek_char()?;
        let (kw, val) = match c {
            't' | 'T' => ("true", Json::Bool(true)),
            'f' | 'F' => ("false", Json::Bool(false)),
            'n' | 'N' => ("null", Json::Null),
            _ => return None,
        };
        let n = kw.len();
        if self.pos + n > self.s.len() {
            return None;
        }
        for (i, k) in kw.chars().enumerate() {
            let c = self.s[self.pos + i];
            let ok = c == k || (self.mode != Mode::Strict && c == k.to_ascii_uppercase());
            if !ok {
                return None;
            }
        }
        if self.s.get(self.pos + n).is_some_and(|c| Self::is_literal(*c)) {
            return None;
        }
        self.pos += n;
        Some(val)
    }

    fn quoted(&mut self, q: char) -> R<String> {
        let mut out = String::new();
        let mut pending = None;
        loop {
            let Some(c) = self.peek_char() else { return self.err("Unterminated string") };
            self.pos += 1;
            if !(c == '\\' && self.peek_char() == Some('u')) && pending.take().is_some() {
                out.push('\u{FFFD}');
            }
            if c == q {
                return Ok(out);
            }
            if c == '\\' {
                let Some(e) = self.peek_char() else { return self.err("Unterminated escape sequence") };
                self.pos += 1;
                match e {
                    'u' => {
                        if self.pos + 4 > self.s.len() {
                            return self.err("Unterminated escape sequence");
                        }
                        let hex: String = self.s[self.pos..self.pos + 4].iter().collect();
                        let Ok(v) = u16::from_str_radix(&hex, 16) else {
                            return self.err("Malformed Unicode escape");
                        };
                        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                            return self.err("Malformed Unicode escape");
                        }
                        self.pos += 4;
                        push_utf16(&mut out, v, &mut pending);
                    }
                    't' => out.push('\t'),
                    'b' => out.push('\u{8}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    'f' => out.push('\u{c}'),
                    '\n' => {
                        if self.mode == Mode::Strict {
                            return self.err("Cannot escape a newline character in strict mode");
                        }
                        out.push('\n')
                    }
                    '\'' => {
                        if self.mode == Mode::Strict {
                            return self.err("Invalid escaped character in strict mode");
                        }
                        out.push('\'')
                    }
                    '"' | '\\' | '/' => out.push(e),
                    _ => return self.err("Invalid escape sequence"),
                }
            } else {
                if self.mode == Mode::Strict && (c as u32) < 0x20 {
                    return self.err("Unescaped control characters are not allowed in strict mode");
                }
                out.push(c);
            }
        }
    }

    fn name(&mut self) -> R<String> {
        let Some(c) = self.skip_ws()? else { return self.err("End of input") };
        match c {
            '"' => {
                self.pos += 1;
                self.quoted('"')
            }
            '\'' => {
                self.check_lenient()?;
                self.pos += 1;
                self.quoted('\'')
            }
            _ => {
                self.check_lenient()?;
                let start = self.pos;
                while self.peek_char().is_some_and(Self::is_literal) {
                    self.pos += 1;
                }
                if self.pos == start {
                    return self.err("Expected name");
                }
                Ok(self.s[start..self.pos].iter().collect())
            }
        }
    }

    fn object(&mut self) -> R<Json> {
        let mut m: Vec<(String, Json)> = Vec::new();
        if self.skip_ws()? == Some('}') {
            self.pos += 1;
            return Ok(Json::Object(m));
        }
        loop {
            let k = self.name()?;
            match self.skip_ws()? {
                Some(':') => self.pos += 1,
                Some('=') => {
                    self.check_lenient()?;
                    self.pos += 1;
                    if self.peek_char() == Some('>') {
                        self.pos += 1;
                    }
                }
                _ => return self.err("Expected ':'"),
            }
            let v = self.value()?;
            Json::obj_put(&mut m, k, v);
            match self.skip_ws()? {
                Some('}') => {
                    self.pos += 1;
                    return Ok(Json::Object(m));
                }
                Some(',') => self.pos += 1,
                Some(';') => {
                    self.check_lenient()?;
                    self.pos += 1;
                }
                _ => return self.err("Unterminated object"),
            }
            if self.lenient() && self.skip_ws()? == Some('}') {
                // Gson: a trailing separator before '}' expects a name -> error
                return self.err("Expected name");
            }
        }
    }

    fn array(&mut self) -> R<Json> {
        let mut out = Vec::new();
        match self.skip_ws()? {
            Some(']') => {
                self.pos += 1;
                return Ok(Json::Array(out));
            }
            Some(',') | Some(';') => {
                // lenient: empty element is null
                self.check_lenient()?;
                out.push(Json::Null);
            }
            _ => out.push(self.value()?),
        }
        loop {
            match self.skip_ws()? {
                Some(']') => {
                    self.pos += 1;
                    return Ok(Json::Array(out));
                }
                Some(',') => self.pos += 1,
                Some(';') => {
                    self.check_lenient()?;
                    self.pos += 1;
                }
                _ => return self.err("Unterminated array"),
            }
            match self.skip_ws()? {
                Some(']') | Some(',') | Some(';') => {
                    self.check_lenient()?;
                    out.push(Json::Null);
                    if self.peek_char() == Some(']') {
                        self.pos += 1;
                        return Ok(Json::Array(out));
                    }
                }
                _ => out.push(self.value()?),
            }
        }
    }
}

/// Appends a UTF-16 unit from a `\\u` escape. Lone surrogates cannot be represented in Rust
/// strings and become U+FFFD (such text cannot be written as modified UTF-8 by vanilla either).
fn push_utf16(out: &mut String, v: u16, pending: &mut Option<u16>) {
    if (0xD800..0xDC00).contains(&v) {
        if pending.replace(v).is_some() {
            out.push('\u{FFFD}');
        }
        return;
    }
    if (0xDC00..0xE000).contains(&v) {
        match pending.take() {
            Some(hi) => {
                let c = 0x10000 + (((hi as u32) - 0xD800) << 10) + (v as u32 - 0xDC00);
                out.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
            }
            None => out.push('\u{FFFD}'),
        }
        return;
    }
    if pending.take().is_some() {
        out.push('\u{FFFD}');
    }
    out.push(char::from_u32(v as u32).unwrap_or('\u{FFFD}'));
}

/// Gson peekNumber grammar: -?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?
pub fn is_json_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if b.get(i) == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => {
            i += 1;
            if b.get(i).is_some_and(u8::is_ascii_digit) {
                return false;
            }
        }
        Some(c) if c.is_ascii_digit() => {
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return false,
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if matches!(b.get(i), Some(b'e') | Some(b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+') | Some(b'-')) {
            i += 1;
        }
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    i == b.len()
}

fn parse_doc(s: &str, mode: Mode) -> R<Json> {
    let chars: Vec<char> = s.chars().collect();
    let mut r = Reader { s: &chars, pos: 0, mode };
    if mode == Mode::Lenient {
        // non-execute prefix )]}'\n
        let p: Vec<char> = ")]}'\n".chars().collect();
        if chars.len() >= 5 && chars[..5] == p[..] {
            r.pos = 5;
        }
    }
    if r.skip_ws()?.is_none() {
        // empty document: JsonParser returns JsonNull (lenient) / Gson errors in strict mode
        return if mode == Mode::Lenient { Ok(Json::Null) } else { r.err("End of input") };
    }
    let v = r.value()?;
    // the document must be fully consumed (checked in legacy-strict / strict mode)
    let saved = r.mode;
    if saved == Mode::Lenient {
        r.mode = Mode::Strict;
    }
    match r.skip_ws() {
        Ok(None) => Ok(v),
        _ => Err("Did not consume the entire document.".into()),
    }
}

/// `LenientJsonParser.parse` (`JsonParser.parseString`).
pub fn parse_lenient(s: &str) -> R<Json> {
    parse_doc(s, Mode::Lenient)
}
/// `StrictJsonParser.parse`.
pub fn parse_strict(s: &str) -> R<Json> {
    parse_doc(s, Mode::Strict)
}

// ------------------------------------------------------------------------ writing

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn write_json(out: &mut String, j: &Json, sorted: bool) {
    match j {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(n),
        Json::String(s) => write_string(out, s),
        Json::Array(a) => {
            out.push('[');
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(out, e, sorted);
            }
            out.push(']');
        }
        Json::Object(m) => {
            out.push('{');
            let mut entries: Vec<&(String, Json)> = m.iter().collect();
            if sorted {
                entries.sort_by(|a, b| utf16_cmp(&a.0, &b.0));
            }
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, k);
                out.push(':');
                write_json(out, v, sorted);
            }
            out.push('}');
        }
    }
}

/// `GsonHelper.toStableString`.
pub fn to_stable_string(j: &Json) -> String {
    let mut s = String::new();
    write_json(&mut s, j, true);
    s
}
/// `Gson.toJson` / `JsonElement.toString` (insertion order).
pub fn to_json_string(j: &Json) -> String {
    let mut s = String::new();
    write_json(&mut s, j, false);
    s
}

// ------------------------------------------------------------------------ JsonOps <-> NbtOps

/// Exact integer value of a JSON number (`BigDecimal.longValueExact`), if any.
fn lexical_long_exact(n: &str) -> Option<i64> {
    let (mant, exp) = match n.find(['e', 'E']) {
        Some(i) => (&n[..i], n[i + 1..].parse::<i64>().ok()?),
        None => (n, 0),
    };
    let neg = mant.starts_with('-');
    let mant = mant.trim_start_matches('-');
    let (int_part, frac) = match mant.find('.') {
        Some(i) => (&mant[..i], &mant[i + 1..]),
        None => (mant, ""),
    };
    let mut digits: String = format!("{int_part}{frac}");
    let mut scale = frac.len() as i64 - exp;
    // drop trailing zeros while scale > 0
    while scale > 0 && digits.ends_with('0') {
        digits.pop();
        scale -= 1;
    }
    if scale > 0 {
        return None;
    }
    if scale < -40 {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    let mut s = digits.to_owned();
    if !s.is_empty() {
        for _ in 0..(-scale) {
            s.push('0');
        }
    }
    if s.is_empty() {
        return Some(0);
    }
    if s.len() > 19 {
        return None;
    }
    let v: i128 = s.parse().ok()?;
    let v = if neg { -v } else { v };
    i64::try_from(v).ok()
}

/// `JsonOps.convertTo(NbtOps, json)`. `null` has no NBT form (vanilla stores an `EndTag`);
/// it is returned as `None` and dropped by containers.
pub fn json_to_value(j: &Json) -> Option<Value> {
    Some(match j {
        Json::Null => return None,
        Json::Bool(b) => Value::Byte(*b as i8),
        Json::String(s) => Value::String(s.clone()),
        Json::Number(n) => match lexical_long_exact(n) {
            Some(l) => {
                if l as i8 as i64 == l {
                    Value::Byte(l as i8)
                } else if l as i16 as i64 == l {
                    Value::Short(l as i16)
                } else if l as i32 as i64 == l {
                    Value::Int(l as i32)
                } else {
                    Value::Long(l)
                }
            }
            None => {
                let d: f64 = n.parse().unwrap_or(0.0);
                if (d as f32) as f64 == d { Value::Float(d as f32) } else { Value::Double(d) }
            }
        },
        Json::Array(a) => Value::List(a.iter().filter_map(json_to_value).collect()),
        Json::Object(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                if let Some(v) = json_to_value(v) {
                    out.insert(k.clone(), v);
                }
            }
            Value::Compound(out)
        }
    })
}

/// Java `Float.toString` / `Double.toString` shortest-repr formatting.
pub fn java_double_string(d: f64) -> String {
    java_fp_string(d, format!("{:e}", d))
}
pub fn java_float_string(f: f32) -> String {
    java_fp_string(f as f64, format!("{:e}", f))
}
fn java_fp_string(d: f64, sci: String) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if d == 0.0 {
        return if d.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // sci like "1.2345e3" (shortest round-trip digits)
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let a = d.abs();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if (1e-3..1e7).contains(&a) {
        // plain notation
        let point = exp + 1; // digits before the decimal point
        if point <= 0 {
            out.push_str("0.");
            for _ in 0..(-point) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let p = point as usize;
            if digits.len() <= p {
                out.push_str(&digits);
                for _ in digits.len()..p {
                    out.push('0');
                }
                out.push_str(".0");
            } else {
                out.push_str(&digits[..p]);
                out.push('.');
                out.push_str(&digits[p..]);
            }
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        if digits.len() > 1 {
            out.push_str(&digits[1..]);
        } else {
            out.push('0');
        }
        out.push('E');
        out.push_str(&exp.to_string());
    }
    out
}

/// `NbtOps.convertTo(JsonOps, value)` (`Dynamic.convert(JsonOps.INSTANCE)`).
pub fn value_to_json(v: &Value) -> Json {
    match v {
        Value::Byte(b) => Json::Number(b.to_string()),
        Value::Short(b) => Json::Number(b.to_string()),
        Value::Int(b) => Json::Number(b.to_string()),
        Value::Long(b) => Json::Number(b.to_string()),
        Value::Float(f) => Json::Number(java_float_string(*f)),
        Value::Double(d) => Json::Number(java_double_string(*d)),
        Value::String(s) => Json::String(s.clone()),
        Value::ByteArray(a) => Json::Array(a.iter().map(|x| Json::Number(x.to_string())).collect()),
        Value::IntArray(a) => Json::Array(a.iter().map(|x| Json::Number(x.to_string())).collect()),
        Value::LongArray(a) => Json::Array(a.iter().map(|x| Json::Number(x.to_string())).collect()),
        Value::List(l) => Json::Array(l.iter().map(value_to_json).collect()),
        Value::Compound(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), value_to_json(v))).collect()),
    }
}

// ------------------------------------------------------------------------ LegacyComponentDataFixUtils

pub fn text_component_json(text: &str) -> String {
    to_stable_string(&Json::Object(vec![("text".into(), Json::String(text.into()))]))
}
pub fn translatable_component_json(key: &str) -> String {
    to_stable_string(&Json::Object(vec![("translate".into(), Json::String(key.into()))]))
}
pub fn empty_component() -> Value {
    Value::String(text_component_json(""))
}
pub fn plain_text_component(text: &str) -> Value {
    Value::String(text_component_json(text))
}
pub fn translatable_component(key: &str) -> Value {
    Value::String(translatable_component_json(key))
}

/// `LegacyComponentDataFixUtils.rewriteFromLenient`
pub fn rewrite_from_lenient(s: &str) -> String {
    if s.is_empty() || s == "null" {
        return text_component_json("");
    }
    let first = s.chars().next().unwrap();
    let last = s.chars().last().unwrap();
    if ((first == '"' && last == '"') || (first == '{' && last == '}') || (first == '[' && last == ']'))
        && let Ok(j) = parse_lenient(s)
    {
        if j.is_primitive() {
            return text_component_json(&j.primitive_string().unwrap_or_default());
        }
        return to_stable_string(&j);
    }
    text_component_json(s)
}

/// `LegacyComponentDataFixUtils.isStrictlyValidJson`
pub fn is_strictly_valid_json(v: &Value) -> bool {
    v.as_str().is_some_and(|s| parse_strict(s).is_ok())
}

/// `LegacyComponentDataFixUtils.extractTranslationString`
pub fn extract_translation_string(s: &str) -> Option<String> {
    match parse_lenient(s) {
        Ok(Json::Object(m)) => m
            .iter()
            .find(|(k, _)| k == "translate")
            .and_then(|(_, v)| v.primitive_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_and_strict() {
        assert_eq!(parse_lenient(r#"{"text":"a"}"#).unwrap().get("text").unwrap().as_str(), Some("a"));
        assert_eq!(parse_lenient("{text:hello}").unwrap().get("text").unwrap().as_str(), Some("hello"));
        assert!(parse_strict("{text:hello}").is_err());
        assert_eq!(parse_lenient("").unwrap(), Json::Null);
        assert!(parse_lenient("{} x").is_err());
        assert_eq!(parse_lenient("'x'").unwrap(), Json::String("x".into()));
        assert_eq!(parse_lenient("TRUE").unwrap(), Json::Bool(true));
        assert!(parse_strict("TRUE").is_err());
        assert_eq!(parse_lenient("01").unwrap(), Json::String("01".into()));
        assert_eq!(parse_lenient("1.50").unwrap(), Json::Number("1.50".into()));
        assert_eq!(parse_lenient("plain text").ok(), None);
    }

    #[test]
    fn stable_string() {
        let j = parse_lenient(r#"{"text":"x","bold":true,"extra":["a\n"]}"#).unwrap();
        assert_eq!(to_stable_string(&j), r#"{"bold":true,"extra":["a\n"],"text":"x"}"#);
        assert_eq!(rewrite_from_lenient("hello"), r#"{"text":"hello"}"#);
        assert_eq!(rewrite_from_lenient("\"hello\""), r#"{"text":"hello"}"#);
        assert_eq!(rewrite_from_lenient(""), r#"{"text":""}"#);
    }

    #[test]
    fn numbers_to_nbt() {
        assert!(matches!(json_to_value(&Json::Number("1".into())), Some(Value::Byte(1))));
        assert!(matches!(json_to_value(&Json::Number("1.0".into())), Some(Value::Byte(1))));
        assert!(matches!(json_to_value(&Json::Number("300".into())), Some(Value::Short(300))));
        assert!(matches!(json_to_value(&Json::Number("1.5".into())), Some(Value::Float(_))));
        assert!(matches!(json_to_value(&Json::Number("0.1".into())), Some(Value::Double(_))));
        assert!(matches!(json_to_value(&Json::Number("1e2".into())), Some(Value::Byte(100))));
        assert!(matches!(json_to_value(&Json::Number("-0".into())), Some(Value::Byte(0))));
    }

    #[test]
    fn java_doubles() {
        assert_eq!(java_double_string(1.0), "1.0");
        assert_eq!(java_double_string(0.1), "0.1");
        assert_eq!(java_double_string(1e7), "1.0E7");
        assert_eq!(java_double_string(1.5e-4), "1.5E-4");
        assert_eq!(java_double_string(123456.0), "123456.0");
        assert_eq!(java_float_string(0.3), "0.3");
    }
}
