//! NBT paths (vanilla `NbtPathArgument.NbtPath` and its nodes): `foo.bar[0]`, `[]`, `[{k:v}]`,
//! `foo{k:v}`, `{k:v}`, quoted keys. `get`/`set`/`insert`/`remove`/`count_matching` and the
//! `getOrCreate` parent creation follow the vanilla node rules.
//!
//! Lists are handled in their unwrapped (heterogeneous) form and written back with
//! `List::from_tags`, which re-wraps mixed element types like vanilla's serializer.
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, List, Tag};
use mc_protocol::Component;

use super::reader::{CResult, CmdError, StringReader};

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    CompoundChild(String),
    Indexed(i32),
    MatchElement(Compound),
    AllElements,
    MatchObject(String, Compound),
    MatchRootObject(Compound),
}

/// A parsed path (vanilla `NbtPath`): the original text and its nodes with their end offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct NbtPath {
    pub original: String,
    nodes: Vec<(Node, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Key(usize), // index into a key table (see `Loc`)
    Index(usize),
}

/// A location: steps from the root (keys stored separately to keep `Step` `Copy`).
#[derive(Clone, Debug, Default)]
struct Loc {
    steps: Vec<Step>,
    keys: Vec<String>,
}

impl Loc {
    fn child_key(&self, k: &str) -> Loc {
        let mut l = self.clone();
        l.keys.push(k.to_owned());
        l.steps.push(Step::Key(l.keys.len() - 1));
        l
    }
    fn child_index(&self, i: usize) -> Loc {
        let mut l = self.clone();
        l.steps.push(Step::Index(i));
        l
    }
}

fn is_allowed_unquoted(c: char) -> bool {
    !matches!(c, ' ' | '"' | '\'' | '[' | ']' | '.' | '{' | '}')
}

fn invalid_node(r: &StringReader) -> CmdError {
    CmdError::tr("arguments.nbtpath.node.invalid", vec![]).with_context(r)
}

pub fn too_deep() -> CmdError {
    CmdError::tr("arguments.nbtpath.too_deep", vec![])
}

fn expected_list(t: &Tag) -> CmdError {
    CmdError::tr("commands.data.modify.expected_list", vec![Component::text(mc_nbt::to_snbt(t))])
}

fn invalid_index(i: i32) -> CmdError {
    CmdError::tr("commands.data.modify.invalid_index", vec![Component::text(i.to_string())])
}

/// Elements of a collection tag (lists unwrapped, arrays as numeric tags).
fn elements(t: &Tag) -> Option<Vec<Tag>> {
    Some(match t {
        Tag::List(l) => l.iter().map(crate::item::unwrap_list_element).collect(),
        Tag::ByteArray(a) => a.iter().map(|v| Tag::Byte(*v)).collect(),
        Tag::IntArray(a) => a.iter().map(|v| Tag::Int(*v)).collect(),
        Tag::LongArray(a) => a.iter().map(|v| Tag::Long(*v)).collect(),
        _ => return None,
    })
}

fn is_collection(t: &Tag) -> bool {
    matches!(t, Tag::List(_) | Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_))
}

/// Write `v` back into collection `t` (arrays keep their type; non-numeric values are refused
/// by `CollectionTag.setTag/addTag`, checked by the caller via [`accepts`]).
fn store(t: &mut Tag, v: Vec<Tag>) {
    match t {
        Tag::List(l) => *l = List::from_tags(v),
        Tag::ByteArray(a) => *a = v.iter().map(|x| x.as_i64().unwrap_or(0) as i8).collect(),
        Tag::IntArray(a) => *a = v.iter().map(|x| x.as_i64().unwrap_or(0) as i32).collect(),
        Tag::LongArray(a) => *a = v.iter().map(|x| x.as_i64().unwrap_or(0)).collect(),
        _ => {}
    }
}

/// vanilla `CollectionTag.addTag/setTag` acceptance: lists take anything, arrays numbers.
fn accepts(t: &Tag, v: &Tag) -> bool {
    match t {
        Tag::List(_) => true,
        Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_) => {
            matches!(v, Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_))
        }
        _ => false,
    }
}

fn matches_pattern(p: &Compound, t: &Tag) -> bool {
    crate::predicate::compare_nbt(Some(&Tag::Compound(p.clone())), Some(t), true)
}

/// Navigate to `loc` (read-only).
fn at<'t>(root: &'t Tag, loc: &Loc) -> Option<std::borrow::Cow<'t, Tag>> {
    let mut cur: std::borrow::Cow<'t, Tag> = std::borrow::Cow::Borrowed(root);
    for s in &loc.steps {
        cur = match (s, cur) {
            (Step::Key(k), std::borrow::Cow::Borrowed(Tag::Compound(c))) => std::borrow::Cow::Borrowed(c.get(&loc.keys[*k])?),
            (Step::Key(k), std::borrow::Cow::Owned(Tag::Compound(mut c))) => std::borrow::Cow::Owned(c.shift_remove(&loc.keys[*k])?),
            (Step::Index(i), c) => std::borrow::Cow::Owned(elements(&c)?.into_iter().nth(*i)?),
            _ => return None,
        };
    }
    Some(cur)
}

/// Run `f` on the tag at `loc`, mutably (lists are rebuilt after the change).
fn with_mut<R>(root: &mut Tag, steps: &[Step], keys: &[String], f: &mut dyn FnMut(&mut Tag) -> R) -> Option<R> {
    let Some((first, rest)) = steps.split_first() else { return Some(f(root)) };
    match first {
        Step::Key(k) => match root {
            Tag::Compound(c) => with_mut(c.get_mut(&keys[*k])?, rest, keys, f),
            _ => None,
        },
        Step::Index(i) => {
            let mut v = elements(root)?;
            let e = v.get_mut(*i)?;
            let r = with_mut(e, rest, keys, f);
            store(root, v);
            r
        }
    }
}

fn modify<R>(root: &mut Tag, loc: &Loc, f: &mut dyn FnMut(&mut Tag) -> R) -> Option<R> {
    with_mut(root, &loc.steps, &loc.keys, f)
}

impl Node {
    fn get(&self, root: &Tag, parent: &Loc, out: &mut Vec<Loc>) {
        let Some(p) = at(root, parent) else { return };
        match self {
            Node::CompoundChild(name) => {
                if let Tag::Compound(c) = &*p
                    && c.contains_key(name)
                {
                    out.push(parent.child_key(name));
                }
            }
            Node::Indexed(i) => {
                if let Some(el) = elements(&p) {
                    let n = el.len() as i64;
                    let idx = if *i < 0 { n + *i as i64 } else { *i as i64 };
                    if 0 <= idx && idx < n {
                        out.push(parent.child_index(idx as usize));
                    }
                }
            }
            Node::MatchElement(pat) => {
                if let Tag::List(_) = &*p {
                    for (i, e) in elements(&p).unwrap_or_default().iter().enumerate() {
                        if matches_pattern(pat, e) {
                            out.push(parent.child_index(i));
                        }
                    }
                }
            }
            Node::AllElements => {
                if let Some(el) = elements(&p) {
                    for i in 0..el.len() {
                        out.push(parent.child_index(i));
                    }
                }
            }
            Node::MatchObject(name, pat) => {
                if let Tag::Compound(c) = &*p
                    && let Some(v) = c.get(name)
                    && matches_pattern(pat, v)
                {
                    out.push(parent.child_key(name));
                }
            }
            Node::MatchRootObject(pat) => {
                if matches!(&*p, Tag::Compound(_)) && matches_pattern(pat, &p) {
                    out.push(parent.clone());
                }
            }
        }
    }

    /// vanilla getOrCreateTag
    fn get_or_create(&self, root: &mut Tag, parent: &Loc, child: &dyn Fn() -> Tag, out: &mut Vec<Loc>) {
        match self {
            Node::CompoundChild(name) => {
                let created = modify(root, parent, &mut |t| match t {
                    Tag::Compound(c) => {
                        if !c.contains_key(name) {
                            c.insert(name.clone(), child());
                        }
                        true
                    }
                    _ => false,
                });
                if created == Some(true) {
                    out.push(parent.child_key(name));
                }
            }
            Node::Indexed(_) | Node::MatchRootObject(_) => self.get(root, parent, out),
            Node::MatchElement(pat) => {
                let mut found = Vec::new();
                self.get(root, parent, &mut found);
                if !found.is_empty() {
                    out.extend(found);
                    return;
                }
                let idx = modify(root, parent, &mut |t| match t {
                    Tag::List(_) => {
                        let mut v = elements(t).unwrap_or_default();
                        v.push(Tag::Compound(pat.clone()));
                        let n = v.len() - 1;
                        store(t, v);
                        Some(n)
                    }
                    _ => None,
                });
                if let Some(Some(i)) = idx {
                    out.push(parent.child_index(i));
                }
            }
            Node::AllElements => {
                let r = modify(root, parent, &mut |t| {
                    if !is_collection(t) {
                        return None;
                    }
                    let mut v = elements(t).unwrap_or_default();
                    if v.is_empty() {
                        let c = child();
                        if !accepts(t, &c) {
                            return Some(0);
                        }
                        v.push(c);
                        store(t, v);
                        return Some(1);
                    }
                    Some(v.len())
                });
                if let Some(Some(n)) = r {
                    for i in 0..n {
                        out.push(parent.child_index(i));
                    }
                }
            }
            Node::MatchObject(name, pat) => {
                let r = modify(root, parent, &mut |t| match t {
                    Tag::Compound(c) => match c.get(name) {
                        None => {
                            c.insert(name.clone(), Tag::Compound(pat.clone()));
                            true
                        }
                        Some(v) => matches_pattern(pat, v),
                    },
                    _ => false,
                });
                if r == Some(true) {
                    out.push(parent.child_key(name));
                }
            }
        }
    }

    fn preferred_parent(&self) -> Tag {
        match self {
            Node::CompoundChild(_) | Node::MatchObject(..) | Node::MatchRootObject(_) => Tag::Compound(Compound::new()),
            _ => Tag::List(List::Empty),
        }
    }

    /// vanilla setTag; returns the changed count
    fn set_tag(&self, root: &mut Tag, parent: &Loc, value: &dyn Fn() -> Tag) -> i32 {
        modify(root, parent, &mut |t| -> i32 {
            match self {
                Node::CompoundChild(name) => match t {
                    Tag::Compound(c) => {
                        let v = value();
                        let prev = c.insert(name.clone(), v.clone());
                        (prev.as_ref() != Some(&v)) as i32
                    }
                    _ => 0,
                },
                Node::Indexed(i) => {
                    let Some(mut el) = elements(t) else { return 0 };
                    let n = el.len() as i64;
                    let idx = if *i < 0 { n + *i as i64 } else { *i as i64 };
                    if !(0 <= idx && idx < n) {
                        return 0;
                    }
                    let v = value();
                    if v == el[idx as usize] || !accepts(t, &v) {
                        return 0;
                    }
                    el[idx as usize] = v;
                    store(t, el);
                    1
                }
                Node::MatchElement(pat) => {
                    if !matches!(t, Tag::List(_)) {
                        return 0;
                    }
                    let mut el = elements(t).unwrap_or_default();
                    let mut changed = 0;
                    if el.is_empty() {
                        el.push(value());
                        changed = 1;
                    } else {
                        for e in el.iter_mut() {
                            if matches_pattern(pat, e) {
                                let v = value();
                                if v != *e {
                                    *e = v;
                                    changed += 1;
                                }
                            }
                        }
                    }
                    store(t, el);
                    changed
                }
                Node::AllElements => {
                    let Some(el) = elements(t) else { return 0 };
                    let size = el.len();
                    if size == 0 {
                        let v = value();
                        if accepts(t, &v) {
                            store(t, vec![v]);
                        }
                        return 1;
                    }
                    let v = value();
                    let changed = size - el.iter().filter(|e| **e == v).count();
                    if changed == 0 || !accepts(t, &v) {
                        return 0;
                    }
                    let mut nv = vec![v];
                    for _ in 1..size {
                        nv.push(value());
                    }
                    store(t, nv);
                    changed as i32
                }
                Node::MatchObject(name, pat) => match t {
                    Tag::Compound(c) => {
                        let cur = c.get(name).cloned();
                        if !cur.as_ref().is_some_and(|x| matches_pattern(pat, x)) {
                            return 0;
                        }
                        let v = value();
                        if Some(&v) == cur.as_ref() {
                            return 0;
                        }
                        c.insert(name.clone(), v);
                        1
                    }
                    _ => 0,
                },
                Node::MatchRootObject(_) => 0,
            }
        })
        .unwrap_or(0)
    }

    fn remove_tag(&self, root: &mut Tag, parent: &Loc) -> i32 {
        modify(root, parent, &mut |t| -> i32 {
            match self {
                Node::CompoundChild(name) => match t {
                    Tag::Compound(c) => c.shift_remove(name).is_some() as i32,
                    _ => 0,
                },
                Node::Indexed(i) => {
                    let Some(mut el) = elements(t) else { return 0 };
                    let n = el.len() as i64;
                    let idx = if *i < 0 { n + *i as i64 } else { *i as i64 };
                    if !(0 <= idx && idx < n) {
                        return 0;
                    }
                    el.remove(idx as usize);
                    store(t, el);
                    1
                }
                Node::MatchElement(pat) => {
                    if !matches!(t, Tag::List(_)) {
                        return 0;
                    }
                    let el = elements(t).unwrap_or_default();
                    let before = el.len();
                    let kept: Vec<Tag> = el.into_iter().filter(|e| !matches_pattern(pat, e)).collect();
                    let n = (before - kept.len()) as i32;
                    store(t, kept);
                    n
                }
                Node::AllElements => {
                    let n = elements(t).map(|e| e.len()).unwrap_or(0);
                    if n > 0 {
                        store(t, Vec::new());
                    }
                    n as i32
                }
                Node::MatchObject(name, pat) => match t {
                    Tag::Compound(c) if c.get(name).is_some_and(|v| matches_pattern(pat, v)) => {
                        c.shift_remove(name);
                        1
                    }
                    _ => 0,
                },
                Node::MatchRootObject(_) => 0,
            }
        })
        .unwrap_or(0)
    }
}

/// vanilla `isTooDeep(tag, depth)`
pub fn is_too_deep(t: &Tag, depth: usize) -> bool {
    if depth >= 512 {
        return true;
    }
    match t {
        Tag::Compound(c) => c.values().any(|v| is_too_deep(v, depth + 1)),
        Tag::List(l) => l.iter().any(|v| is_too_deep(&v, depth + 1)),
        _ => false,
    }
}

impl NbtPath {
    /// Parse a complete path string (vanilla `NbtPath.of` / `CODEC`).
    pub fn parse(s: &str) -> CResult<NbtPath> {
        let mut r = StringReader::new(s);
        let p = NbtPath::read(&mut r)?;
        if r.can_read() {
            return Err(invalid_node(&r));
        }
        Ok(p)
    }

    /// vanilla `NbtPathArgument.parse(reader)`
    pub fn read(r: &mut StringReader) -> CResult<NbtPath> {
        let start = r.cursor;
        let mut nodes = Vec::new();
        let mut first = true;
        while r.can_read() && r.peek() != ' ' {
            let node = Self::read_node(r, first)?;
            nodes.push((node, r.cursor - start));
            first = false;
            if r.can_read() {
                let next = r.peek();
                if next != ' ' && next != '[' && next != '{' {
                    r.expect('.')?;
                }
            }
        }
        Ok(NbtPath { original: r.slice(start, r.cursor), nodes })
    }

    fn read_node(r: &mut StringReader, first: bool) -> CResult<Node> {
        match r.peek() {
            '"' | '\'' => {
                let name = r.read_string()?;
                Self::object_node(r, name)
            }
            '[' => {
                r.skip();
                if !r.can_read() {
                    // vanilla `reader.peek()` past the end: StringIndexOutOfBoundsException,
                    // reported by Brigadier as `command.exception`
                    let n = r.total_len();
                    return Err(CmdError::tr(
                        "command.exception",
                        vec![Component::text(format!("Index {n} out of bounds for length {n}"))],
                    )
                    .with_context(r));
                }
                let next = r.peek();
                if next == '{' {
                    let pat = super::args::read_compound_arg(r)?;
                    r.expect(']')?;
                    return Ok(Node::MatchElement(pat));
                }
                if next == ']' {
                    r.skip();
                    return Ok(Node::AllElements);
                }
                let i = r.read_int()?;
                r.expect(']')?;
                Ok(Node::Indexed(i))
            }
            '{' => {
                if !first {
                    return Err(invalid_node(r));
                }
                Ok(Node::MatchRootObject(super::args::read_compound_arg(r)?))
            }
            _ => {
                let start = r.cursor;
                while r.can_read() && is_allowed_unquoted(r.peek()) {
                    r.skip();
                }
                if r.cursor == start {
                    return Err(invalid_node(r));
                }
                let name = r.slice(start, r.cursor);
                Self::object_node(r, name)
            }
        }
    }

    fn object_node(r: &mut StringReader, name: String) -> CResult<Node> {
        if name.is_empty() {
            return Err(invalid_node(r));
        }
        if r.can_read() && r.peek() == '{' {
            let pat = super::args::read_compound_arg(r)?;
            return Ok(Node::MatchObject(name, pat));
        }
        Ok(Node::CompoundChild(name))
    }

    pub fn as_string(&self) -> &str {
        &self.original
    }

    fn resolve(&self, root: &Tag) -> Result<Vec<Loc>, usize> {
        let mut cur = vec![Loc::default()];
        for (i, (n, _)) in self.nodes.iter().enumerate() {
            let mut next = Vec::new();
            for l in &cur {
                n.get(root, l, &mut next);
            }
            if next.is_empty() {
                return Err(i);
            }
            cur = next;
        }
        Ok(cur)
    }

    /// vanilla `get(tag)`: matching tags, error when nothing matches
    pub fn get(&self, root: &Tag) -> CResult<Vec<Tag>> {
        match self.resolve(root) {
            Ok(locs) => Ok(locs.iter().filter_map(|l| at(root, l).map(|c| c.into_owned())).collect()),
            Err(i) => Err(self.not_found_at(i)),
        }
    }

    fn not_found_at(&self, i: usize) -> CmdError {
        // vanilla reports the original text up to (and including) the failing node
        let end = self.nodes[i].1;
        let prefix: String = self.original.chars().take(end).collect();
        CmdError::tr("arguments.nbtpath.nothing_found", vec![Component::text(prefix)])
    }

    /// vanilla `countMatching`
    pub fn count_matching(&self, root: &Tag) -> i32 {
        self.resolve(root).map(|l| l.len() as i32).unwrap_or(0)
    }

    fn get_or_create_parents(&self, root: &mut Tag) -> CResult<Vec<Loc>> {
        let mut cur = vec![Loc::default()];
        for i in 0..self.nodes.len().saturating_sub(1) {
            let node = &self.nodes[i].0;
            let next_node = &self.nodes[i + 1].0;
            let mut next = Vec::new();
            for l in &cur {
                node.get_or_create(root, l, &|| next_node.preferred_parent(), &mut next);
            }
            if next.is_empty() {
                return Err(self.not_found_at(i));
            }
            cur = next;
        }
        Ok(cur)
    }

    fn get_or_create(&self, root: &mut Tag, child: &dyn Fn() -> Tag) -> CResult<Vec<Loc>> {
        let parents = self.get_or_create_parents(root)?;
        let last = &self.nodes[self.nodes.len() - 1].0;
        let mut out = Vec::new();
        for p in &parents {
            last.get_or_create(root, p, child, &mut out);
        }
        Ok(out)
    }

    /// vanilla `set(tag, toAdd)`: changed count
    pub fn set(&self, root: &mut Tag, value: Tag) -> CResult<i32> {
        if is_too_deep(&value, self.nodes.len()) {
            return Err(too_deep());
        }
        if self.nodes.is_empty() {
            return Ok(0);
        }
        let parents = self.get_or_create_parents(root)?;
        let last = &self.nodes[self.nodes.len() - 1].0;
        let mut total = 0;
        for p in &parents {
            total += last.set_tag(root, p, &|| value.clone());
        }
        Ok(total)
    }

    /// vanilla `insert(index, target, toInsert)` (into lists at the path; created as needed)
    pub fn insert(&self, index: i32, root: &mut Tag, values: &[Tag]) -> CResult<i32> {
        for v in values {
            if is_too_deep(v, self.nodes.len()) {
                return Err(too_deep());
            }
        }
        let targets = self.get_or_create(root, &|| Tag::List(List::Empty))?;
        let mut modified = 0;
        for l in &targets {
            let t = at(root, l).map(|c| c.into_owned());
            let Some(t) = t else { continue };
            if !is_collection(&t) {
                return Err(expected_list(&t));
            }
            let mut err = None;
            let changed = modify(root, l, &mut |tag| {
                let mut el = elements(tag).unwrap_or_default();
                let mut actual = if index < 0 { el.len() as i64 + index as i64 + 1 } else { index as i64 };
                let mut any = false;
                for v in values {
                    if actual < 0 || actual > el.len() as i64 {
                        err = Some(invalid_index(actual as i32));
                        return false;
                    }
                    if accepts(tag, v) {
                        el.insert(actual as usize, v.clone());
                        actual += 1;
                        any = true;
                    }
                }
                store(tag, el);
                any
            });
            if let Some(e) = err {
                return Err(e);
            }
            if changed == Some(true) {
                modified += 1;
            }
        }
        Ok(modified)
    }

    /// vanilla `remove(tag)`
    pub fn remove(&self, root: &mut Tag) -> i32 {
        if self.nodes.is_empty() {
            return 0;
        }
        let mut cur = vec![Loc::default()];
        for (n, _) in &self.nodes[..self.nodes.len() - 1] {
            let mut next = Vec::new();
            for l in &cur {
                n.get(root, l, &mut next);
            }
            cur = next;
        }
        let last = &self.nodes[self.nodes.len() - 1].0;
        cur.iter().map(|l| last.remove_tag(root, l)).sum()
    }

    /// `copy_custom_data` APPEND: add copies of `sources` to every list at the path.
    pub fn append_all(&self, root: &mut Tag, sources: &[Tag]) -> CResult<()> {
        let targets = self.get_or_create(root, &|| Tag::List(List::Empty))?;
        for l in &targets {
            modify(root, l, &mut |t| {
                if let Tag::List(_) = t {
                    let mut el = elements(t).unwrap_or_default();
                    el.extend(sources.iter().cloned());
                    store(t, el);
                }
            });
        }
        Ok(())
    }

    /// `copy_custom_data` MERGE: merge compound sources into every compound at the path.
    pub fn merge_all(&self, root: &mut Tag, sources: &[Tag]) -> CResult<()> {
        let targets = self.get_or_create(root, &|| Tag::Compound(Compound::new()))?;
        for l in &targets {
            modify(root, l, &mut |t| {
                if let Tag::Compound(c) = t {
                    for s in sources {
                        if let Tag::Compound(sc) = s {
                            crate::loot::function::merge_compound(c, sc);
                        }
                    }
                }
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(s: &str) -> Tag {
        mc_nbt::parse_snbt(s).unwrap()
    }

    #[test]
    fn get_paths() {
        let t = tag("{a:{b:[1,2,3]},c:[{id:x,n:1},{id:y,n:2}],\"q k\":5}");
        assert_eq!(NbtPath::parse("a.b[1]").unwrap().get(&t).unwrap(), vec![Tag::Int(2)]);
        assert_eq!(NbtPath::parse("a.b[-1]").unwrap().get(&t).unwrap(), vec![Tag::Int(3)]);
        assert_eq!(NbtPath::parse("a.b[]").unwrap().get(&t).unwrap().len(), 3);
        assert_eq!(NbtPath::parse("c[{id:y}].n").unwrap().get(&t).unwrap(), vec![Tag::Int(2)]);
        assert_eq!(NbtPath::parse("\"q k\"").unwrap().get(&t).unwrap(), vec![Tag::Int(5)]);
        assert_eq!(NbtPath::parse("{a:{}}.c[0].id").unwrap().get(&t).unwrap(), vec![Tag::String("x".into())]);
        let e = NbtPath::parse("a.z.w").unwrap().get(&t).unwrap_err();
        match &e.message.content {
            mc_protocol::text::Content::Translatable { key, with, .. } => {
                assert_eq!(key, "arguments.nbtpath.nothing_found");
                assert_eq!(with[0].to_plain(), "a.z");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn set_creates_parents() {
        let mut t = Tag::Compound(Compound::new());
        assert_eq!(NbtPath::parse("x.y.z").unwrap().set(&mut t, Tag::Int(7)).unwrap(), 1);
        assert_eq!(NbtPath::parse("x.y.z").unwrap().get(&t).unwrap(), vec![Tag::Int(7)]);
        assert_eq!(NbtPath::parse("x.y.z").unwrap().set(&mut t, Tag::Int(7)).unwrap(), 0);
        let mut l = tag("{l:[1,2,3]}");
        assert_eq!(NbtPath::parse("l[]").unwrap().set(&mut l, Tag::Int(9)).unwrap(), 3);
        assert_eq!(l, tag("{l:[9,9,9]}"));
        assert_eq!(NbtPath::parse("l").unwrap().insert(1, &mut l, &[Tag::Int(4)]).unwrap(), 1);
        assert_eq!(l, tag("{l:[9,4,9,9]}"));
        assert_eq!(NbtPath::parse("l[0]").unwrap().remove(&mut l), 1);
        assert_eq!(l, tag("{l:[4,9,9]}"));
        // heterogeneous list after insert
        NbtPath::parse("l").unwrap().insert(-1, &mut l, &[Tag::String("s".into())]).unwrap();
        assert_eq!(NbtPath::parse("l[3]").unwrap().get(&l).unwrap(), vec![Tag::String("s".into())]);
    }
}
