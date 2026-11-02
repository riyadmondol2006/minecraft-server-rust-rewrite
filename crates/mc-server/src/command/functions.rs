//! Data-pack functions (vanilla `ServerFunctionLibrary`, `CommandFunction.fromLines`,
//! `MacroFunction`, `ServerFunctionManager`): `data/<ns>/function/**.mcfunction`, function tags
//! (`data/<ns>/tags/function/**.json`), `/function` with macro arguments, the `#minecraft:load`
//! and `#minecraft:tick` tags.
//!
//! Lines run through the normal command engine with the function's source (output suppressed,
//! permission at least 2 like `FunctionCommand.modifySenderForExecution`). Differences from
//! vanilla (documented): lines are parsed when they run (vanilla parses non-macro lines at load
//! and drops the whole function on a parse error), and `/return` is not implemented.
//!
//! OWNERSHIP: agent C.

use std::collections::HashMap;
use std::sync::Arc;

use mc_nbt::{Compound, Tag};
use mc_protocol::Component;

use super::args::Arg;
use super::exec::{self, Res, arg, success, tr};
use super::reader::CResult;
use super::source::CmdSource;
use super::tree::ParsedContext;
use crate::game::Game;

#[derive(Clone, Debug)]
pub enum Line {
    Plain(String),
    /// a `$` line: text and `$(name)` variables
    Macro(Vec<Part>),
}

#[derive(Clone, Debug)]
pub enum Part {
    Text(String),
    Var(String),
}

#[derive(Clone, Debug)]
pub struct Function {
    pub id: String,
    pub lines: Vec<Line>,
}

impl Function {
    pub fn is_macro(&self) -> bool {
        self.lines.iter().any(|l| matches!(l, Line::Macro(_)))
    }
}

#[derive(Default)]
pub struct Functions {
    pub functions: HashMap<String, Arc<Function>>,
    /// function tag → function ids (resolved, in tag order)
    pub tags: HashMap<String, Vec<String>>,
}

/// vanilla `CommandFunction.fromLines` (continuations, comments, macro lines)
pub fn parse_lines(id: &str, text: &str) -> Result<Function, String> {
    let raw: Vec<&str> = text.lines().collect();
    let mut lines = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let mut line = raw[i].trim().to_owned();
        let first = i;
        // vanilla: a line ending in `\` continues on the next one
        while line.ends_with('\\') {
            line.pop();
            i += 1;
            if i >= raw.len() {
                return Err(format!("Line continuation at end of file (line {})", first + 1));
            }
            line.push_str(raw[i].trim());
        }
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(m) = line.strip_prefix('$') {
            lines.push(Line::Macro(parse_macro(m).map_err(|e| format!("line {}: {e}", first + 1))?));
        } else {
            if line.starts_with('/') {
                return Err(format!(
                    "Unknown or invalid command '{line}' on line {} (if you intended to make a comment, use '#' not '/')",
                    first + 1
                ));
            }
            lines.push(Line::Plain(line));
        }
    }
    Ok(Function { id: id.to_owned(), lines })
}

/// vanilla `MacroFunction` line split (`$(name)`, names `[a-zA-Z0-9_]+`)
fn parse_macro(s: &str) -> Result<Vec<Part>, String> {
    let mut out = Vec::new();
    let mut rest = s;
    let mut any = false;
    while let Some(p) = rest.find("$(") {
        let (text, tail) = rest.split_at(p);
        if !text.is_empty() {
            out.push(Part::Text(text.to_owned()));
        }
        let tail = &tail[2..];
        let end = tail.find(')').ok_or("Unterminated macro variable")?;
        let name = &tail[..end];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("Invalid macro variable name '{name}'"));
        }
        out.push(Part::Var(name.to_owned()));
        any = true;
        rest = &tail[end + 1..];
    }
    if !rest.is_empty() {
        out.push(Part::Text(rest.to_owned()));
    }
    if !any {
        return Err("No variables in macro".into());
    }
    Ok(out)
}

impl Functions {
    pub fn load(source: &dyn mc_registry::ResourceSource, paths: &[String]) -> (Functions, Vec<String>) {
        let mut f = Functions::default();
        let mut errors = Vec::new();
        let mut raw_tags: HashMap<String, Vec<(String, bool)>> = HashMap::new();
        for p in paths {
            let Some(rest) = p.strip_prefix("data/") else { continue };
            let Some((ns, rel)) = rest.split_once('/') else { continue };
            if let Some(id) = rel.strip_prefix("function/").and_then(|r| r.strip_suffix(".mcfunction")) {
                let id = format!("{ns}:{id}");
                let text = source.read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
                match text.ok_or_else(|| "unreadable".to_owned()).and_then(|t| parse_lines(&id, &t)) {
                    Ok(func) => {
                        f.functions.insert(id, Arc::new(func));
                    }
                    Err(e) => errors.push(format!("Failed to load function {id}: {e}")),
                }
            } else if let Some(id) = rel.strip_prefix("tags/function/").and_then(|r| r.strip_suffix(".json")) {
                let id = format!("{ns}:{id}");
                let Some(v) = source.read(p).and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else {
                    errors.push(format!("function tag {id}: unreadable"));
                    continue;
                };
                let replace = v.get("replace").and_then(|r| r.as_bool()).unwrap_or(false);
                let entry = raw_tags.entry(id).or_default();
                if replace {
                    entry.clear();
                }
                for e in v.get("values").and_then(|x| x.as_array()).into_iter().flatten() {
                    match e {
                        serde_json::Value::String(s) => entry.push((s.clone(), true)),
                        o => {
                            if let Some(s) = o.get("id").and_then(|x| x.as_str()) {
                                entry.push((s.to_owned(), o.get("required").and_then(|r| r.as_bool()).unwrap_or(true)));
                            }
                        }
                    }
                }
            }
        }
        fn resolve(
            name: &str,
            raw: &HashMap<String, Vec<(String, bool)>>,
            fs: &HashMap<String, Arc<Function>>,
            depth: usize,
            out: &mut Vec<String>,
        ) -> Result<(), String> {
            if depth > 64 {
                return Err(format!("function tag {name} is recursive"));
            }
            let Some(list) = raw.get(name) else { return Err(format!("unknown function tag #{name}")) };
            for (e, required) in list {
                if let Some(t) = e.strip_prefix('#') {
                    match resolve(&mc_registry::qualified(t), raw, fs, depth + 1, out) {
                        Ok(()) => {}
                        Err(e) if *required => return Err(e),
                        Err(_) => {}
                    }
                } else {
                    let q = mc_registry::qualified(e);
                    if fs.contains_key(&q) {
                        if !out.contains(&q) {
                            out.push(q);
                        }
                    } else if *required {
                        return Err(format!("missing function {q}"));
                    }
                }
            }
            Ok(())
        }
        for name in raw_tags.keys() {
            let mut out = Vec::new();
            match resolve(name, &raw_tags, &f.functions, 0, &mut out) {
                Ok(()) => {
                    f.tags.insert(name.clone(), out);
                }
                Err(e) => errors.push(format!("Couldn't load tag {name} as it is missing following references: {e}")),
            }
        }
        (f, errors)
    }
}

/// vanilla `MacroFunction.stringify` of an argument value
fn stringify(t: &Tag) -> String {
    match t {
        Tag::String(s) => s.clone(),
        Tag::Float(v) => format!("{v}"),
        Tag::Double(v) => format!("{v}"),
        Tag::Byte(v) => v.to_string(),
        Tag::Short(v) => v.to_string(),
        Tag::Int(v) => v.to_string(),
        Tag::Long(v) => v.to_string(),
        other => mc_nbt::to_snbt(other),
    }
}

/// vanilla `MacroFunction.instantiate`: the macro lines with the arguments substituted.
fn instantiate(f: &Function, args: Option<&Compound>) -> CResult<Vec<String>> {
    if f.is_macro() && args.is_none() {
        return Err(tr("commands.function.error.missing_arguments", vec![Component::text(f.id.clone())]));
    }
    let mut out = Vec::with_capacity(f.lines.len());
    for l in &f.lines {
        match l {
            Line::Plain(s) => out.push(s.clone()),
            Line::Macro(parts) => {
                let mut s = String::new();
                for p in parts {
                    match p {
                        Part::Text(t) => s.push_str(t),
                        Part::Var(v) => {
                            let Some(val) = args.and_then(|a| a.get(v)) else {
                                return Err(tr(
                                    "commands.function.error.missing_argument",
                                    vec![Component::text(f.id.clone()), Component::text(v.clone())],
                                ));
                            };
                            s.push_str(&stringify(val));
                        }
                    }
                }
                out.push(s);
            }
        }
    }
    Ok(out)
}

thread_local! {
    /// commands run in the current outermost function call (vanilla max_command_sequence_length)
    static BUDGET: std::cell::Cell<i64> = const { std::cell::Cell::new(-1) };
}

/// Run a function's lines as `src` (output suppressed, permission ≥ 2); returns the number
/// of commands run.
pub fn run(g: &mut Game, f: &Function, src: &CmdSource, args: Option<&Compound>) -> CResult<i32> {
    let lines = instantiate(f, args)?;
    let outermost = BUDGET.with(|b| b.get() < 0);
    if outermost {
        let limit = match g.world.rules.get("minecraft:max_command_sequence_length") {
            Some(crate::game::world::RuleValue::Int(i)) => *i as i64,
            _ => 65536,
        };
        BUDGET.with(|b| b.set(limit));
    }
    let mut s = src.clone();
    s.silent = true;
    s.permission = s.permission.max(2);
    let mut n = 0;
    for line in lines {
        let left = BUDGET.with(|b| b.get());
        if left <= 0 {
            break;
        }
        BUDGET.with(|b| b.set(left - 1));
        exec::run_line(g, s.clone(), &line);
        n += 1;
    }
    if outermost {
        BUDGET.with(|b| b.set(-1));
    }
    Ok(n)
}

/// The functions named by a `function` argument (an id or a `#tag`).
fn resolve_arg(c: &ParsedContext, name: &str) -> CResult<(String, Vec<Arc<Function>>)> {
    let res = crate::item::resources::get();
    match arg(c, name)? {
        Arg::Id(id) => {
            let id = mc_registry::qualified(id);
            match res.functions.functions.get(&id) {
                Some(f) => Ok((id, vec![f.clone()])),
                None => Err(tr("arguments.function.unknown", vec![Component::text(id)])),
            }
        }
        Arg::TagId(t) => {
            let t = mc_registry::qualified(t.trim_start_matches('#'));
            match res.functions.tags.get(&t) {
                Some(list) => Ok((format!("#{t}"), list.iter().filter_map(|i| res.functions.functions.get(i).cloned()).collect())),
                None => Err(tr("arguments.function.tag.unknown", vec![Component::text(t)])),
            }
        }
        _ => Err(exec::not_implemented("function argument")),
    }
}

/// vanilla `FunctionCommand`
pub fn function(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let (name, funcs) = resolve_arg(c, "name")?;
    let args: Option<Compound> = if c.has("arguments") {
        match arg(c, "arguments")? {
            Arg::Compound(cmp) => Some(cmp.clone()),
            Arg::Nbt(Tag::Compound(cmp)) => Some(cmp.clone()),
            _ => None,
        }
    } else if path.contains(&"with") {
        let root: Option<Compound> = if path.contains(&"storage") {
            Some(super::storage::get(&exec::id(c, "source")?).unwrap_or_default())
        } else if path.contains(&"block") {
            let p = exec::loaded_block_pos(g, c, s, "source")?;
            Some(exec::block_entity_nbt(g, s.level, p).ok_or_else(|| tr("commands.data.block.invalid", vec![]))?)
        } else {
            let t = exec::entity(g, c, s, "source")?;
            Some(super::selector::target_nbt(g, t).ok_or_else(|| exec::not_implemented("NBT of this entity"))?)
        };
        let root = root.unwrap_or_default();
        if c.has("path") {
            let Arg::Path(p) = arg(c, "path")? else { return Err(exec::not_implemented("nbt path")) };
            let found = p.get(&Tag::Compound(root))?;
            match found.as_slice() {
                [Tag::Compound(cmp)] => Some(cmp.clone()),
                [other] => return Err(tr("commands.function.error.argument_not_compound", vec![Component::text(type_name(other))])),
                _ => return Err(tr("commands.data.get.multiple", vec![])),
            }
        } else {
            Some(root)
        }
    } else {
        None
    };
    if funcs.is_empty() {
        return Err(tr("commands.function.scheduled.no_functions", vec![Component::text(name)]));
    }
    if funcs.len() == 1 {
        success(g, s, Component::translatable("commands.function.scheduled.single", vec![Component::text(funcs[0].id.clone())]), true);
    } else {
        let list = funcs.iter().map(|f| f.id.clone()).collect::<Vec<_>>().join(", ");
        success(g, s, Component::translatable("commands.function.scheduled.multiple", vec![Component::text(list)]), true);
    }
    let mut total = 0;
    for f in &funcs {
        total += run(g, f, s, args.as_ref())?;
    }
    Ok(total)
}

fn type_name(t: &Tag) -> &'static str {
    match t {
        Tag::Byte(_) => "BYTE",
        Tag::Short(_) => "SHORT",
        Tag::Int(_) => "INT",
        Tag::Long(_) => "LONG",
        Tag::Float(_) => "FLOAT",
        Tag::Double(_) => "DOUBLE",
        Tag::String(_) => "STRING",
        Tag::List(_) => "LIST",
        Tag::Compound(_) => "COMPOUND",
        Tag::ByteArray(_) => "BYTE[]",
        Tag::IntArray(_) => "INT[]",
        Tag::LongArray(_) => "LONG[]",
    }
}

/// vanilla `ServerFunctionManager.tick`: `#minecraft:tick` as the server (suppressed output,
/// permission 2); the first call also runs `#minecraft:load` (vanilla: after each reload).
pub fn tick(g: &mut Game) {
    let res = crate::item::resources::get();
    if res.functions.functions.is_empty() {
        return;
    }
    static LOADED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let generation = Arc::as_ptr(&res) as usize;
    let mut src = CmdSource::console(g);
    src.permission = 2;
    if LOADED.swap(generation, std::sync::atomic::Ordering::Relaxed) != generation
        && let Some(list) = res.functions.tags.get("minecraft:load")
    {
        for id in list.clone() {
            if let Some(f) = res.functions.functions.get(&id).cloned() {
                let _ = run(g, &f, &src, None);
            }
        }
    }
    if let Some(list) = res.functions.tags.get("minecraft:tick") {
        for id in list.clone() {
            if let Some(f) = res.functions.functions.get(&id).cloned() {
                let _ = run(g, &f, &src, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_macros() {
        let f = parse_lines("t:x", "# comment\nsay a \\\n  b\n\n$say $(who) has $(n)\n").unwrap();
        assert_eq!(f.lines.len(), 2);
        assert!(matches!(&f.lines[0], Line::Plain(s) if s == "say a b"));
        let mut args = Compound::new();
        args.insert("who".into(), Tag::String("Alice".into()));
        args.insert("n".into(), Tag::Int(3));
        assert_eq!(instantiate(&f, Some(&args)).unwrap()[1], "say Alice has 3");
        assert!(instantiate(&f, None).is_err());
        assert!(parse_lines("t:y", "/say no").is_err());
        assert!(parse_macro("say none").is_err());
    }
}
