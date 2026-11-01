//! Stringified NBT (SNBT): writer and parser for the core grammar
//! (compounds, lists, typed arrays, suffixed numbers, booleans, quoted/unquoted strings).
//! Extended 1.21.5+ operations (`bool(..)`, `uuid(..)`, hex/binary literals) are not yet supported.

use crate::tag::{Compound, List, Tag};
use crate::{NbtError, Result};
use std::fmt::Write;

fn is_unquoted_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')
}

fn quote(out: &mut String, s: &str) {
    let q = if s.contains('"') && !s.contains('\'') {
        '\''
    } else {
        '"'
    };
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(q);
}

fn key(out: &mut String, k: &str) {
    if !k.is_empty() && k.chars().all(is_unquoted_char) {
        out.push_str(k);
    } else {
        quote(out, k);
    }
}

fn f64_str(v: f64) -> String {
    if v.is_finite() && v == v.trunc() && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

pub fn to_snbt(tag: &Tag) -> String {
    let mut s = String::new();
    write_tag(&mut s, tag);
    s
}

fn write_tag(out: &mut String, tag: &Tag) {
    match tag {
        Tag::Byte(v) => write!(out, "{v}b").unwrap(),
        Tag::Short(v) => write!(out, "{v}s").unwrap(),
        Tag::Int(v) => write!(out, "{v}").unwrap(),
        Tag::Long(v) => write!(out, "{v}L").unwrap(),
        Tag::Float(v) => write!(out, "{}f", f64_str(*v as f64)).unwrap(),
        Tag::Double(v) => write!(out, "{}d", f64_str(*v)).unwrap(),
        Tag::String(s) => quote(out, s),
        Tag::ByteArray(v) => array(out, "B", v.iter().map(|x| format!("{x}B"))),
        Tag::IntArray(v) => array(out, "I", v.iter().map(|x| x.to_string())),
        Tag::LongArray(v) => array(out, "L", v.iter().map(|x| format!("{x}L"))),
        Tag::List(l) => {
            out.push('[');
            for (i, t) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_tag(out, &t);
            }
            out.push(']');
        }
        Tag::Compound(c) => write_compound(out, c),
    }
}

fn write_compound(out: &mut String, c: &Compound) {
    out.push('{');
    for (i, (k, v)) in c.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        key(out, k);
        out.push(':');
        write_tag(out, v);
    }
    out.push('}');
}

fn array(out: &mut String, p: &str, items: impl Iterator<Item = String>) {
    write!(out, "[{p};").unwrap();
    for (i, s) in items.enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&s);
    }
    out.push(']');
}

/// Parse SNBT text into a tag.
pub fn parse_snbt(s: &str) -> Result<Tag> {
    let mut p = Parser {
        s: s.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let t = p.value()?;
    p.ws();
    if p.pos != p.s.len() {
        return Err(p.err("trailing characters"));
    }
    Ok(t)
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn err(&self, msg: &str) -> NbtError {
        NbtError::Snbt {
            pos: self.pos,
            msg: msg.to_owned(),
        }
    }
    fn ws(&mut self) {
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }
    fn expect(&mut self, c: u8) -> Result<()> {
        self.ws();
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(&format!("expected '{}'", c as char)))
        }
    }
    fn value(&mut self) -> Result<Tag> {
        self.ws();
        self.depth += 1;
        if self.depth > 512 {
            return Err(NbtError::TooDeep(512));
        }
        let r = match self.peek() {
            Some(b'{') => self.compound().map(Tag::Compound),
            Some(b'[') => self.list_or_array(),
            Some(b'"') | Some(b'\'') => self.quoted().map(Tag::String),
            Some(_) => self.scalar(),
            None => Err(self.err("unexpected end")),
        };
        self.depth -= 1;
        r
    }
    fn compound(&mut self) -> Result<Compound> {
        self.expect(b'{')?;
        let mut c = Compound::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(c);
        }
        loop {
            self.ws();
            let k = match self.peek() {
                Some(b'"') | Some(b'\'') => self.quoted()?,
                _ => self.unquoted()?.to_owned(),
            };
            self.expect(b':')?;
            let v = self.value()?;
            c.insert(k, v);
            self.ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(c);
                }
                _ => return Err(self.err("expected ',' or '}'")),
            }
        }
    }
    fn list_or_array(&mut self) -> Result<Tag> {
        self.expect(b'[')?;
        let rest = &self.s[self.pos..];
        if rest.len() >= 2 && rest[1] == b';' && matches!(rest[0], b'B' | b'I' | b'L') {
            let kind = rest[0];
            self.pos += 2;
            let mut items = Vec::new();
            loop {
                self.ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    break;
                }
                let v = self.scalar()?;
                items.push(
                    v.as_i64()
                        .ok_or_else(|| self.err("non-numeric array element"))?,
                );
                self.ws();
                if self.peek() == Some(b',') {
                    self.pos += 1;
                }
            }
            return Ok(match kind {
                b'B' => Tag::ByteArray(items.into_iter().map(|x| x as i8).collect()),
                b'I' => Tag::IntArray(items.into_iter().map(|x| x as i32).collect()),
                _ => Tag::LongArray(items),
            });
        }
        let mut tags = Vec::new();
        loop {
            self.ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                break;
            }
            tags.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {}
                _ => return Err(self.err("expected ',' or ']'")),
            }
        }
        Ok(Tag::List(List::from_tags(tags)))
    }
    fn quoted(&mut self) -> Result<String> {
        let q = self.s[self.pos];
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let c = self.peek().ok_or_else(|| self.err("unterminated string"))?;
            self.pos += 1;
            if c == q {
                break;
            }
            if c == b'\\' {
                let e = self.peek().ok_or_else(|| self.err("bad escape"))?;
                self.pos += 1;
                match e {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b's' => out.push(b' '),
                    b'\\' | b'"' | b'\'' => out.push(e),
                    b'u' | b'x' => {
                        let n = if e == b'u' { 4 } else { 2 };
                        let hex = std::str::from_utf8(
                            self.s
                                .get(self.pos..self.pos + n)
                                .ok_or_else(|| self.err("bad escape"))?,
                        )
                        .map_err(|_| self.err("bad escape"))?;
                        let cp =
                            u32::from_str_radix(hex, 16).map_err(|_| self.err("bad escape"))?;
                        self.pos += n;
                        let ch = char::from_u32(cp).ok_or_else(|| self.err("bad escape"))?;
                        let mut b = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
                    }
                    _ => return Err(self.err("bad escape")),
                }
            } else {
                out.push(c);
            }
        }
        String::from_utf8(out).map_err(|_| self.err("invalid utf-8"))
    }
    fn unquoted(&mut self) -> Result<&str> {
        let start = self.pos;
        while self.pos < self.s.len() && is_unquoted_char(self.s[self.pos] as char) {
            self.pos += 1;
        }
        if start == self.pos {
            return Err(self.err("expected value"));
        }
        Ok(std::str::from_utf8(&self.s[start..self.pos]).unwrap())
    }
    fn scalar(&mut self) -> Result<Tag> {
        let tok = self.unquoted()?.to_owned();
        Ok(parse_scalar(&tok))
    }
}

fn parse_scalar(tok: &str) -> Tag {
    match tok {
        "true" => return Tag::Byte(1),
        "false" => return Tag::Byte(0),
        _ => {}
    }
    let lower = tok.to_ascii_lowercase();
    let (body, suffix) = match lower.chars().last() {
        Some(c @ ('b' | 's' | 'l' | 'f' | 'd')) => (&tok[..tok.len() - 1], Some(c)),
        _ => (tok, None),
    };
    let body = body.replace('_', "");
    let r = match suffix {
        Some('b') => body.parse::<i8>().ok().map(Tag::Byte),
        Some('s') => body.parse::<i16>().ok().map(Tag::Short),
        Some('l') => body.parse::<i64>().ok().map(Tag::Long),
        Some('f') => body.parse::<f32>().ok().map(Tag::Float),
        Some('d') => body.parse::<f64>().ok().map(Tag::Double),
        _ => body.parse::<i32>().ok().map(Tag::Int).or_else(|| {
            if body.contains('.') || body.contains('e') || body.contains('E') {
                body.parse::<f64>().ok().map(Tag::Double)
            } else {
                None
            }
        }),
    };
    r.unwrap_or_else(|| Tag::String(tok.to_owned()))
}
