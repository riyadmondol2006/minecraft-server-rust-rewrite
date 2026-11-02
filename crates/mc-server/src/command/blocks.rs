//! `block_state` / `block_predicate` arguments (vanilla `BlockStateParser`,
//! `BlockPredicateArgument`).
//!
//! OWNERSHIP: agent C.

use mc_data::{Block, BlockState};
use mc_nbt::{Compound, Tag};
use mc_protocol::Component;

use super::args::{Arg, read_identifier};
use super::reader::{CResult, CmdError, StringReader};

fn e(r: &StringReader, key: &str, args: &[&str]) -> CmdError {
    CmdError::tr(key, args.iter().map(|a| Component::text(*a)).collect()).with_context(r)
}

struct Parsed {
    id: String,
    block: Option<Block>,
    tag: Option<String>,
    state: BlockState,
    props: Vec<(String, String)>,
    nbt: Option<Compound>,
}

/// vanilla `BlockStateParser.parse` (`for_testing` allows `#tags` and vague properties)
fn parse(r: &mut StringReader, for_testing: bool, allow_nbt: bool) -> CResult<Parsed> {
    let cursor = r.cursor;
    let res = parse_inner(r, for_testing, allow_nbt);
    if res.is_err() {
        r.cursor = cursor;
    }
    res
}

fn parse_inner(r: &mut StringReader, for_testing: bool, allow_nbt: bool) -> CResult<Parsed> {
    let mut p = Parsed { id: String::new(), block: None, tag: None, state: BlockState::AIR, props: Vec::new(), nbt: None };
    if r.can_read() && r.peek() == '#' {
        // vanilla readTag
        if !for_testing {
            return Err(e(r, "argument.block.tag.disallowed", &[]));
        }
        let start = r.cursor;
        r.expect('#')?;
        let id = read_identifier(r)?;
        if !crate::item::resources::get().tag_exists("minecraft:block", &id) {
            r.cursor = start;
            return Err(e(r, "arguments.block.tag.unknown", &[&id]));
        }
        p.id = id.clone();
        p.tag = Some(id);
        if r.can_read() && r.peek() == '[' {
            read_vague_properties(r, &mut p)?;
        }
    } else {
        // vanilla readBlock
        let start = r.cursor;
        let id = read_identifier(r)?;
        let block = if id.starts_with("minecraft:") { Block::from_name(&id) } else { None };
        let Some(block) = block else {
            r.cursor = start;
            return Err(e(r, "argument.block.id.invalid", &[&id]));
        };
        p.id = id;
        p.block = Some(block);
        p.state = block.default_state();
        if r.can_read() && r.peek() == '[' {
            read_properties(r, &mut p, block)?;
        }
    }
    if allow_nbt && r.can_read() && r.peek() == '{' {
        p.nbt = Some(super::args::read_compound_arg(r)?);
    }
    Ok(p)
}

/// vanilla `readProperties`
fn read_properties(r: &mut StringReader, p: &mut Parsed, block: Block) -> CResult<()> {
    r.skip();
    r.skip_whitespace();
    while r.can_read() && r.peek() != ']' {
        r.skip_whitespace();
        let key_start = r.cursor;
        let key = r.read_string()?;
        if !block.properties().any(|d| d.name == key) {
            r.cursor = key_start;
            return Err(e(r, "argument.block.property.unknown", &[&p.id, &key]));
        }
        if p.props.iter().any(|(k, _)| *k == key) {
            r.cursor = key_start;
            return Err(e(r, "argument.block.property.duplicate", &[&key, &p.id]));
        }
        r.skip_whitespace();
        if !r.can_read() || r.peek() != '=' {
            return Err(e(r, "argument.block.property.novalue", &[&key, &p.id]));
        }
        r.skip();
        r.skip_whitespace();
        let vstart = r.cursor;
        let value = r.read_string()?;
        match p.state.with(&key, &value) {
            Some(s) => {
                p.state = s;
                p.props.push((key, value));
            }
            None => {
                r.cursor = vstart;
                return Err(e(r, "argument.block.property.invalid", &[&p.id, &value, &key]));
            }
        }
        r.skip_whitespace();
        if r.can_read() {
            if r.peek() == ',' {
                r.skip();
            } else if r.peek() == ']' {
                break;
            } else {
                return Err(e(r, "argument.block.property.unclosed", &[]));
            }
        }
    }
    if r.can_read() {
        r.skip();
        return Ok(());
    }
    Err(e(r, "argument.block.property.unclosed", &[]))
}

/// vanilla `readVagueProperties`
fn read_vague_properties(r: &mut StringReader, p: &mut Parsed) -> CResult<()> {
    r.skip();
    let mut value_start: Option<usize> = None;
    r.skip_whitespace();
    while r.can_read() && r.peek() != ']' {
        r.skip_whitespace();
        let key_start = r.cursor;
        let key = r.read_string()?;
        if p.props.iter().any(|(k, _)| *k == key) {
            r.cursor = key_start;
            return Err(e(r, "argument.block.property.duplicate", &[&key, &p.id]));
        }
        r.skip_whitespace();
        if !r.can_read() || r.peek() != '=' {
            r.cursor = key_start;
            return Err(e(r, "argument.block.property.novalue", &[&key, &p.id]));
        }
        r.skip();
        r.skip_whitespace();
        value_start = Some(r.cursor);
        let value = r.read_string()?;
        p.props.push((key, value));
        r.skip_whitespace();
        if r.can_read() {
            value_start = None;
            if r.peek() == ',' {
                r.skip();
            } else if r.peek() == ']' {
                break;
            } else {
                return Err(e(r, "argument.block.property.unclosed", &[]));
            }
        }
    }
    if r.can_read() {
        r.skip();
        return Ok(());
    }
    if let Some(v) = value_start {
        r.cursor = v;
    }
    Err(e(r, "argument.block.property.unclosed", &[]))
}

/// vanilla `BlockStateArgument.parse`
pub fn read_block_state(r: &mut StringReader) -> CResult<Arg> {
    let p = parse(r, false, true)?;
    Ok(Arg::Block { state: p.state, props: p.props, nbt: p.nbt })
}

/// vanilla `BlockPredicateArgument.parse`
pub fn read_block_predicate(r: &mut StringReader) -> CResult<Arg> {
    let p = parse(r, true, true)?;
    Ok(Arg::BlockPredicate { tag: p.tag, block: p.block, props: p.props, nbt: p.nbt })
}

/// vanilla `BlockPredicateArgument.BlockPredicate/TagPredicate.test` (`be_nbt`: the block
/// entity's `saveWithFullMetadata`, when present).
pub fn test_block_predicate(arg: &Arg, state: BlockState, be_nbt: Option<&Compound>) -> bool {
    let Arg::BlockPredicate { tag, block, props, nbt } = arg else { return false };
    match (tag, block) {
        (Some(t), _) => {
            if !crate::block::tags::state_has(state, t) {
                return false;
            }
            // vague properties: each must exist on the block and match
            for (k, v) in props {
                if state.get(k) != Some(v.as_str()) || !state.block().properties().any(|d| d.name == k && d.values.contains(&v.as_str())) {
                    return false;
                }
            }
        }
        (None, Some(b)) => {
            if state.block() != *b {
                return false;
            }
            for (k, v) in props {
                if state.get(k) != Some(v.as_str()) {
                    return false;
                }
            }
        }
        (None, None) => return false,
    }
    match nbt {
        Some(n) => {
            be_nbt.is_some_and(|be| crate::predicate::compare_nbt(Some(&Tag::Compound(n.clone())), Some(&Tag::Compound(be.clone())), true))
        }
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_state_errors() {
        let mut r = StringReader::new("minecraft:oak_stairs[facing=east,half=top]{a:1b}");
        let Arg::Block { state, props, nbt } = read_block_state(&mut r).unwrap() else { panic!() };
        assert_eq!(state.get("facing"), Some("east"));
        assert_eq!(props.len(), 2);
        assert!(nbt.is_some());
        let mut r = StringReader::new("stone[foo=bar]");
        let err = read_block_state(&mut r).unwrap_err();
        assert_eq!(err.cursor, 6);
        assert!(err.plain().contains("argument.block.property.unknown"), "{}", err.plain());
        let mut r = StringReader::new("nosuch_block");
        assert_eq!(read_block_state(&mut r).unwrap_err().cursor, 0);
        let mut r = StringReader::new("#minecraft:logs");
        assert!(read_block_state(&mut r).unwrap_err().plain().contains("argument.block.tag.disallowed"));
        let mut r = StringReader::new("oak_stairs[facing=east");
        let err = read_block_state(&mut r).unwrap_err();
        assert!(err.plain().contains("argument.block.property.unclosed"));
    }
}
