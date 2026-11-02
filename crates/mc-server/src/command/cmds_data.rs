//! `/data` (vanilla `DataCommands`) and `/random` (vanilla `RandomCommand`).
//!
//! `data` reads blocks, entities and storage; it writes command storage. Writing entity or
//! block NBT needs the entity/block-entity load APIs of the other teams and answers "not
//! implemented yet".
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, Tag};
use mc_protocol::Component;

use super::args::Arg;
use super::exec::{self, Res, arg, id, not_implemented, success, t, tr};
use super::nbt_path::NbtPath;
use super::reader::{CResult, java_double, java_float};
use super::source::CmdSource;
use super::tree::ParsedContext;
use crate::game::Game;

/// vanilla `TextComponentTagVisitor` output as plain text (`{a: 1b, b: "x"}`)
pub fn pretty(tag: &Tag) -> String {
    let mut s = String::new();
    write_pretty(tag, &mut s);
    s
}

fn key_needs_quotes(k: &str) -> bool {
    k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
}

/// vanilla `StringTag.quoteAndEscape`
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    let mut q = '\0';
    for c in s.chars() {
        if c == '\\' {
            out.push('\\');
        } else if c == '"' || c == '\'' {
            if q == '\0' {
                q = if c == '"' { '\'' } else { '"' };
            }
            if q == c {
                out.push('\\');
            }
        }
        out.push(c);
    }
    if q == '\0' {
        q = '"';
    }
    format!("{q}{out}{q}")
}

fn write_pretty(tag: &Tag, s: &mut String) {
    match tag {
        Tag::Byte(v) => s.push_str(&format!("{v}b")),
        Tag::Short(v) => s.push_str(&format!("{v}s")),
        Tag::Int(v) => s.push_str(&v.to_string()),
        Tag::Long(v) => s.push_str(&format!("{v}L")),
        Tag::Float(v) => s.push_str(&format!("{}f", java_float(*v))),
        Tag::Double(v) => s.push_str(&format!("{}d", java_double(*v))),
        Tag::String(v) => s.push_str(&quote(v)),
        Tag::ByteArray(a) => {
            s.push_str("[B; ");
            s.push_str(&a.iter().map(|v| format!("{v}b")).collect::<Vec<_>>().join(", "));
            s.push(']');
        }
        Tag::IntArray(a) => {
            s.push_str("[I; ");
            s.push_str(&a.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", "));
            s.push(']');
        }
        Tag::LongArray(a) => {
            s.push_str("[L; ");
            s.push_str(&a.iter().map(|v| format!("{v}L")).collect::<Vec<_>>().join(", "));
            s.push(']');
        }
        Tag::List(l) => {
            s.push('[');
            for (i, e) in l.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                write_pretty(&e, s);
            }
            s.push(']');
        }
        Tag::Compound(c) => {
            if c.is_empty() {
                s.push_str("{}");
                return;
            }
            s.push('{');
            let keys = java_hash_order(c.keys().collect());
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                if key_needs_quotes(k) {
                    s.push_str(&quote(k));
                } else {
                    s.push_str(k);
                }
                s.push_str(": ");
                write_pretty(&c[k.as_str()], s);
            }
            s.push('}');
        }
        #[allow(unreachable_patterns)]
        _ => s.push_str(&mc_nbt::to_snbt(tag)),
    }
}

/// Java `String.hashCode` (UTF-16 units)
fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(u as i32))
}

/// Iteration order of a `java.util.HashMap` filled with `keys` in insertion order (vanilla
/// `CompoundTag` key order; capacity grown from 16 at load factor 0.75).
fn java_hash_order(keys: Vec<&String>) -> Vec<&String> {
    let mut cap = 16usize;
    while keys.len() > cap * 3 / 4 {
        cap *= 2;
    }
    let mut v: Vec<(usize, usize, &String)> = keys
        .into_iter()
        .enumerate()
        .map(|(i, k)| {
            let h = java_string_hash(k);
            let spread = h ^ ((h as u32) >> 16) as i32;
            ((spread as u32 as usize) & (cap - 1), i, k)
        })
        .collect();
    v.sort_by_key(|(b, i, _)| (*b, *i));
    v.into_iter().map(|(_, _, k)| k).collect()
}

/// The accessor of a `data` subcommand: (kind, the translation args describing it — the block
/// accessor passes x, y and z separately like vanilla's `BlockDataAccessor` — current NBT).
fn accessor(g: &mut Game, c: &ParsedContext, kind: &str, s: &CmdSource, role: &str) -> CResult<(String, Vec<Component>, Compound)> {
    match kind {
        "storage" => {
            let i = id(c, role)?;
            let nbt = super::storage::get(&i).unwrap_or_default();
            Ok(("storage".into(), vec![t(i)], nbt))
        }
        "entity" => {
            let tg = exec::entity(g, c, s, role)?;
            let nbt = super::selector::target_nbt(g, tg).ok_or_else(|| not_implemented("NBT of this entity"))?;
            Ok(("entity".into(), vec![exec::display_name(g, tg)], nbt))
        }
        "block" => {
            // 26.3 names the block position argument like the role (`target` / `source`);
            // older trees used `targetPos` / `sourcePos`
            let pos_role = if c.has(role) { role.to_owned() } else { format!("{role}Pos") };
            let p = exec::loaded_block_pos(g, c, s, &pos_role)?;
            let nbt = exec::block_entity_nbt(g, s.level, p).ok_or_else(|| tr("commands.data.block.invalid", vec![]))?;
            Ok(("block".into(), vec![t(p.x.to_string()), t(p.y.to_string()), t(p.z.to_string())], nbt))
        }
        _ => Err(not_implemented("data target")),
    }
}

fn path_arg<'c>(c: &'c ParsedContext, name: &str) -> CResult<&'c NbtPath> {
    match arg(c, name)? {
        Arg::Path(p) => Ok(p),
        _ => Err(not_implemented("missing nbt path")),
    }
}

/// vanilla `DataCommands`
pub fn data(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let op = path.get(1).copied().unwrap_or("");
    let kind = path.get(2).copied().unwrap_or("");
    match op {
        "get" => {
            let (k, desc, nbt) = accessor(g, c, kind, s, "target")?;
            let root = Tag::Compound(nbt);
            if !c.has("path") {
                let msg = Component::translatable(format!("commands.data.{k}.query"), query_args(&desc, &root));
                success(g, s, msg, false);
                return Ok(1);
            }
            let p = path_arg(c, "path")?;
            let found = p.get(&root)?;
            if found.len() > 1 {
                return Err(tr("commands.data.get.multiple", vec![]));
            }
            let Some(tag) = found.into_iter().next() else { return Err(tr("arguments.nbtpath.nothing_found", vec![t(p.as_string())])) };
            if c.has("scale") {
                let scale = exec::double(c, "scale")?;
                let Some(v) = numeric(&tag) else { return Err(tr("commands.data.get.invalid", vec![t(p.as_string())])) };
                // vanilla: DataCommands.getNumeric → accessor.getPrintSuccess(path, scale, value)
                let r = crate::physics::floor(v * scale);
                let mut args = vec![t(p.as_string())];
                args.extend(desc.iter().cloned());
                args.push(t(super::reader::java_format_fixed(scale, 2)));
                args.push(t(r.to_string()));
                success(g, s, Component::translatable(format!("commands.data.{k}.get"), args), false);
                return Ok(r);
            }
            let r = match &tag {
                Tag::String(v) => v.encode_utf16().count() as i32,
                Tag::List(l) => l.len() as i32,
                Tag::Compound(m) => m.len() as i32,
                Tag::ByteArray(a) => a.len() as i32,
                Tag::IntArray(a) => a.len() as i32,
                Tag::LongArray(a) => a.len() as i32,
                other => match numeric(other) {
                    Some(v) => crate::physics::floor(v),
                    None => return Err(tr("commands.data.get.unknown", vec![t(p.as_string())])),
                },
            };
            // vanilla: DataCommands.getData(source, accessor, path) → accessor.getPrintSuccess(tag)
            success(g, s, Component::translatable(format!("commands.data.{k}.query"), query_args(&desc, &tag)), false);
            Ok(r)
        }
        "merge" => {
            let (k, desc, nbt) = accessor(g, c, kind, s, "target")?;
            let patch = exec::compound(c, "nbt")?;
            let mut merged = nbt.clone();
            merge(&mut merged, &patch);
            if merged == nbt {
                return Err(tr("commands.data.merge.failed", vec![]));
            }
            write_back(g, c, &k, merged)?;
            success(g, s, Component::translatable(format!("commands.data.{k}.modified"), modified_args(&desc)), true);
            Ok(1)
        }
        "remove" => {
            let (k, desc, nbt) = accessor(g, c, kind, s, "target")?;
            let p = path_arg(c, "path")?;
            let mut root = Tag::Compound(nbt);
            let n = p.remove(&mut root);
            if n == 0 {
                return Err(tr("commands.data.remove.failed", vec![t(p.as_string())]));
            }
            let Tag::Compound(out) = root else { return Ok(0) };
            write_back(g, c, &k, out)?;
            success(g, s, Component::translatable(format!("commands.data.{k}.modified"), modified_args(&desc)), true);
            Ok(n)
        }
        "modify" => modify(g, c, path, s),
        _ => Err(not_implemented("/data")),
    }
}

fn query_args(desc: &[Component], root: &Tag) -> Vec<Component> {
    let mut v = desc.to_vec();
    v.push(t(pretty(root)));
    v
}

fn modified_args(desc: &[Component]) -> Vec<Component> {
    desc.to_vec()
}

fn numeric(t: &Tag) -> Option<f64> {
    Some(match t {
        Tag::Byte(v) => *v as f64,
        Tag::Short(v) => *v as f64,
        Tag::Int(v) => *v as f64,
        Tag::Long(v) => *v as f64,
        Tag::Float(v) => *v as f64,
        Tag::Double(v) => *v,
        _ => return None,
    })
}

/// vanilla `CompoundTag.merge`
fn merge(into: &mut Compound, from: &Compound) {
    for (k, v) in from.iter() {
        match (into.get_mut(k), v) {
            (Some(Tag::Compound(a)), Tag::Compound(b)) => merge(a, b),
            _ => {
                into.insert(k.clone(), v.clone());
            }
        }
    }
}

fn write_back(_g: &mut Game, c: &ParsedContext, kind: &str, nbt: Compound) -> CResult<()> {
    match kind {
        "storage" => {
            super::storage::set(&id(c, "target")?, nbt);
            Ok(())
        }
        "entity" => Err(not_implemented("data merge/modify/remove on entities (entity NBT load API)")),
        _ => Err(not_implemented("data merge/modify/remove on blocks (block entity load API)")),
    }
}

/// `data modify <target> <path> (set|merge|append|prepend|insert <i>) (from|value|string) ...`
fn modify(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let kind = path.get(2).copied().unwrap_or("");
    let (k, desc, nbt) = accessor(g, c, kind, s, "target")?;
    let target_path = path_arg(c, "targetPath")?.clone();
    // the operation and source follow the target path in the node path
    let after: Vec<&str> = path.iter().skip_while(|n| **n != "targetPath").skip(1).copied().collect();
    let op = after.first().copied().unwrap_or("");
    let source_kind = after.iter().find(|n| matches!(**n, "from" | "value" | "string")).copied().unwrap_or("");
    let values: Vec<Tag> = match source_kind {
        "value" => vec![match arg(c, "value")? {
            Arg::Nbt(t) => t.clone(),
            _ => return Err(not_implemented("data modify value")),
        }],
        "from" | "string" => {
            let skind = after.iter().skip_while(|n| **n != source_kind).nth(1).copied().unwrap_or("");
            let (_, _, src_nbt) = accessor(g, c, skind, s, "source")?;
            let root = Tag::Compound(src_nbt);
            let found = if c.has("sourcePath") { path_arg(c, "sourcePath")?.get(&root)? } else { vec![root] };
            if source_kind == "string" {
                let start = exec::opt_int(c, "start", 0)?;
                let end = c.has("end").then(|| exec::int(c, "end")).transpose()?;
                found.iter().map(|tg| substring(tg, start, end)).collect::<CResult<Vec<_>>>()?
            } else {
                found
            }
        }
        _ => return Err(not_implemented("data modify source")),
    };
    let mut root = Tag::Compound(nbt.clone());
    let n = match op {
        "set" => {
            let v = values.last().cloned().ok_or_else(|| tr("arguments.nbtpath.nothing_found", vec![]))?;
            target_path.set(&mut root, v)?
        }
        "merge" => {
            target_path.merge_all(&mut root, &values)?;
            1
        }
        "append" => target_path.insert(-1, &mut root, &values)?,
        "prepend" => target_path.insert(0, &mut root, &values)?,
        "insert" => target_path.insert(exec::int(c, "index")?, &mut root, &values)?,
        _ => return Err(not_implemented("data modify operation")),
    };
    let Tag::Compound(out) = root else { return Ok(0) };
    if n == 0 || out == nbt {
        return Err(tr("commands.data.modify.failed", vec![]));
    }
    write_back(g, c, &k, out)?;
    success(g, s, Component::translatable(format!("commands.data.{k}.modified"), modified_args(&desc)), true);
    Ok(n)
}

/// vanilla `DataCommands.getAsText` + `substring` (negative indices count from the end)
fn substring(tag: &Tag, start: i32, end: Option<i32>) -> CResult<Tag> {
    let text = match tag {
        Tag::String(s) => s.clone(),
        Tag::Compound(_) | Tag::List(_) => return Err(tr("commands.data.modify.invalid_substring", vec![])),
        other => mc_nbt::to_snbt(other),
    };
    let u: Vec<u16> = text.encode_utf16().collect();
    let len = u.len() as i32;
    let fix = |i: i32| if i < 0 { len + i } else { i };
    let a = fix(start);
    let b = end.map(fix).unwrap_or(len);
    if a < 0 || b > len || a > b {
        return Err(tr("commands.data.modify.invalid_substring", vec![t(a.to_string()), t(b.to_string()), t(len.to_string())]));
    }
    Ok(Tag::String(String::from_utf16_lossy(&u[a as usize..b as usize])))
}

/// vanilla `RandomCommand`
pub fn random(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    match path.get(1).copied() {
        Some(mode @ ("value" | "roll")) => {
            let Arg::IntRange(r) = arg(c, "range")? else { return Ok(0) };
            let min = r.min.unwrap_or(i32::MIN);
            let max = r.max.unwrap_or(i32::MAX);
            let span = max as i64 - min as i64;
            if span == 0 {
                return Err(tr("commands.random.error.range_too_small", vec![]));
            }
            if span >= i32::MAX as i64 {
                return Err(tr("commands.random.error.range_too_large", vec![]));
            }
            let bound = (max - min).wrapping_add(1);
            let v = if c.has("sequence") {
                let key = id(c, "sequence")?;
                crate::loot::sequences::with_sequence(&key, |rng| {
                    use mc_worldgen::random::Rng;
                    rng.next_int_bound(bound).wrapping_add(min)
                })
            } else {
                g.levels[s.level].random.next_int_bound(bound).wrapping_add(min)
            };
            if mode == "roll" {
                let msg = Component::translatable(
                    "commands.random.roll",
                    vec![s.display.clone(), t(v.to_string()), t(min.to_string()), t(max.to_string())],
                );
                tracing::info!("{}", msg.to_plain());
                for p in &g.players {
                    p.system_message(msg.clone());
                }
            } else {
                success(g, s, Component::translatable("commands.random.sample.success", vec![t(v.to_string())]), false);
            }
            Ok(v)
        }
        Some("reset") => {
            if c.has("seed") {
                return Err(not_implemented("random reset with explicit seed parameters"));
            }
            if c.has("sequence") {
                let key = id(c, "sequence")?;
                crate::loot::sequences::with_store(|st, _| st.remove(&key));
                success(g, s, Component::translatable("commands.random.reset.success", vec![t(key)]), false);
                return Ok(1);
            }
            let n = crate::loot::sequences::with_store(|st, _| st.clear());
            success(g, s, Component::translatable("commands.random.reset.all.success", vec![t(n.to_string())]), false);
            Ok(n as i32)
        }
        _ => Err(not_implemented("/random")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_matches_vanilla_visitor() {
        let t = super::super::snbt::parse_full("{b:1b,a:\"x\",l:[1,2],d:1.5d,f:2.0f,q:'say \"hi\"',arr:[I;1,2]}").unwrap();
        // Java HashMap order of the keys (vanilla CompoundTag)
        assert_eq!(pretty(&t), "{arr: [I; 1, 2], a: \"x\", q: 'say \"hi\"', b: 1b, d: 1.5d, f: 2.0f, l: [1, 2]}");
    }
}
