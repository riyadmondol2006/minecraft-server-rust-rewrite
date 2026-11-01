//! vanilla: ParticleUnflatteningFix (3818.4)

use crate::ident::ensure_namespaced;
use crate::map;
use crate::value::{Map, Value};

/// Brigadier `StringReader` subset.
struct Reader<'a> {
    s: &'a [char],
    pos: usize,
}

type R<T> = Result<T, ()>;

impl Reader<'_> {
    fn can_read(&self) -> bool {
        self.pos < self.s.len()
    }
    fn peek(&self) -> char {
        self.s[self.pos]
    }
    fn expect(&mut self, c: char) -> R<()> {
        if !self.can_read() || self.peek() != c {
            return Err(());
        }
        self.pos += 1;
        Ok(())
    }
    fn skip_ws(&mut self) {
        while self.can_read() && java_whitespace(self.peek()) {
            self.pos += 1;
        }
    }
    fn number_chars(&mut self) -> String {
        let start = self.pos;
        while self.can_read() && (self.peek().is_ascii_digit() || self.peek() == '.' || self.peek() == '-') {
            self.pos += 1;
        }
        self.s[start..self.pos].iter().collect()
    }
    fn read_float(&mut self) -> R<f32> {
        let n = self.number_chars();
        if n.is_empty() {
            return Err(());
        }
        n.parse::<f32>().map_err(|_| ())
    }
    fn read_double(&mut self) -> R<f64> {
        let n = self.number_chars();
        if n.is_empty() {
            return Err(());
        }
        n.parse::<f64>().map_err(|_| ())
    }
    fn read_int(&mut self) -> R<i32> {
        let n = self.number_chars();
        if n.is_empty() {
            return Err(());
        }
        n.parse::<i32>().map_err(|_| ())
    }
    fn read_string(&mut self) -> R<String> {
        if !self.can_read() {
            return Ok(String::new());
        }
        let c = self.peek();
        if c == '"' || c == '\'' {
            self.pos += 1;
            let mut out = String::new();
            let mut escaped = false;
            while self.can_read() {
                let ch = self.peek();
                self.pos += 1;
                if escaped {
                    if ch == c || ch == '\\' {
                        out.push(ch);
                        escaped = false;
                    } else {
                        return Err(());
                    }
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == c {
                    return Ok(out);
                } else {
                    out.push(ch);
                }
            }
            return Err(());
        }
        let start = self.pos;
        while self.can_read() && (self.peek().is_ascii_alphanumeric() || matches!(self.peek(), '_' | '-' | '.' | '+')) {
            self.pos += 1;
        }
        Ok(self.s[start..self.pos].iter().collect())
    }
}

/// `Character.isWhitespace`
fn java_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{1f}')
        || (c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}') && c != '\u{85}')
}

fn reader(s: &str) -> (Vec<char>, usize) {
    (s.chars().collect(), 0)
}

fn vector(r: &mut Reader) -> R<Value> {
    let x = r.read_float()?;
    r.expect(' ')?;
    let y = r.read_float()?;
    r.expect(' ')?;
    let z = r.read_float()?;
    Ok(Value::List(vec![Value::Float(x), Value::Float(y), Value::Float(z)]))
}

fn mth_floor(f: f32) -> i32 {
    let i = f as i32;
    if f < i as f32 { i - 1 } else { i }
}

pub fn unflatten(v: &mut Value) {
    let Some(desc) = v.as_str().map(str::to_owned) else { return };
    let (head, rest) = match desc.split_once(' ') {
        Some((a, b)) => (a.to_owned(), Some(b.to_owned())),
        None => (desc.clone(), None),
    };
    let id = ensure_namespaced(&head);
    let mut result = map! { "type" => id.clone() };
    if let Some(rest) = rest {
        let (chars, _) = reader(&rest);
        let mut r = Reader { s: &chars, pos: 0 };
        match id.as_str() {
            "minecraft:item" => {
                let mut stack = map! { "Count" => Value::Int(1) };
                match rest.find('{') {
                    None => stack.set("id", Value::str(rest.clone())),
                    Some(i) => {
                        stack.set("id", Value::str(&rest[..i]));
                        if let Ok(tag) = mc_nbt::parse_snbt(&rest[i..]) {
                            stack.set("tag", Value::from_tag(tag));
                        }
                    }
                }
                result.set("item", stack);
            }
            "minecraft:block" | "minecraft:block_marker" | "minecraft:falling_dust" | "minecraft:dust_pillar" => {
                let mut state = Map::new();
                match rest.find('[') {
                    None => {
                        state.insert("Name".into(), Value::str(ensure_namespaced(&rest)));
                    }
                    Some(i) => {
                        state.insert("Name".into(), Value::str(ensure_namespaced(&rest[..i])));
                        let props = block_properties(&rest[i..]);
                        if !props.is_empty() {
                            state.insert("Properties".into(), Value::Compound(props));
                        }
                    }
                }
                result.set("block_state", Value::Compound(state));
            }
            "minecraft:dust" => {
                let parsed = (|| -> R<(Value, f32)> {
                    let c = vector(&mut r)?;
                    r.expect(' ')?;
                    Ok((c, r.read_float()?))
                })();
                if let Ok((c, s)) = parsed {
                    result.set("color", c);
                    result.set("scale", Value::Float(s));
                }
            }
            "minecraft:dust_color_transition" => {
                let parsed = (|| -> R<(Value, f32, Value)> {
                    let from = vector(&mut r)?;
                    r.expect(' ')?;
                    let s = r.read_float()?;
                    r.expect(' ')?;
                    Ok((from, s, vector(&mut r)?))
                })();
                if let Ok((from, s, to)) = parsed {
                    result.set("from_color", from);
                    result.set("to_color", to);
                    result.set("scale", Value::Float(s));
                }
            }
            "minecraft:sculk_charge" => {
                if let Ok(roll) = r.read_float() {
                    result.set("roll", Value::Float(roll));
                }
            }
            "minecraft:vibration" => {
                let parsed = (|| -> R<(f32, f32, f32, i32)> {
                    let x = r.read_double()? as f32;
                    r.expect(' ')?;
                    let y = r.read_double()? as f32;
                    r.expect(' ')?;
                    let z = r.read_double()? as f32;
                    r.expect(' ')?;
                    Ok((x, y, z, r.read_int()?))
                })();
                if let Ok((x, y, z, t)) = parsed {
                    let pos = Value::IntArray(vec![mth_floor(x), mth_floor(y), mth_floor(z)]);
                    result.set("destination", map! { "type" => "minecraft:block", "pos" => pos });
                    result.set("arrival_in_ticks", Value::Int(t));
                }
            }
            "minecraft:shriek" => {
                if let Ok(d) = r.read_int() {
                    result.set("delay", Value::Int(d));
                }
            }
            _ => {}
        }
    }
    *v = result;
}

fn block_properties(s: &str) -> Map {
    let chars: Vec<char> = s.chars().collect();
    let mut r = Reader { s: &chars, pos: 0 };
    let parsed = (|| -> R<Map> {
        let mut out = Map::new();
        r.expect('[')?;
        r.skip_ws();
        while r.can_read() && r.peek() != ']' {
            r.skip_ws();
            let k = r.read_string()?;
            r.skip_ws();
            r.expect('=')?;
            r.skip_ws();
            let v = r.read_string()?;
            r.skip_ws();
            out.insert(k, Value::String(v));
            if r.can_read() {
                if r.peek() != ',' {
                    break;
                }
                r.pos += 1;
            }
        }
        r.expect(']')?;
        Ok(out)
    })();
    parsed.unwrap_or_default()
}
