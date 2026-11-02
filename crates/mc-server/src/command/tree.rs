//! The vanilla command tree (generated from the official server's report, `tree_gen.rs`) and
//! Brigadier's parse (`CommandDispatcher.parseNodes`, `CommandNode.getRelevantNodes`,
//! `LiteralCommandNode.parse`) plus Minecraft's `Commands.getParseException`/`finishParsing`
//! error selection.
//!
//! OWNERSHIP: agent C.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::args::{self, Arg};
use super::reader::{CResult, CmdError, StringReader, ex};
use super::source::CmdSource;

/// One node of the generated tree.
pub struct NodeDef {
    /// 0 root, 1 literal, 2 argument
    pub kind: u8,
    pub name: &'static str,
    pub parser: &'static str,
    /// argument properties (JSON) or empty
    pub props: &'static str,
    pub executable: bool,
    pub children: &'static [u16],
    pub redirect: Option<u16>,
    /// required permission level (0 = none)
    pub perm: u8,
}

pub fn nodes() -> &'static [NodeDef] {
    super::tree_gen::NODES
}

/// Parsed argument properties per node (lazy, once).
pub fn props(i: usize) -> &'static serde_json::Value {
    static P: OnceLock<Vec<serde_json::Value>> = OnceLock::new();
    &P.get_or_init(|| {
        nodes()
            .iter()
            .map(|n| if n.props.is_empty() { serde_json::Value::Null } else { serde_json::from_str(n.props).unwrap_or_default() })
            .collect()
    })[i]
}

/// Literal children by name, per node (vanilla `CommandNode.literals`).
fn literal_index(i: usize) -> &'static HashMap<&'static str, usize> {
    static L: OnceLock<Vec<HashMap<&'static str, usize>>> = OnceLock::new();
    &L.get_or_init(|| {
        nodes()
            .iter()
            .map(|n| {
                n.children.iter().filter(|c| nodes()[**c as usize].kind == 1).map(|c| (nodes()[*c as usize].name, *c as usize)).collect()
            })
            .collect()
    })[i]
}

/// Root child by literal name.
pub fn root_literal(name: &str) -> Option<usize> {
    literal_index(0).get(name).copied()
}

/// vanilla `canUse(source)` (permission levels from the tree dump; nodes a dedicated server does
/// not register, like `publish` or feature-gated game rules, are absent from the dump)
pub fn can_use(i: usize, src: &CmdSource) -> bool {
    src.permission >= nodes()[i].perm as i32
}

/// A parsed context (vanilla `CommandContextBuilder`): visited nodes with ranges, arguments, an
/// optional child context after a redirect.
#[derive(Clone, Debug, Default)]
pub struct ParsedContext {
    pub nodes: Vec<(usize, usize, usize)>,
    pub args: Vec<(String, Arg, (usize, usize))>,
    /// the node whose `executes` would run (last executable visited)
    pub command: Option<usize>,
    pub child: Option<Box<ParsedContext>>,
    pub start: usize,
    /// the node this context was parsed from (root, or a redirect target)
    pub root: usize,
}

impl ParsedContext {
    pub fn arg(&self, name: &str) -> Option<&Arg> {
        self.args.iter().rev().find(|(n, _, _)| n == name).map(|(_, a, _)| a)
    }
    pub fn has(&self, name: &str) -> bool {
        self.arg(name).is_some()
    }
    pub fn range_is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    /// Node names along the path (literals and argument names), e.g. `["give","targets","item"]`.
    pub fn path(&self) -> Vec<&'static str> {
        self.nodes.iter().map(|(n, _, _)| nodes()[*n].name).collect()
    }
    /// The last context in the redirect chain.
    pub fn last(&self) -> &ParsedContext {
        match &self.child {
            Some(c) => c.last(),
            None => self,
        }
    }
}

/// vanilla `ParseResults`
pub struct Parse {
    pub context: ParsedContext,
    pub reader: StringReader,
    pub errors: Vec<(usize, CmdError)>,
}

/// vanilla `CommandNode.getRelevantNodes`
fn relevant(node: usize, r: &StringReader) -> Vec<usize> {
    let lit = literal_index(node);
    let kids = nodes()[node].children;
    if !lit.is_empty() {
        let mut probe = r.clone();
        let start = probe.cursor;
        while probe.can_read() && probe.peek() != ' ' {
            probe.skip();
        }
        let text = probe.slice(start, probe.cursor);
        if let Some(l) = lit.get(text.as_str()) {
            return vec![*l];
        }
    }
    kids.iter().map(|c| *c as usize).filter(|c| nodes()[*c].kind == 2).collect()
}

/// Parse one child node at the reader (literal match or argument).
fn parse_node(child: usize, r: &mut StringReader, ctx: &mut ParsedContext, src: &CmdSource) -> CResult<()> {
    let n = &nodes()[child];
    let start = r.cursor;
    if n.kind == 1 {
        // vanilla LiteralCommandNode.parse
        let lit: Vec<char> = n.name.chars().collect();
        if r.can_read_n(lit.len()) && r.slice(start, start + lit.len()) == n.name {
            r.cursor = start + lit.len();
            if !r.can_read() || r.peek() == ' ' {
                ctx.nodes.push((child, start, r.cursor));
                return Ok(());
            }
            r.cursor = start;
        }
        return Err(ex::literal_incorrect(r, n.name));
    }
    let value = args::parse(child, n.parser, props(child), r, src)?;
    ctx.args.push((n.name.to_owned(), value, (start, r.cursor)));
    ctx.nodes.push((child, start, r.cursor));
    Ok(())
}

/// vanilla `CommandDispatcher.parseNodes`
fn parse_nodes(node: usize, original: &StringReader, so_far: &ParsedContext, src: &CmdSource) -> Parse {
    let mut errors: Vec<(usize, CmdError)> = Vec::new();
    let mut potentials: Vec<Parse> = Vec::new();
    let cursor = original.cursor;
    for child in relevant(node, original) {
        if !can_use(child, src) {
            continue;
        }
        let mut ctx = so_far.clone();
        let mut r = original.clone();
        let res = parse_node(child, &mut r, &mut ctx, src).and_then(|_| {
            if r.can_read() && r.peek() != ' ' {
                return Err(ex::expected_separator(&r));
            }
            Ok(())
        });
        if let Err(e) = res {
            errors.push((child, e));
            r.cursor = cursor;
            continue;
        }
        if nodes()[child].executable {
            ctx.command = Some(child);
        }
        let redirect = nodes()[child].redirect;
        if r.can_read_n(if redirect.is_none() { 2 } else { 1 }) {
            r.skip();
            if let Some(red) = redirect {
                let child_ctx = ParsedContext { start: r.cursor, root: red as usize, ..Default::default() };
                let p = parse_nodes(red as usize, &r, &child_ctx, src);
                ctx.child = Some(Box::new(p.context));
                return Parse { context: ctx, reader: p.reader, errors: p.errors };
            }
            potentials.push(parse_nodes(child, &r, &ctx, src));
        } else {
            potentials.push(Parse { context: ctx, reader: r, errors: Vec::new() });
        }
    }
    if !potentials.is_empty() {
        // vanilla sort: fully consumed first, then error-free first (stable)
        potentials.sort_by(|a, b| {
            let ka = (a.reader.can_read(), !a.errors.is_empty());
            let kb = (b.reader.can_read(), !b.errors.is_empty());
            ka.cmp(&kb)
        });
        return potentials.into_iter().next().unwrap();
    }
    Parse { context: so_far.clone(), reader: original.clone(), errors }
}

/// Parse a command line (without the leading slash) for `src`.
pub fn parse(line: &str, src: &CmdSource) -> Parse {
    let r = StringReader::new(line);
    parse_nodes(0, &r, &ParsedContext::default(), src)
}

/// vanilla `Commands.getParseException` + `ContextChain.tryFlatten` failure.
pub fn check(p: &Parse) -> CResult<()> {
    if p.reader.can_read() {
        if p.errors.len() == 1 {
            return Err(p.errors[0].1.clone());
        }
        if p.context.range_is_empty() {
            return Err(ex::unknown_command(&p.reader));
        }
        return Err(ex::unknown_argument(&p.reader));
    }
    // the last context in the chain must have a command
    // vanilla withCommand(child.getCommand()) per visited node: the last node decides
    let last = p.context.last();
    if !last.nodes.last().is_some_and(|(n, _, _)| nodes()[*n].executable) {
        return Err(ex::unknown_command(&p.reader));
    }
    Ok(())
}

/// vanilla `finishParsing` failure output: the message, then (with input) the context line
/// `...<10 chars before><rest>` + `<--[HERE]`.
pub fn failure_lines(e: &CmdError) -> Vec<mc_protocol::Component> {
    use mc_protocol::Component;
    let mut v = vec![(*e.message).clone().color("red")];
    if let (Some(input), true) = (&e.input, e.cursor >= 0) {
        let chars: Vec<char> = input.chars().collect();
        let cursor = (e.cursor as usize).min(chars.len());
        let mut ctx = Component::text("").color("gray");
        if cursor > 10 {
            ctx = ctx.append(Component::text("..."));
        }
        ctx = ctx.append(Component::text(chars[cursor.saturating_sub(10)..cursor].iter().collect::<String>()));
        if cursor < chars.len() {
            let mut rest = Component::text(chars[cursor..].iter().collect::<String>()).color("red");
            rest.style.underlined = Some(true);
            ctx = ctx.append(rest);
        }
        ctx = ctx.append(Component::translatable("command.context.here", vec![]).color("red").italic(true));
        v.push(ctx);
    }
    v
}

/// Usage text of a node (vanilla `getUsageText`): literal name or `<name>`.
fn usage_text(i: usize) -> String {
    let n = &nodes()[i];
    if n.kind == 2 { format!("<{}>", n.name) } else { n.name.to_owned() }
}

fn usable_children(i: usize, src: &CmdSource) -> Vec<usize> {
    nodes()[i].children.iter().map(|c| *c as usize).filter(|c| can_use(*c, src)).collect()
}

/// Brigadier `CommandDispatcher.getSmartUsage(node, source, optional, deep)`
fn smart(i: usize, src: &CmdSource, optional: bool, deep: bool) -> Option<String> {
    if !can_use(i, src) {
        return None;
    }
    let n = &nodes()[i];
    let me = if optional { format!("[{}]", usage_text(i)) } else { usage_text(i) };
    let child_optional = n.executable;
    let (open, close) = if child_optional { ("[", "]") } else { ("(", ")") };
    if !deep {
        if let Some(r) = n.redirect {
            let target = if r == 0 { "...".to_owned() } else { format!("-> {}", usage_text(r as usize)) };
            return Some(format!("{me} {target}"));
        }
        let kids = usable_children(i, src);
        if kids.len() == 1 {
            if let Some(u) = smart(kids[0], src, child_optional, child_optional) {
                return Some(format!("{me} {u}"));
            }
        } else if kids.len() > 1 {
            let mut uses: Vec<String> = Vec::new();
            for k in &kids {
                if let Some(u) = smart(*k, src, child_optional, true)
                    && !uses.contains(&u)
                {
                    uses.push(u);
                }
            }
            if uses.len() == 1 {
                let u = &uses[0];
                return Some(format!("{me} {}", if child_optional { format!("[{u}]") } else { u.clone() }));
            } else if uses.len() > 1 {
                let alts: Vec<String> = kids.iter().map(|k| usage_text(*k)).collect();
                return Some(format!("{me} {open}{}{close}", alts.join("|")));
            }
        }
    }
    Some(me)
}

/// Smart usages of the children of node `i` (vanilla `getSmartUsage(node, source)` values).
pub fn smart_usage(i: usize, src: &CmdSource) -> Vec<String> {
    let optional = nodes()[i].executable;
    usable_children(i, src).into_iter().filter_map(|c| smart(c, src, optional, false)).collect()
}

/// Smart usage of one root command (for `/help`).
pub fn smart_usage_root(i: usize, src: &CmdSource) -> Vec<String> {
    smart(i, src, false, false).into_iter().collect()
}

/// Network properties of an argument parser (vanilla `ArgumentTypeInfo.serializeToNetwork`).
fn parser_properties(parser: &str, p: &serde_json::Value) -> Vec<u8> {
    use mc_protocol::codec::WriteExt;
    let mut w = Vec::new();
    let num = |w: &mut Vec<u8>, kind: &str| {
        let (min, max) = (p.get("min"), p.get("max"));
        let flags = (min.is_some() as u8) | ((max.is_some() as u8) << 1);
        w.put_u8(flags);
        for v in [min, max].into_iter().flatten() {
            match kind {
                "f" => w.put_f32(v.as_f64().unwrap_or(0.0) as f32),
                "d" => w.put_f64(v.as_f64().unwrap_or(0.0)),
                "i" => w.put_i32(v.as_i64().unwrap_or(0) as i32),
                _ => w.put_i64(v.as_i64().unwrap_or(0)),
            }
        }
    };
    match parser {
        "brigadier:float" => num(&mut w, "f"),
        "brigadier:double" => num(&mut w, "d"),
        "brigadier:integer" => num(&mut w, "i"),
        "brigadier:long" => num(&mut w, "l"),
        "brigadier:string" => {
            let ty = match p.get("type").and_then(|v| v.as_str()) {
                Some("phrase") => 1,
                Some("greedy") => 2,
                _ => 0,
            };
            w.put_varint(ty);
        }
        "minecraft:entity" => {
            let single = p.get("amount").and_then(|v| v.as_str()) == Some("single");
            let players = p.get("type").and_then(|v| v.as_str()) == Some("players");
            w.put_u8((single as u8) | ((players as u8) << 1));
        }
        "minecraft:score_holder" => {
            let multiple = p.get("amount").and_then(|v| v.as_str()) == Some("multiple");
            w.put_u8(multiple as u8);
        }
        "minecraft:time" => w.put_i32(p.get("min").and_then(|v| v.as_i64()).unwrap_or(0) as i32),
        "minecraft:resource_or_tag"
        | "minecraft:resource_or_tag_key"
        | "minecraft:resource"
        | "minecraft:resource_key"
        | "minecraft:resource_selector" => {
            w.put_str(p.get("registry").and_then(|v| v.as_str()).unwrap_or("minecraft:block"));
        }
        _ => {}
    }
    w
}

/// Parsers whose values the client cannot complete itself (vanilla nodes with custom
/// `suggests(...)` providers send `minecraft:ask_server`).
fn asks_server(parser: &str) -> bool {
    matches!(
        parser,
        "minecraft:resource_location"
            | "minecraft:function"
            | "minecraft:loot_table"
            | "minecraft:loot_predicate"
            | "minecraft:loot_modifier"
            | "minecraft:dialog"
    )
}

/// vanilla `Commands.sendCommands`: the usable part of the tree for `src`.
pub fn commands_packet(src: &CmdSource) -> mc_protocol::packets::play::Commands {
    use mc_protocol::packets::play::{CommandNode, Commands, node_flags};
    let defs = nodes();
    let mut map: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<CommandNode> = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    map.insert(0, 0);
    out.push(CommandNode { flags: node_flags::ROOT, children: vec![], redirect: 0, name: String::new(), parser: None, suggestions: None });
    queue.push_back(0usize);
    while let Some(i) = queue.pop_front() {
        let mine = map[&i];
        for c in usable_children(i, src) {
            let idx = *map.entry(c).or_insert_with(|| {
                let n = &defs[c];
                let mut flags = if n.kind == 1 { node_flags::LITERAL } else { node_flags::ARGUMENT };
                if n.executable {
                    flags |= node_flags::EXECUTABLE;
                }
                if n.perm > 0 {
                    flags |= node_flags::RESTRICTED;
                }
                let (parser, suggestions) = if n.kind == 2 {
                    let id = mc_data::registries::COMMAND_ARGUMENT_TYPE.id_of(n.parser).unwrap_or(0) as i32;
                    let sug = asks_server(n.parser).then(|| "minecraft:ask_server".to_owned());
                    if sug.is_some() {
                        flags |= node_flags::CUSTOM_SUGGESTIONS;
                    }
                    (Some((id, parser_properties(n.parser, props(c)))), sug)
                } else {
                    (None, None)
                };
                out.push(CommandNode { flags, children: vec![], redirect: 0, name: n.name.to_owned(), parser, suggestions });
                queue.push_back(c);
                out.len() - 1
            });
            out[mine].children.push(idx as i32);
        }
    }
    // redirects (targets are the root or `execute`, both already mapped)
    for (def, idx) in map.clone() {
        if let Some(r) = defs[def].redirect
            && let Some(&to) = map.get(&(r as usize))
        {
            out[idx].flags |= node_flags::REDIRECT;
            out[idx].redirect = to as i32;
        }
    }
    Commands { nodes: out, root: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console() -> CmdSource {
        CmdSource::console_for_tests()
    }

    #[test]
    fn generated_tree_is_consistent() {
        let n = nodes();
        assert_eq!(n[0].kind, 0);
        for (i, d) in n.iter().enumerate() {
            for c in d.children {
                assert!((*c as usize) < n.len(), "node {i}");
            }
        }
        assert!(root_literal("execute").is_some() && root_literal("give").is_some());
    }

    #[test]
    fn parse_errors_like_brigadier() {
        let src = console();
        let p = parse("nosuchcommand", &src);
        let e = check(&p).unwrap_err();
        assert_eq!(e.cursor, 0);
        let p = parse("time set", &src);
        assert!(check(&p).is_err());
        let p = parse("time add 100", &src);
        check(&p).unwrap();
        assert_eq!(p.context.path(), vec!["time", "add", "time"]);
        let p = parse("time sett day", &src);
        let e = check(&p).unwrap_err();
        assert_eq!(e.cursor, 5);
        // `execute run` redirects to the root
        let p = parse("execute run seed", &src);
        check(&p).unwrap();
        assert_eq!(p.context.child.as_ref().unwrap().path(), vec!["seed"]);
    }

    #[test]
    fn smart_usage_like_brigadier() {
        let src = console();
        let u = smart_usage_root(root_literal("time").unwrap(), &src);
        assert_eq!(u, vec!["time (set|add|pause|resume|rate|query|of)".to_owned()]);
        let u = smart_usage_root(root_literal("seed").unwrap(), &src);
        assert_eq!(u, vec!["seed".to_owned()]);
        let pkt = commands_packet(&src);
        assert!(pkt.nodes.len() > 1000);
        // a player without permissions sees only level-0 commands
        let mut p = console();
        p.permission = 0;
        let small = commands_packet(&p);
        assert!(small.nodes.len() < pkt.nodes.len());
    }
}
