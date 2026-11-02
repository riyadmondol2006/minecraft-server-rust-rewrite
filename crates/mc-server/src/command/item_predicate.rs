//! `item_stack` (vanilla `ItemParser`) and `item_predicate` (vanilla `ItemPredicateArgument` over
//! the packrat grammar `ComponentPredicateParser.createGrammar`) arguments.
//!
//! The predicate grammar is a packrat grammar with `ErrorCollector.LongestOnly`: on failure the
//! first error stored at the furthest position is thrown. This port is a recursive descent that
//! stores errors the same way (terminals skip whitespace first; `cut` stops alternatives).
//!
//! OWNERSHIP: agent C.

use mc_nbt::Tag;
use mc_protocol::Component;

use super::args::{Arg, is_identifier_char, parse_identifier, read_identifier};
use super::reader::{CResult, CmdError, StringReader, ex};
use crate::item::ItemStack;
use crate::predicate::{ComponentPredicate, Ints, Tags};

fn e1(key: &str, a: &str) -> CmdError {
    CmdError::tr(key, vec![Component::text(a)])
}

/// Data component types that have no persistent codec (vanilla `isTransient`).
const TRANSIENT: &[&str] = &["minecraft:creative_slot_lock", "minecraft:additional_trade_cost", "minecraft:map_post_processing"];

fn component_type(id: &str) -> bool {
    mc_data::registries::DATA_COMPONENT_TYPE.id_of(id).is_some() && !TRANSIENT.contains(&id)
}

fn item_id(id: &str) -> Option<i32> {
    mc_data::registries::ITEM.id_of(id).map(|v| v as i32)
}

/// vanilla `ItemParser.State.readComponentType`
fn read_component_type(r: &mut StringReader) -> CResult<String> {
    if !r.can_read() {
        return Err(CmdError::tr("arguments.item.component.expected", vec![]).with_context(r));
    }
    let cursor = r.cursor;
    let id = read_identifier(r)?;
    if !component_type(&id) {
        r.cursor = cursor;
        return Err(e1("arguments.item.component.unknown", &id).with_context(r));
    }
    Ok(id)
}

/// vanilla `ItemArgument.parse` → `ItemParser.parse`
pub fn read_item_stack(r: &mut StringReader) -> CResult<Arg> {
    let cursor = r.cursor;
    let res = read_item_stack_inner(r);
    if res.is_err() {
        r.cursor = cursor;
    }
    res
}

fn read_item_stack_inner(r: &mut StringReader) -> CResult<Arg> {
    let cursor = r.cursor;
    let id = read_identifier(r)?;
    let Some(item) = item_id(&id) else {
        r.cursor = cursor;
        return Err(e1("argument.item.id.invalid", &id).with_context(r));
    };
    let mut added: Vec<(String, Tag)> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    if r.can_read() && r.peek() == '[' {
        r.expect('[')?;
        let mut seen: Vec<String> = Vec::new();
        while r.can_read() && r.peek() != ']' {
            r.skip_whitespace();
            if r.can_read() && r.peek() == '!' {
                r.skip();
                let ty = read_component_type(r)?;
                if seen.contains(&ty) {
                    return Err(e1("arguments.item.component.repeated", &ty));
                }
                seen.push(ty.clone());
                removed.push(ty);
                r.skip_whitespace();
            } else {
                let ty = read_component_type(r)?;
                if seen.contains(&ty) {
                    return Err(e1("arguments.item.component.repeated", &ty));
                }
                seen.push(ty.clone());
                r.skip_whitespace();
                r.expect('=')?;
                r.skip_whitespace();
                // vanilla readComponent: SNBT, then the component codec (codec validation is
                // not ported: any value of the right SNBT syntax is accepted)
                let tag = super::snbt::read_tag(r)?;
                added.push((ty, tag));
                r.skip_whitespace();
            }
            if !r.can_read() || r.peek() != ',' {
                break;
            }
            r.skip();
            r.skip_whitespace();
            if !r.can_read() {
                return Err(CmdError::tr("arguments.item.component.expected", vec![]).with_context(r));
            }
        }
        r.expect(']')?;
    }
    Ok(Arg::Item { item, added, removed })
}

/// Build an `ItemStack` from an `item_stack` argument (vanilla `ItemInput.createItemStack`).
pub fn create_stack(arg: &Arg, count: i32) -> Option<ItemStack> {
    let Arg::Item { item, added, removed } = arg else { return None };
    let mut s = ItemStack::new(*item, count);
    for (k, v) in added {
        s.set_component(k, v.clone());
    }
    for k in removed {
        s.remove_component(k);
    }
    Some(s)
}

// ---- item predicate --------------------------------------------------------------------------

/// One test of the predicate (vanilla `Predicate<ItemStack>` built by the grammar context).
#[derive(Clone, Debug)]
pub enum ItemTest {
    Item(i32),
    Tag(String),
    /// `count` pseudo-component/predicate
    Count(Ints),
    /// `component` (presence; `has` over the merged components)
    Has(String),
    /// `component=value` (exact equality with the merged component)
    Equals(String, Tag),
    /// `predicate~value`
    Predicate(Box<ComponentPredicate>),
    Not(Box<ItemTest>),
    AnyOf(Vec<ItemTest>),
}

/// Parsed `item_predicate`: all tests must pass (vanilla `Util.allOf`).
#[derive(Clone, Debug, Default)]
pub struct ItemPredicateArg {
    pub tests: Vec<ItemTest>,
}

impl ItemPredicateArg {
    pub fn test(&self, s: &ItemStack) -> bool {
        self.tests.iter().all(|t| t.test(s))
    }
}

impl ItemTest {
    pub fn test(&self, s: &ItemStack) -> bool {
        match self {
            ItemTest::Item(i) => s.item == *i && !s.is_empty(),
            ItemTest::Tag(t) => !s.is_empty() && crate::item::resources::get().item_in_tag(t, s.item),
            ItemTest::Count(r) => r.matches(s.get_count()),
            ItemTest::Has(c) => s.has_component(c),
            ItemTest::Equals(c, v) => s.component(c).is_some_and(|cur| crate::item::json_nbt::nbt_eq(&cur, v)),
            ItemTest::Predicate(p) => p.matches(&|n: &str| s.component(n)),
            ItemTest::Not(t) => !t.test(s),
            ItemTest::AnyOf(v) => v.iter().any(|t| t.test(s)),
        }
    }
}

/// vanilla `ErrorCollector.LongestOnly`
struct Errors {
    cursor: i64,
    list: Vec<CmdError>,
}

impl Errors {
    fn store(&mut self, cursor: usize, e: CmdError) {
        let c = cursor as i64;
        if c > self.cursor {
            self.cursor = c;
            self.list.clear();
        }
        if c == self.cursor {
            self.list.push(e);
        }
    }
}

struct P<'r> {
    r: &'r mut StringReader,
    errs: Errors,
}

/// What a test atom names.
enum Lookup {
    Component(String),
    Predicate(String),
}

impl P<'_> {
    /// `StringReaderTerms.character`
    fn ch(&mut self, c: char) -> bool {
        self.r.skip_whitespace();
        let mark = self.r.cursor;
        if !self.r.can_read() || self.r.read() != c {
            let e = ex::literal_incorrect(&at(self.r, mark), &c.to_string());
            self.errs.store(mark, e);
            return false;
        }
        true
    }

    /// `IdentifierParseRule` (`Identifier.readNonEmpty`); None without storing an error
    fn id(&mut self) -> Option<String> {
        self.r.skip_whitespace();
        let start = self.r.cursor;
        while self.r.can_read() && is_identifier_char(self.r.peek()) {
            self.r.skip();
        }
        let raw = self.r.slice(start, self.r.cursor);
        if raw.is_empty() {
            return None;
        }
        match parse_identifier(&raw) {
            Some(id) => Some(id),
            None => {
                self.r.cursor = start;
                None
            }
        }
    }

    /// `ResourceLookupRule.parse` with `validate`
    fn lookup<T>(&mut self, validate: impl Fn(&StringReader, &str) -> CResult<T>) -> Option<T> {
        self.r.skip_whitespace();
        let mark = self.r.cursor;
        match self.id() {
            Some(id) => match validate(self.r, &id) {
                Ok(v) => Some(v),
                Err(e) => {
                    self.errs.store(mark, e);
                    None
                }
            },
            None => {
                let e = CmdError::tr("argument.id.invalid", vec![]).at(&self.r.string, mark);
                self.errs.store(mark, e);
                None
            }
        }
    }

    /// `TagParseRule`
    fn tag(&mut self) -> Option<Tag> {
        self.r.skip_whitespace();
        let mark = self.r.cursor;
        match super::snbt::read_tag(self.r) {
            Ok(t) => Some(t),
            Err(e) => {
                self.errs.store(mark, e);
                None
            }
        }
    }

    /// rule `type`: element | '#' cut tag | '*'; `Some(None)` = any
    fn typ(&mut self) -> Option<Option<ItemTest>> {
        let mark = self.r.cursor;
        if let Some(t) = self.lookup(|r, id| match item_id(id) {
            Some(i) => Ok(ItemTest::Item(i)),
            None => Err(e1("argument.item.id.invalid", id).with_context(r)),
        }) {
            return Some(Some(t));
        }
        self.r.cursor = mark;
        if self.ch('#') {
            let t = self.lookup(|r, id| {
                if crate::item::resources::get().tag_exists("minecraft:item", id) {
                    Ok(ItemTest::Tag(id.to_owned()))
                } else {
                    Err(e1("arguments.item.tag.unknown", id).with_context(r))
                }
            });
            return t.map(Some);
        }
        self.r.cursor = mark;
        if self.ch('*') {
            return Some(None);
        }
        self.r.cursor = mark;
        None
    }

    fn component_lookup(&mut self) -> Option<Lookup> {
        self.lookup(|r, id| {
            if id == "minecraft:count" || component_type(id) {
                Ok(Lookup::Component(id.to_owned()))
            } else {
                Err(e1("arguments.item.component.unknown", id).with_context(r))
            }
        })
    }

    fn predicate_lookup(&mut self) -> Option<Lookup> {
        self.lookup(|r, id| {
            if id == "minecraft:count"
                || mc_data::registries::DATA_COMPONENT_PREDICATE_TYPE.id_of(id).is_some()
                || mc_data::registries::DATA_COMPONENT_TYPE.id_of(id).is_some()
            {
                Ok(Lookup::Predicate(id.to_owned()))
            } else {
                Err(e1("arguments.item.predicate.unknown", id).with_context(r))
            }
        })
    }

    /// rule `test` (a complex rule: value decoding errors are stored at the end mark)
    fn test(&mut self) -> Option<ItemTest> {
        let mark = self.r.cursor;
        // component_type '=' cut tag
        if let Some(Lookup::Component(c)) = self.component_lookup()
            && self.ch('=')
        {
            let v = self.tag()?;
            return self.decode_component(&c, v);
        }
        self.r.cursor = mark;
        // predicate_type '~' cut tag
        if let Some(Lookup::Predicate(p)) = self.predicate_lookup()
            && self.ch('~')
        {
            let v = self.tag()?;
            return self.decode_predicate(&p, v);
        }
        self.r.cursor = mark;
        // component_type (presence)
        match self.component_lookup() {
            Some(Lookup::Component(c)) if c == "minecraft:count" => Some(ItemTest::Count(Ints::default())),
            Some(Lookup::Component(c)) => Some(ItemTest::Has(c)),
            _ => {
                self.r.cursor = mark;
                None
            }
        }
    }

    fn decode_component(&mut self, c: &str, v: Tag) -> Option<ItemTest> {
        if c == "minecraft:count" {
            return self.decode_count(c, v, "arguments.item.component.malformed");
        }
        Some(ItemTest::Equals(c.to_owned(), v))
    }

    fn decode_count(&mut self, id: &str, v: Tag, key: &str) -> Option<ItemTest> {
        match Ints::parse(&crate::item::json_nbt::nbt_to_json(&v)) {
            Ok(r) => Some(ItemTest::Count(r)),
            Err(m) => {
                let e = CmdError::tr(key, vec![Component::text(id), Component::text(m)]).with_context(self.r);
                self.errs.store(self.r.cursor, e);
                None
            }
        }
    }

    fn decode_predicate(&mut self, p: &str, v: Tag) -> Option<ItemTest> {
        if p == "minecraft:count" {
            return self.decode_count(p, v, "arguments.item.predicate.malformed");
        }
        if mc_data::registries::DATA_COMPONENT_PREDICATE_TYPE.id_of(p).is_none() {
            // component existence predicate: Unit codec (`{}`)
            if matches!(&v, Tag::Compound(c) if c.is_empty()) {
                return Some(ItemTest::Has(p.to_owned()));
            }
            let e = CmdError::tr("arguments.item.predicate.malformed", vec![Component::text(p), Component::text("Not a map")])
                .with_context(self.r);
            self.errs.store(self.r.cursor, e);
            return None;
        }
        let res = crate::item::resources::get();
        let tags = Tags::from_resources(&res);
        let json = crate::item::json_nbt::nbt_to_json(&v);
        match ComponentPredicate::parse(p, &json, &tags) {
            Ok(cp) => Some(ItemTest::Predicate(Box::new(cp))),
            Err(m) => {
                let e =
                    CmdError::tr("arguments.item.predicate.malformed", vec![Component::text(p), Component::text(m)]).with_context(self.r);
                self.errs.store(self.r.cursor, e);
                None
            }
        }
    }

    /// rule `term`: test | '!' negation
    fn term(&mut self) -> Option<ItemTest> {
        let mark = self.r.cursor;
        if let Some(t) = self.test() {
            return Some(t);
        }
        self.r.cursor = mark;
        if self.ch('!')
            && let Some(t) = self.test()
        {
            return Some(ItemTest::Not(Box::new(t)));
        }
        self.r.cursor = mark;
        None
    }

    /// rule `alternatives`: term ('|' alternatives)?
    fn alternatives(&mut self) -> Option<Vec<ItemTest>> {
        let t = self.term()?;
        let mut out = vec![t];
        let mark = self.r.cursor;
        if self.ch('|')
            && let Some(rest) = self.alternatives()
        {
            out.extend(rest);
            return Some(out);
        }
        self.r.cursor = mark;
        Some(out)
    }

    /// rule `conditions`: alternatives (',' conditions)?
    fn conditions(&mut self) -> Option<Vec<ItemTest>> {
        let alts = self.alternatives()?;
        let first = if alts.len() == 1 { alts.into_iter().next().unwrap() } else { ItemTest::AnyOf(alts) };
        let mut out = vec![first];
        let mark = self.r.cursor;
        if self.ch(',')
            && let Some(rest) = self.conditions()
        {
            out.extend(rest);
            return Some(out);
        }
        self.r.cursor = mark;
        Some(out)
    }

    /// rule `top`: type '[' cut conditions? ']' | type
    fn top(&mut self) -> Option<Vec<ItemTest>> {
        let mark = self.r.cursor;
        if let Some(t) = self.typ() {
            let after = self.r.cursor;
            if self.ch('[') {
                let m = self.r.cursor;
                let conds = match self.conditions() {
                    Some(c) => c,
                    None => {
                        self.r.cursor = m;
                        Vec::new()
                    }
                };
                if !self.ch(']') {
                    return None;
                }
                let mut out: Vec<ItemTest> = t.into_iter().collect();
                out.extend(conds);
                return Some(out);
            }
            self.r.cursor = after;
        }
        self.r.cursor = mark;
        let t = self.typ()?;
        Some(t.into_iter().collect())
    }
}

/// A copy of `r` positioned at `cursor` (for errors created at a mark).
fn at(r: &StringReader, cursor: usize) -> StringReader {
    let mut c = r.clone();
    c.cursor = cursor;
    c
}

/// vanilla `ItemPredicateArgument.parse` (`Grammar.parseForCommands`)
pub fn read_item_predicate(r: &mut StringReader) -> CResult<ItemPredicateArg> {
    let start = r.cursor;
    let mut p = P { r, errs: Errors { cursor: -1, list: Vec::new() } };
    match p.top() {
        Some(tests) => Ok(ItemPredicateArg { tests }),
        None => {
            let err = p.errs.list.into_iter().next();
            r.cursor = start;
            Err(err.unwrap_or_else(|| CmdError::tr("argument.id.invalid", vec![]).with_context(r)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_stack_and_predicate() {
        crate::item::resources::install_vanilla_for_tests();
        let mut r = StringReader::new("minecraft:diamond_sword[damage=5,!enchantable] 1");
        let a = read_item_stack(&mut r).unwrap();
        assert_eq!(r.cursor, 46);
        let s = create_stack(&a, 1).unwrap();
        assert_eq!(s.get_count(), 1);
        let mut r = StringReader::new("nosuch");
        let e = read_item_stack(&mut r).unwrap_err();
        assert_eq!(e.cursor, 0);
        let mut r = StringReader::new("stone 5");
        let p = read_item_predicate(&mut r).unwrap();
        assert_eq!(r.cursor, 5);
        assert!(p.test(&ItemStack::new(item_id("minecraft:stone").unwrap(), 3)));
        let mut r = StringReader::new("*[count={min:2}]");
        let p = read_item_predicate(&mut r).unwrap();
        assert!(p.test(&ItemStack::new(1, 3)) && !p.test(&ItemStack::new(1, 1)));
        // unknown item: error cursor after the id (vanilla createWithContext on the reader)
        let mut r = StringReader::new("nosuch");
        let e = read_item_predicate(&mut r).unwrap_err();
        assert_eq!(e.cursor, 6, "{}", e.plain());
        let mut r = StringReader::new("stone[damage=]");
        assert!(read_item_predicate(&mut r).is_err());
    }
}
