//! Brigadier `StringReader` and `CommandSyntaxException` (com.mojang.brigadier), with the
//! Minecraft translations of Brigadier's built-in exceptions (`BrigadierExceptions`).
//!
//! OWNERSHIP: agent C.

use mc_protocol::Component;

/// vanilla `CommandSyntaxException`: a message (chat component) and, when it came from parsing,
/// the input and cursor for the "...<--[HERE]" context line.
#[derive(Clone, Debug)]
pub struct CmdError {
    /// boxed: errors travel through every parser's `Result`, keep them pointer-sized
    pub message: Box<Component>,
    pub input: Option<String>,
    pub cursor: i32,
}

impl CmdError {
    pub fn new(message: Component) -> CmdError {
        CmdError { message: Box::new(message), input: None, cursor: -1 }
    }
    pub fn tr(key: &str, args: Vec<Component>) -> CmdError {
        CmdError::new(Component::translatable(key, args))
    }
    pub fn with_context(mut self, r: &StringReader) -> CmdError {
        self.input = Some(r.string.clone());
        self.cursor = r.cursor as i32;
        self
    }
    pub fn at(mut self, input: &str, cursor: usize) -> CmdError {
        self.input = Some(input.to_owned());
        self.cursor = cursor as i32;
        self
    }
    /// vanilla `CommandSyntaxException.getMessage()` (plain text, English)
    pub fn plain(&self) -> String {
        let mut s = self.message.to_plain();
        if let Some(ctx) = self.context() {
            s.push_str(&format!(" at position {}: {ctx}", self.cursor));
        }
        s
    }
    /// vanilla `getContext()`: up to 10 characters before the cursor + `<--[HERE]`
    pub fn context(&self) -> Option<String> {
        let input = self.input.as_ref()?;
        if self.cursor < 0 {
            return None;
        }
        let chars: Vec<char> = input.chars().collect();
        let cursor = (self.cursor as usize).min(chars.len());
        let mut out = String::new();
        if cursor > 10 {
            out.push_str("...");
        }
        out.extend(&chars[cursor.saturating_sub(10)..cursor]);
        out.push_str("<--[HERE]");
        Some(out)
    }
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.plain())
    }
}

pub type CResult<T> = Result<T, CmdError>;

fn t(s: impl Into<String>) -> Component {
    Component::text(s)
}

/// Brigadier built-in exceptions (Minecraft keys from `BrigadierExceptions`).
pub mod ex {
    use super::*;
    pub fn expected_int(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.int.expected", vec![]).with_context(r)
    }
    pub fn invalid_int(r: &StringReader, v: &str) -> CmdError {
        CmdError::tr("parsing.int.invalid", vec![t(v)]).with_context(r)
    }
    pub fn expected_long(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.long.expected", vec![]).with_context(r)
    }
    pub fn invalid_long(r: &StringReader, v: &str) -> CmdError {
        CmdError::tr("parsing.long.invalid", vec![t(v)]).with_context(r)
    }
    pub fn expected_double(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.double.expected", vec![]).with_context(r)
    }
    pub fn invalid_double(r: &StringReader, v: &str) -> CmdError {
        CmdError::tr("parsing.double.invalid", vec![t(v)]).with_context(r)
    }
    pub fn expected_float(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.float.expected", vec![]).with_context(r)
    }
    pub fn invalid_float(r: &StringReader, v: &str) -> CmdError {
        CmdError::tr("parsing.float.invalid", vec![t(v)]).with_context(r)
    }
    pub fn expected_bool(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.bool.expected", vec![]).with_context(r)
    }
    pub fn invalid_bool(r: &StringReader, v: &str) -> CmdError {
        CmdError::tr("parsing.bool.invalid", vec![t(v)]).with_context(r)
    }
    pub fn expected_symbol(r: &StringReader, c: char) -> CmdError {
        CmdError::tr("parsing.expected", vec![t(c.to_string())]).with_context(r)
    }
    pub fn expected_start_quote(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.quote.expected.start", vec![]).with_context(r)
    }
    pub fn expected_end_quote(r: &StringReader) -> CmdError {
        CmdError::tr("parsing.quote.expected.end", vec![]).with_context(r)
    }
    pub fn invalid_escape(r: &StringReader, c: &str) -> CmdError {
        CmdError::tr("parsing.quote.escape", vec![t(c)]).with_context(r)
    }
    pub fn literal_incorrect(r: &StringReader, lit: &str) -> CmdError {
        CmdError::tr("argument.literal.incorrect", vec![t(lit)]).with_context(r)
    }
    pub fn unknown_command(r: &StringReader) -> CmdError {
        CmdError::tr("command.unknown.command", vec![]).with_context(r)
    }
    pub fn unknown_argument(r: &StringReader) -> CmdError {
        CmdError::tr("command.unknown.argument", vec![]).with_context(r)
    }
    pub fn expected_separator(r: &StringReader) -> CmdError {
        CmdError::tr("command.expected.separator", vec![]).with_context(r)
    }
    pub fn int_too_low(r: &StringReader, v: i64, min: i64) -> CmdError {
        CmdError::tr("argument.integer.low", vec![t(min.to_string()), t(v.to_string())]).with_context(r)
    }
    pub fn int_too_high(r: &StringReader, v: i64, max: i64) -> CmdError {
        CmdError::tr("argument.integer.big", vec![t(max.to_string()), t(v.to_string())]).with_context(r)
    }
    pub fn long_too_low(r: &StringReader, v: i64, min: i64) -> CmdError {
        CmdError::tr("argument.long.low", vec![t(min.to_string()), t(v.to_string())]).with_context(r)
    }
    pub fn long_too_high(r: &StringReader, v: i64, max: i64) -> CmdError {
        CmdError::tr("argument.long.big", vec![t(max.to_string()), t(v.to_string())]).with_context(r)
    }
    pub fn double_too_low(r: &StringReader, v: f64, min: f64) -> CmdError {
        CmdError::tr("argument.double.low", vec![t(java_double(min)), t(java_double(v))]).with_context(r)
    }
    pub fn double_too_high(r: &StringReader, v: f64, max: f64) -> CmdError {
        CmdError::tr("argument.double.big", vec![t(java_double(max)), t(java_double(v))]).with_context(r)
    }
    pub fn float_too_low(r: &StringReader, v: f32, min: f32) -> CmdError {
        CmdError::tr("argument.float.low", vec![t(java_float(min)), t(java_float(v))]).with_context(r)
    }
    pub fn float_too_high(r: &StringReader, v: f32, max: f32) -> CmdError {
        CmdError::tr("argument.float.big", vec![t(java_float(max)), t(java_float(v))]).with_context(r)
    }
}

/// Java `Double.toString` for the values commands print (finite values; enough for error
/// messages and feedback).
pub fn java_double(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e7).contains(&a) {
        // scientific: Java prints shortest repr with 'E'
        let s = format!("{v:E}");
        let (m, e) = s.split_once('E').unwrap_or((&s, "0"));
        let m = if m.contains('.') { m.to_owned() } else { format!("{m}.0") };
        return format!("{m}E{e}");
    }
    let s = format!("{v}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Java `String.format(Locale.ROOT, "%.<prec>f", v)`: the shortest decimal digits of `v`
/// rounded HALF_UP at `prec` fraction digits (vanilla: `FormattedFloatingDecimal.applyPrecision`).
pub fn java_format_fixed(v: f64, prec: usize) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    // shortest digits d1 d2 ... with value 0.d1d2... * 10^dec_exp
    let sci = format!("{:e}", v.abs());
    let (m, e) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut digits: Vec<u8> = m.bytes().filter(|b| b.is_ascii_digit()).map(|b| b - b'0').collect();
    let mut dec_exp = e.parse::<i32>().unwrap_or(0) + 1;
    if v == 0.0 {
        digits = vec![0];
        dec_exp = 1;
    }
    let keep = dec_exp + prec as i32;
    if keep >= 0 && (keep as usize) < digits.len() {
        let k = keep as usize;
        if k == 0 {
            if digits[0] >= 5 {
                digits = vec![1];
                dec_exp += 1;
            } else {
                digits = vec![0];
            }
        } else if digits[k] >= 5 {
            digits.truncate(k);
            let mut i = k;
            loop {
                if i == 0 {
                    digits.insert(0, 1);
                    dec_exp += 1;
                    break;
                }
                i -= 1;
                if digits[i] == 9 {
                    digits[i] = 0;
                } else {
                    digits[i] += 1;
                    break;
                }
            }
        } else {
            digits.truncate(k);
        }
    }
    // lay the digits out around the decimal point
    let digit_at = |i: i32| -> char {
        if i >= 0 && (i as usize) < digits.len() { (b'0' + digits[i as usize]) as char } else { '0' }
    };
    let mut out = String::from(sign);
    if dec_exp <= 0 {
        out.push('0');
    } else {
        for i in 0..dec_exp {
            out.push(digit_at(i));
        }
    }
    if prec > 0 {
        out.push('.');
        for f in 0..prec as i32 {
            out.push(digit_at(dec_exp + f));
        }
    }
    out
}

/// Java `Float.toString` (shortest representation of the f32).
pub fn java_float(v: f32) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e7).contains(&a) {
        let s = format!("{v:E}");
        let (m, e) = s.split_once('E').unwrap_or((&s, "0"));
        let m = if m.contains('.') { m.to_owned() } else { format!("{m}.0") };
        return format!("{m}E{e}");
    }
    let s = format!("{v}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Brigadier `StringReader` over the command input (cursor in chars).
#[derive(Clone, Debug)]
pub struct StringReader {
    pub string: String,
    chars: Vec<char>,
    pub cursor: usize,
}

impl StringReader {
    pub fn new(s: &str) -> StringReader {
        StringReader { string: s.to_owned(), chars: s.chars().collect(), cursor: 0 }
    }
    pub fn total_len(&self) -> usize {
        self.chars.len()
    }
    pub fn can_read_n(&self, n: usize) -> bool {
        self.cursor + n <= self.chars.len()
    }
    pub fn can_read(&self) -> bool {
        self.can_read_n(1)
    }
    pub fn peek(&self) -> char {
        self.chars.get(self.cursor).copied().unwrap_or('\0')
    }
    pub fn peek_at(&self, off: usize) -> char {
        self.chars.get(self.cursor + off).copied().unwrap_or('\0')
    }
    pub fn read(&mut self) -> char {
        let c = self.peek();
        self.cursor += 1;
        c
    }
    pub fn skip(&mut self) {
        self.cursor += 1;
    }
    pub fn remaining(&self) -> String {
        self.chars[self.cursor.min(self.chars.len())..].iter().collect()
    }
    pub fn read_so_far(&self) -> String {
        self.chars[..self.cursor.min(self.chars.len())].iter().collect()
    }
    pub fn slice(&self, a: usize, b: usize) -> String {
        self.chars[a.min(self.chars.len())..b.min(self.chars.len())].iter().collect()
    }
    pub fn remaining_len(&self) -> usize {
        self.chars.len().saturating_sub(self.cursor)
    }
    /// Java `Character.isWhitespace`
    pub fn is_whitespace(c: char) -> bool {
        matches!(c, ' ' | '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | '\u{1c}'..='\u{1f}')
            || (c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}'))
    }
    pub fn skip_whitespace(&mut self) {
        while self.can_read() && Self::is_whitespace(self.peek()) {
            self.skip();
        }
    }
    pub fn is_allowed_number(c: char) -> bool {
        c.is_ascii_digit() || c == '.' || c == '-'
    }
    pub fn is_quoted_string_start(c: char) -> bool {
        c == '"' || c == '\''
    }
    pub fn is_allowed_in_unquoted_string(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')
    }
    fn read_number_chars(&mut self) -> String {
        let start = self.cursor;
        while self.can_read() && Self::is_allowed_number(self.peek()) {
            self.skip();
        }
        self.slice(start, self.cursor)
    }
    pub fn read_int(&mut self) -> CResult<i32> {
        let start = self.cursor;
        let n = self.read_number_chars();
        if n.is_empty() {
            return Err(ex::expected_int(self));
        }
        n.parse::<i32>().map_err(|_| {
            self.cursor = start;
            ex::invalid_int(self, &n)
        })
    }
    pub fn read_long(&mut self) -> CResult<i64> {
        let start = self.cursor;
        let n = self.read_number_chars();
        if n.is_empty() {
            return Err(ex::expected_long(self));
        }
        n.parse::<i64>().map_err(|_| {
            self.cursor = start;
            ex::invalid_long(self, &n)
        })
    }
    pub fn read_double(&mut self) -> CResult<f64> {
        let start = self.cursor;
        let n = self.read_number_chars();
        if n.is_empty() {
            return Err(ex::expected_double(self));
        }
        java_parse_double(&n).ok_or_else(|| {
            self.cursor = start;
            ex::invalid_double(self, &n)
        })
    }
    pub fn read_float(&mut self) -> CResult<f32> {
        let start = self.cursor;
        let n = self.read_number_chars();
        if n.is_empty() {
            return Err(ex::expected_float(self));
        }
        java_parse_double(&n).map(|v| v as f32).ok_or_else(|| {
            self.cursor = start;
            ex::invalid_float(self, &n)
        })
    }
    pub fn read_unquoted_string(&mut self) -> String {
        let start = self.cursor;
        while self.can_read() && Self::is_allowed_in_unquoted_string(self.peek()) {
            self.skip();
        }
        self.slice(start, self.cursor)
    }
    pub fn read_quoted_string(&mut self) -> CResult<String> {
        if !self.can_read() {
            return Ok(String::new());
        }
        let next = self.peek();
        if !Self::is_quoted_string_start(next) {
            return Err(ex::expected_start_quote(self));
        }
        self.skip();
        self.read_string_until(next)
    }
    pub fn read_string_until(&mut self, terminator: char) -> CResult<String> {
        let mut out = String::new();
        let mut escaped = false;
        while self.can_read() {
            let c = self.read();
            if escaped {
                if c == terminator || c == '\\' {
                    out.push(c);
                    escaped = false;
                } else {
                    self.cursor -= 1;
                    return Err(ex::invalid_escape(self, &c.to_string()));
                }
            } else if c == '\\' {
                escaped = true;
            } else if c == terminator {
                return Ok(out);
            } else {
                out.push(c);
            }
        }
        Err(ex::expected_end_quote(self))
    }
    pub fn read_string(&mut self) -> CResult<String> {
        if !self.can_read() {
            return Ok(String::new());
        }
        let next = self.peek();
        if Self::is_quoted_string_start(next) {
            self.skip();
            return self.read_string_until(next);
        }
        Ok(self.read_unquoted_string())
    }
    pub fn read_boolean(&mut self) -> CResult<bool> {
        let start = self.cursor;
        let v = self.read_string()?;
        if v.is_empty() {
            return Err(ex::expected_bool(self));
        }
        match v.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => {
                self.cursor = start;
                Err(ex::invalid_bool(self, &v))
            }
        }
    }
    pub fn expect(&mut self, c: char) -> CResult<()> {
        if !self.can_read() || self.peek() != c {
            return Err(ex::expected_symbol(self, c));
        }
        self.skip();
        Ok(())
    }
}

/// Java `Double.parseDouble` for the strings Brigadier passes (digits, '.', '-').
pub fn java_parse_double(s: &str) -> Option<f64> {
    if s.is_empty() || s == "-" || s == "." || s == "-." {
        return None;
    }
    // Java accepts "1.", ".5", "-.5"; rejects multiple dots or misplaced '-'
    if s.matches('.').count() > 1 || s[1..].contains('-') {
        return None;
    }
    s.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn java_fixed_formatting_rounds_half_up() {
        use super::java_format_fixed as f;
        assert_eq!(f(1.0, 2), "1.00");
        assert_eq!(f(0.125, 2), "0.13");
        assert_eq!(f(1.005, 2), "1.01");
        assert_eq!(f(0.005, 2), "0.01");
        assert_eq!(f(0.0049, 2), "0.00");
        assert_eq!(f(0.0005, 2), "0.00");
        assert_eq!(f(9.999, 2), "10.00");
        assert_eq!(f(-2.5, 2), "-2.50");
        assert_eq!(f(-0.001, 2), "-0.00");
        assert_eq!(f(123456.0, 2), "123456.00");
        assert_eq!(f(1e20, 2), "100000000000000000000.00");
        assert_eq!(f(0.0, 2), "0.00");
        assert_eq!(f(2.675, 0), "3");
    }

    use super::*;

    #[test]
    fn reader_basics() {
        let mut r = StringReader::new("12 -3.5 \"a\\\"b\" true foo");
        assert_eq!(r.read_int().unwrap(), 12);
        r.skip_whitespace();
        assert_eq!(r.read_double().unwrap(), -3.5);
        r.skip_whitespace();
        assert_eq!(r.read_string().unwrap(), "a\"b");
        r.skip_whitespace();
        assert!(r.read_boolean().unwrap());
        r.skip_whitespace();
        assert_eq!(r.read_unquoted_string(), "foo");
        let mut bad = StringReader::new("1.2.3");
        let e = bad.read_int().unwrap_err();
        assert_eq!(e.cursor, 0);
        assert_eq!(e.context().unwrap(), "<--[HERE]");
    }

    #[test]
    fn java_number_strings() {
        assert_eq!(java_double(1.0), "1.0");
        assert_eq!(java_double(0.5), "0.5");
        assert_eq!(java_double(3.0E7), "3.0E7");
        assert_eq!(java_float(2.5), "2.5");
    }

    #[test]
    fn context_is_last_ten_chars() {
        let e = CmdError::tr("x", vec![]).at("abcdefghijklmnop", 14);
        assert_eq!(e.context().unwrap(), "...efghijklmn<--[HERE]");
    }
}
