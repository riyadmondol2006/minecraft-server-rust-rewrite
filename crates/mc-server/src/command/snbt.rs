//! SNBT reading from a command [`StringReader`] (vanilla 26.3 `TagParser` / `SnbtGrammar`):
//! numbers with signedness/type suffixes, hex (`0x`) and binary (`0b`) integers, underscores,
//! floats, booleans, quoted strings with escapes (`\n`, `\x41`, `\u0041`, `\U00000041`),
//! unquoted strings, lists (heterogeneous allowed), typed arrays `[B;…]`/`[I;…]`/`[L;…]`,
//! compounds, and the `bool(…)` / `uuid(…)` operations.
//!
//! Semantics follow the grammar; error messages use vanilla's `snbt.parser.*` keys but the
//! packrat parser's choice of *which* error to report for malformed input is approximated
//! (vanilla reports the furthest failure with suggestions).
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, List, Tag};
use mc_protocol::Component;

use super::reader::{CResult, CmdError, StringReader};

const MAX_DEPTH: usize = 512;

fn err(r: &StringReader, key: &str) -> CmdError {
    CmdError::tr(key, vec![]).with_context(r)
}

fn err_arg(r: &StringReader, key: &str, a: &str) -> CmdError {
    CmdError::tr(key, vec![Component::text(a)]).with_context(r)
}

fn is_unquoted(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')
}

fn can_start_number(c: char) -> bool {
    matches!(c, '+' | '-' | '.' | '0'..='9')
}

/// vanilla `TagParser.parseCompoundAsArgument`
pub fn read_compound(r: &mut StringReader) -> CResult<Compound> {
    r.skip_whitespace();
    if !r.can_read() || r.peek() != '{' {
        return Err(err_arg(r, "parsing.expected", "{"));
    }
    match read_value(r, 0)? {
        Tag::Compound(c) => Ok(c),
        _ => unreachable!(),
    }
}

/// vanilla `TagParser.parseAsArgument` (any tag)
pub fn read_tag(r: &mut StringReader) -> CResult<Tag> {
    read_value(r, 0)
}

/// Parse a complete SNBT string (vanilla `TagParser.parseCompoundFully`-like; trailing text is
/// an error).
pub fn parse_full(s: &str) -> CResult<Tag> {
    let mut r = StringReader::new(s);
    let t = read_value(&mut r, 0)?;
    r.skip_whitespace();
    if r.can_read() {
        return Err(err(&r, "argument.nbt.trailing"));
    }
    Ok(t)
}

fn read_value(r: &mut StringReader, depth: usize) -> CResult<Tag> {
    if depth > MAX_DEPTH {
        return Err(err(r, "snbt.parser.too_deep"));
    }
    r.skip_whitespace();
    if !r.can_read() {
        return Err(err(r, "argument.nbt.expected.value"));
    }
    match r.peek() {
        '{' => read_compound_body(r, depth),
        '[' => read_list_or_array(r, depth),
        '"' | '\'' => Ok(Tag::String(read_quoted(r)?)),
        c if can_start_number(c) => read_number(r),
        _ => {
            let start = r.cursor;
            let word = r.read_unquoted_string();
            if word.is_empty() {
                return Err(err(r, "argument.nbt.expected.value"));
            }
            match word.as_str() {
                "true" => return Ok(Tag::Byte(1)),
                "false" => return Ok(Tag::Byte(0)),
                _ => {}
            }
            // operations: bool(x), uuid(x) (an optional term: whitespace is only consumed when
            // a '(' follows)
            let after = r.cursor;
            r.skip_whitespace();
            if r.can_read() && r.peek() == '(' {
                return read_operation(r, start, &word, depth);
            }
            r.cursor = after;
            Ok(Tag::String(word))
        }
    }
}

fn read_operation(r: &mut StringReader, start: usize, name: &str, depth: usize) -> CResult<Tag> {
    r.skip(); // (
    let mut args = Vec::new();
    r.skip_whitespace();
    if r.can_read() && r.peek() != ')' {
        loop {
            args.push(read_value(r, depth + 1)?);
            r.skip_whitespace();
            if r.can_read() && r.peek() == ',' {
                r.skip();
                continue;
            }
            break;
        }
    }
    r.expect(')')?;
    match (name, args.as_slice()) {
        ("bool", [v]) => match v {
            Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_) => {
                Ok(Tag::Byte((v.as_f64().unwrap_or(0.0) != 0.0) as i8))
            }
            _ => {
                r.cursor = start;
                Err(err(r, "snbt.parser.expected_number_or_boolean"))
            }
        },
        ("uuid", [Tag::String(s)]) => match uuid::Uuid::parse_str(s) {
            Ok(u) => {
                let (a, b) = u.as_u64_pair();
                Ok(Tag::IntArray(vec![(a >> 32) as i32, a as i32, (b >> 32) as i32, b as i32]))
            }
            Err(_) => {
                r.cursor = start;
                Err(err(r, "snbt.parser.expected_string_uuid"))
            }
        },
        _ => {
            r.cursor = start;
            Err(err_arg(r, "snbt.parser.no_such_operation", &format!("{name}/{}", args.len())))
        }
    }
}

fn read_quoted(r: &mut StringReader) -> CResult<String> {
    let q = r.read();
    let mut out = String::new();
    loop {
        if !r.can_read() {
            return Err(err(r, "parsing.quote.expected.end"));
        }
        let c = r.read();
        if c == q {
            return Ok(out);
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        if !r.can_read() {
            return Err(err(r, "parsing.quote.expected.end"));
        }
        let e = r.read();
        match e {
            '\\' | '"' | '\'' => out.push(e),
            'b' => out.push('\u{8}'),
            's' => out.push(' '),
            't' => out.push('\t'),
            'n' => out.push('\n'),
            'f' => out.push('\u{c}'),
            'r' => out.push('\r'),
            'x' | 'u' | 'U' => {
                let n = match e {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let mut hex = String::new();
                for _ in 0..n {
                    if !r.can_read() || !r.peek().is_ascii_hexdigit() {
                        return Err(err_arg(r, "snbt.parser.expected_hex_escape", &n.to_string()));
                    }
                    hex.push(r.read());
                }
                let cp = u32::from_str_radix(&hex, 16).unwrap_or(0);
                match char::from_u32(cp) {
                    Some(ch) => out.push(ch),
                    None => return Err(err_arg(r, "snbt.parser.invalid_codepoint", &format!("{cp:X}"))),
                }
            }
            'N' => {
                // \N{UNICODE NAME}: names need the Unicode name table (ICU in vanilla)
                return Err(err(r, "snbt.parser.invalid_character_name"));
            }
            other => {
                r.cursor -= 1;
                return Err(err_arg(r, "parsing.quote.escape", &other.to_string()));
            }
        }
    }
}

fn read_key(r: &mut StringReader) -> CResult<String> {
    r.skip_whitespace();
    if !r.can_read() {
        return Err(err(r, "argument.nbt.expected.key"));
    }
    if r.peek() == '"' || r.peek() == '\'' {
        return read_quoted(r);
    }
    let k = r.read_unquoted_string();
    if k.is_empty() {
        return Err(err(r, "argument.nbt.expected.key"));
    }
    Ok(k)
}

fn read_compound_body(r: &mut StringReader, depth: usize) -> CResult<Tag> {
    r.expect('{')?;
    let mut c = Compound::new();
    r.skip_whitespace();
    while r.can_read() && r.peek() != '}' {
        let start = r.cursor;
        let k = read_key(r)?;
        if k.is_empty() {
            r.cursor = start;
            return Err(err(r, "snbt.parser.empty_key"));
        }
        r.skip_whitespace();
        r.expect(':')?;
        let v = read_value(r, depth + 1)?;
        c.insert(k, v);
        r.skip_whitespace();
        if r.can_read() && r.peek() == ',' {
            r.skip();
            r.skip_whitespace();
            continue;
        }
        break;
    }
    r.skip_whitespace();
    r.expect('}')?;
    Ok(Tag::Compound(c))
}

fn read_list_or_array(r: &mut StringReader, depth: usize) -> CResult<Tag> {
    r.expect('[')?;
    // typed arrays: [B; ...], [I; ...], [L; ...]
    if r.can_read_n(2) && matches!(r.peek(), 'B' | 'I' | 'L') && r.peek_at(1) == ';' {
        let ty = r.read();
        r.skip();
        let mut vals: Vec<Tag> = Vec::new();
        r.skip_whitespace();
        while r.can_read() && r.peek() != ']' {
            let start = r.cursor;
            let v = read_value(r, depth + 1)?;
            let ok = match ty {
                'B' => matches!(v, Tag::Byte(_)) || matches!(v, Tag::Int(_) | Tag::Short(_)),
                'I' => matches!(v, Tag::Byte(_) | Tag::Short(_) | Tag::Int(_)),
                _ => matches!(v, Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_)),
            };
            if !ok {
                r.cursor = start;
                return Err(err(r, "snbt.parser.invalid_array_element_type"));
            }
            vals.push(v);
            r.skip_whitespace();
            if r.can_read() && r.peek() == ',' {
                r.skip();
                r.skip_whitespace();
                continue;
            }
            break;
        }
        r.skip_whitespace();
        r.expect(']')?;
        return Ok(match ty {
            'B' => Tag::ByteArray(vals.iter().map(|v| v.as_i64().unwrap_or(0) as i8).collect()),
            'I' => Tag::IntArray(vals.iter().map(|v| v.as_i64().unwrap_or(0) as i32).collect()),
            _ => Tag::LongArray(vals.iter().map(|v| v.as_i64().unwrap_or(0)).collect()),
        });
    }
    let mut items = Vec::new();
    r.skip_whitespace();
    while r.can_read() && r.peek() != ']' {
        items.push(read_value(r, depth + 1)?);
        r.skip_whitespace();
        if r.can_read() && r.peek() == ',' {
            r.skip();
            r.skip_whitespace();
            continue;
        }
        break;
    }
    r.skip_whitespace();
    r.expect(']')?;
    Ok(Tag::List(List::from_tags(items)))
}

/// Numbers (vanilla `SnbtGrammar` integer/float literals). A token that starts like a number
/// but does not parse as one is an unquoted string when it is a valid unquoted string (vanilla
/// grammar alternative), except that strings may not start with number characters.
fn read_number(r: &mut StringReader) -> CResult<Tag> {
    let start = r.cursor;
    let tok_start = r.cursor;
    while r.can_read() && is_unquoted(r.peek()) {
        r.skip();
    }
    let tok = r.slice(tok_start, r.cursor);
    match parse_number_token(&tok) {
        Ok(t) => Ok(t),
        Err(key) => {
            r.cursor = start;
            Err(err(r, key))
        }
    }
}

fn strip_underscores(s: &str) -> Result<String, &'static str> {
    if s.starts_with('_') || s.ends_with('_') {
        return Err("snbt.parser.underscore_not_allowed");
    }
    Ok(s.replace('_', ""))
}

/// Parse one number token; `Err(translation key)` on failure.
pub fn parse_number_token(tok: &str) -> Result<Tag, &'static str> {
    let (neg, body) = match tok.as_bytes().first() {
        Some(b'-') => (true, &tok[1..]),
        Some(b'+') => (false, &tok[1..]),
        _ => (false, tok),
    };
    let lower = body.to_ascii_lowercase();
    // hex / binary integers
    let radix_prefix = if lower.starts_with("0x") {
        Some(16)
    } else if lower.starts_with("0b") && lower.len() > 2 && lower[2..].chars().next().is_some_and(|c| c == '0' || c == '1' || c == '_') {
        Some(2)
    } else {
        None
    };
    if let Some(radix) = radix_prefix {
        let rest = &body[2..];
        let (digits, signed, ty) = split_int_suffix(rest, radix);
        if digits.is_empty() {
            return Err(if radix == 16 { "snbt.parser.expected_hex_numeral" } else { "snbt.parser.expected_binary_numeral" });
        }
        let digits = strip_underscores(digits)?;
        let signed = signed.unwrap_or(false);
        return make_int(neg, &digits, radix, signed, ty.unwrap_or('i'));
    }
    // decimal: integer or float
    let is_floaty = lower.contains('.')
        || (lower.contains('e') && !lower.ends_with('e') && lower.chars().any(|c| c.is_ascii_digit()) && !lower.starts_with('e'));
    let last = lower.chars().last().unwrap_or(' ');
    if is_floaty
        || ((last == 'f' || last == 'd') && lower[..lower.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '_') && lower.len() > 1)
    {
        let (num, suffix) = match last {
            'f' | 'd' => (&body[..body.len() - 1], Some(last)),
            _ => (body, None),
        };
        let clean = strip_underscores(num)?;
        if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '-' | '+')) {
            return Err("snbt.parser.expected_decimal_numeral");
        }
        let s = if neg { format!("-{clean}") } else { clean };
        let v: f64 = s.parse().map_err(|_| "snbt.parser.expected_decimal_numeral")?;
        return Ok(match suffix {
            Some('f') => {
                let f = v as f32;
                if !f.is_finite() {
                    return Err("snbt.parser.infinity_not_allowed");
                }
                Tag::Float(f)
            }
            _ => {
                if !v.is_finite() {
                    return Err("snbt.parser.infinity_not_allowed");
                }
                Tag::Double(v)
            }
        });
    }
    let (digits, signed, ty) = split_int_suffix(body, 10);
    if digits.is_empty() {
        return Err("snbt.parser.expected_decimal_numeral");
    }
    let digits = strip_underscores(digits)?;
    if digits.len() > 1 && digits.starts_with('0') {
        return Err("snbt.parser.leading_zero_not_allowed");
    }
    make_int(neg, &digits, 10, signed.unwrap_or(true), ty.unwrap_or('i'))
}

/// Split `digits[s|u][b|s|i|l]`.
fn split_int_suffix(s: &str, radix: u32) -> (&str, Option<bool>, Option<char>) {
    let lower = s.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut end = s.len();
    let mut ty = None;
    let mut signed = None;
    // for hex, `b` is a digit: a byte suffix needs the signedness prefix (`0xffub`)
    let hex_byte_ok = radix != 16 || (end >= 2 && matches!(b[end - 2], b's' | b'u'));
    if end > 0 && matches!(b[end - 1], b'b' | b's' | b'i' | b'l') && (b[end - 1] != b'b' || hex_byte_ok) {
        ty = Some(b[end - 1] as char);
        end -= 1;
        if end > 0 && matches!(b[end - 1], b's' | b'u') {
            signed = Some(b[end - 1] == b's');
            end -= 1;
        }
    }
    (&s[..end], signed, ty)
}

fn make_int(neg: bool, digits: &str, radix: u32, signed: bool, ty: char) -> Result<Tag, &'static str> {
    if !signed && neg {
        return Err("snbt.parser.expected_non_negative_number");
    }
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return Err(match radix {
            16 => "snbt.parser.expected_hex_numeral",
            2 => "snbt.parser.expected_binary_numeral",
            _ => "snbt.parser.expected_decimal_numeral",
        });
    }
    let mag = u128::from_str_radix(digits, radix).map_err(|_| "snbt.parser.number_parse_failure")?;
    let v: i128 = if neg { -(mag as i128) } else { mag as i128 };
    let fail = "snbt.parser.number_parse_failure";
    Ok(match (ty, signed) {
        ('b', true) => Tag::Byte(i8::try_from(v).map_err(|_| fail)?),
        ('s', true) => Tag::Short(i16::try_from(v).map_err(|_| fail)?),
        ('i', true) => Tag::Int(i32::try_from(v).map_err(|_| fail)?),
        ('l', true) => Tag::Long(i64::try_from(v).map_err(|_| fail)?),
        ('b', false) => Tag::Byte(u8::try_from(v).map_err(|_| fail)? as i8),
        ('s', false) => Tag::Short(u16::try_from(v).map_err(|_| fail)? as i16),
        ('i', false) => Tag::Int(u32::try_from(v).map_err(|_| fail)? as i32),
        (_, false) => Tag::Long(u64::try_from(v).map_err(|_| fail)? as i64),
        _ => return Err("snbt.parser.expected_integer_type"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Tag {
        parse_full(s).unwrap_or_else(|e| panic!("{s}: {}", e.plain()))
    }

    #[test]
    fn numbers() {
        assert_eq!(p("1"), Tag::Int(1));
        assert_eq!(p("-5"), Tag::Int(-5));
        assert_eq!(p("3b"), Tag::Byte(3));
        assert_eq!(p("200ub"), Tag::Byte(200u8 as i8));
        assert_eq!(p("0xFF"), Tag::Int(255));
        assert_eq!(p("0xffub"), Tag::Byte(-1i8));
        assert_eq!(p("0x7fsb"), Tag::Byte(127));
        assert!(parse_full("0xffsb").is_err()); // signed byte must fit
        assert_eq!(p("0b101"), Tag::Int(5));
        assert_eq!(p("1_000"), Tag::Int(1000));
        assert_eq!(p("10L"), Tag::Long(10));
        assert_eq!(p("1.5"), Tag::Double(1.5));
        assert_eq!(p("2f"), Tag::Float(2.0));
        assert_eq!(p("1e3"), Tag::Double(1000.0));
        assert_eq!(p(".5d"), Tag::Double(0.5));
        assert_eq!(p("true"), Tag::Byte(1));
        assert!(parse_full("012").is_err());
        assert!(parse_full("-1ub").is_err());
    }

    #[test]
    fn structures() {
        let t = p("{a:1,b:\"x\\ny\",c:[1,2,3],d:[I;1,2],e:{f:'g'},h:[1,\"a\"],u:uuid(\"00000001-0000-0002-0000-000300000004\")}");
        let c = t.as_compound().unwrap();
        assert_eq!(c.get("b"), Some(&Tag::String("x\ny".into())));
        assert_eq!(c.get("c"), Some(&Tag::List(List::Int(vec![1, 2, 3]))));
        assert_eq!(c.get("d"), Some(&Tag::IntArray(vec![1, 2])));
        assert_eq!(c.get("u"), Some(&Tag::IntArray(vec![1, 2, 3, 4])));
        assert!(matches!(c.get("h"), Some(Tag::List(List::Compound(_)))));
        assert_eq!(p("{a:bool(2)}").as_compound().unwrap().get("a"), Some(&Tag::Byte(1)));
        assert_eq!(p("{}"), Tag::Compound(Compound::new()));
        assert!(parse_full("{a:1").is_err());
    }
}
