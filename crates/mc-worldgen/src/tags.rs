//! Block / biome tag resolution from data packs (`data/<ns>/tags/<registry>/<path>.json`).

use std::collections::HashSet;

use mc_data::Block;
use serde_json::Value;

use crate::density::parse::{normalize_id, Loader, PResult};
use crate::density::DfError;

/// Resolve a tag to the set of element ids (recursively, with cycle protection).
pub fn resolve_tag(loader: &Loader, registry_dir: &str, tag: &str) -> PResult<Vec<String>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    resolve_into(loader, registry_dir, &normalize_id(tag), &mut out, &mut seen, 0)?;
    Ok(out)
}

fn resolve_into(
    loader: &Loader,
    dir: &str,
    tag: &str,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
    depth: u32,
) -> PResult<()> {
    if depth > 64 || !seen.insert(tag.to_string()) {
        return Ok(());
    }
    let v = loader.read_json(&format!("tags/{dir}"), tag)?;
    let values = v.get("values").and_then(|x| x.as_array()).ok_or_else(|| DfError(format!("tag {tag} has no values")))?;
    for e in values {
        let (id, required) = match e {
            Value::String(s) => (s.as_str(), true),
            Value::Object(o) => (
                o.get("id").and_then(|x| x.as_str()).unwrap_or(""),
                o.get("required").and_then(|x| x.as_bool()).unwrap_or(true),
            ),
            _ => continue,
        };
        if let Some(t) = id.strip_prefix('#') {
            match resolve_into(loader, dir, &normalize_id(t), out, seen, depth + 1) {
                Ok(()) => {}
                Err(e) if required => return Err(e),
                Err(_) => {}
            }
        } else {
            let n = normalize_id(id);
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    Ok(())
}

/// A block tag as a dense lookup over block registry ids.
#[derive(Clone, Debug)]
pub struct BlockSet {
    bits: Vec<bool>,
}

impl BlockSet {
    pub fn load(loader: &Loader, tag: &str) -> PResult<BlockSet> {
        let mut bits = vec![false; Block::COUNT];
        for name in resolve_tag(loader, "block", tag)? {
            if let Some(b) = Block::from_name(&name) {
                bits[b.0 as usize] = true;
            }
        }
        Ok(BlockSet { bits })
    }
    /// The set of blocks for which `f` holds.
    pub fn from_fn(f: impl Fn(Block) -> bool) -> BlockSet {
        BlockSet { bits: (0..Block::COUNT).map(|i| f(Block(i as u16))).collect() }
    }
    #[inline]
    pub fn contains(&self, b: Block) -> bool {
        self.bits.get(b.0 as usize).copied().unwrap_or(false)
    }
}
