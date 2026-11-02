//! Minimal line diff (LCS) producing unified-style output for config previews.

use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DiffLine {
    /// " ", "+", "-"
    pub op: &'static str,
    pub text: String,
}

/// Line diff of two texts (sizes are bounded: config files are small).
pub fn diff_lines(a: &str, b: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    if a.len() * b.len() > 25_000_000 {
        // Too big for the quadratic table; show a replace-all diff.
        return a
            .iter()
            .map(|t| DiffLine { op: "-", text: t.to_string() })
            .chain(b.iter().map(|t| DiffLine { op: "+", text: t.to_string() }))
            .collect();
    }
    let (n, m) = (a.len(), b.len());
    let mut l = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = if a[i] == b[j] { l[i + 1][j + 1] + 1 } else { l[i + 1][j].max(l[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(DiffLine { op: " ", text: a[i].into() });
            i += 1;
            j += 1;
        } else if l[i + 1][j] >= l[i][j + 1] {
            out.push(DiffLine { op: "-", text: a[i].into() });
            i += 1;
        } else {
            out.push(DiffLine { op: "+", text: b[j].into() });
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|t| DiffLine { op: "-", text: t.to_string() }));
    out.extend(b[j..].iter().map(|t| DiffLine { op: "+", text: t.to_string() }));
    out
}

/// Keep only changed lines plus `ctx` lines of context (hunks separated by "…").
pub fn compact(d: &[DiffLine], ctx: usize) -> Vec<DiffLine> {
    let keep: Vec<bool> = (0..d.len())
        .map(|i| {
            let lo = i.saturating_sub(ctx);
            let hi = (i + ctx + 1).min(d.len());
            d[lo..hi].iter().any(|x| x.op != " ")
        })
        .collect();
    let mut out = Vec::new();
    let mut gap = false;
    for (i, line) in d.iter().enumerate() {
        if keep[i] {
            if gap && !out.is_empty() {
                out.push(DiffLine { op: " ", text: "…".into() });
            }
            gap = false;
            out.push(line.clone());
        } else {
            gap = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basic() {
        let d = diff_lines("a\nb\nc\n", "a\nB\nc\nd\n");
        let ops: String = d.iter().map(|x| x.op).collect();
        assert_eq!(ops, " -+ +");
        assert_eq!(compact(&diff_lines("1\n2\n3\n4\n5\n6\n7\n", "1\n2\n3\nX\n5\n6\n7\n"), 1).len(), 4);
    }
}
