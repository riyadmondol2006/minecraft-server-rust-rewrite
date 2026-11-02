//! Structural NBT diff with paths (compound order ignored, floats compared by bits).

use mc_datafix::Value;
use std::collections::BTreeMap;

pub fn short(v: &Value) -> String {
    let s = mc_nbt::to_snbt(&v.to_tag());
    if s.len() > 160 {
        format!("{}…", &s[..s.char_indices().take_while(|(i, _)| *i < 160).last().map(|(i, _)| i).unwrap_or(0)])
    } else {
        s
    }
}

/// Appends `(pattern, detail)` for every difference between `a` (ours) and `b` (vanilla).
pub fn diff(a: &Value, b: &Value, path: &str, out: &mut Vec<(String, String)>) {
    if out.len() > 200 {
        return;
    }
    match (a, b) {
        (Value::Compound(x), Value::Compound(y)) => {
            for (k, va) in x {
                match y.get(k) {
                    Some(vb) => diff(va, vb, &format!("{path}.{k}"), out),
                    None => out.push((format!("{path}.{k}"), format!("extra in ours: {}", short(va)))),
                }
            }
            for (k, vb) in y {
                if !x.contains_key(k) {
                    out.push((format!("{path}.{k}"), format!("missing in ours: {}", short(vb))));
                }
            }
        }
        (Value::List(x), Value::List(y)) => {
            if x.len() != y.len() {
                out.push((
                    format!("{path}[]"),
                    format!("list length ours {} vanilla {}: ours {} vanilla {}", x.len(), y.len(), short(a), short(b)),
                ));
                return;
            }
            for (i, (va, vb)) in x.iter().zip(y).enumerate() {
                diff(va, vb, &format!("{path}[{i}]"), out);
            }
        }
        _ => {
            if !a.same(b) {
                out.push((path.to_owned(), format!("ours {} vanilla {}", short(a), short(b))));
            }
        }
    }
}

/// Path with list indices removed (for histograms).
pub fn pattern(p: &str) -> String {
    let mut s = String::new();
    let mut in_idx = false;
    for c in p.chars() {
        match c {
            '[' => {
                in_idx = true;
                s.push('[');
            }
            ']' => {
                in_idx = false;
                s.push(']');
            }
            _ if in_idx => {}
            _ => s.push(c),
        }
    }
    s
}

#[derive(Default)]
pub struct Stats {
    pub total: usize,
    pub exact: usize,
    pub mismatched: usize,
    pub errors: usize,
    pub missing: usize,
    pub patterns: BTreeMap<String, (usize, String)>,
    pub error_samples: Vec<String>,
}

impl Stats {
    pub fn record(&mut self, ours: Result<Value, String>, vanilla: Option<&Value>, ctx: &str) {
        self.total += 1;
        let Some(vanilla) = vanilla else {
            self.missing += 1;
            return;
        };
        match ours {
            Err(e) => {
                self.errors += 1;
                if self.error_samples.len() < 10 {
                    self.error_samples.push(format!("{ctx}: {e}"));
                }
            }
            Ok(v) => {
                let mut d = Vec::new();
                diff(&v, vanilla, "", &mut d);
                if d.is_empty() {
                    self.exact += 1;
                } else {
                    self.mismatched += 1;
                    let mut seen = std::collections::BTreeSet::new();
                    for (p, detail) in d {
                        let pat = pattern(&p);
                        if seen.insert(pat.clone()) {
                            let e = self.patterns.entry(pat).or_insert((0, format!("{ctx} {p}: {detail}")));
                            e.0 += 1;
                        }
                    }
                }
            }
        }
    }
    pub fn print(&self, name: &str, max_patterns: usize) {
        let pct = if self.total > self.missing { 100.0 * self.exact as f64 / (self.total - self.missing) as f64 } else { 0.0 };
        println!(
            "{name}: {} records, {} exact ({pct:.2}%), {} mismatched, {} errors, {} without vanilla counterpart",
            self.total, self.exact, self.mismatched, self.errors, self.missing
        );
        let mut pats: Vec<_> = self.patterns.iter().collect();
        pats.sort_by_key(|p| std::cmp::Reverse(p.1.0));
        for (p, (n, ex)) in pats.into_iter().take(max_patterns) {
            println!("    {n:6}  {p}\n            e.g. {ex}");
        }
        for e in &self.error_samples {
            println!("    error: {e}");
        }
    }
}
