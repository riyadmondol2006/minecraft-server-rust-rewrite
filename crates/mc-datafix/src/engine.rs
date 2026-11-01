//! Type-driven traversal equivalent to DataFixerUpper's `readAndWrite` + `everywhere` rules.
//!
//! Semantics reproduced (DFU 10.0.21 as bundled with 26.3):
//! - The record is decoded once with the schema of its version: namespaced ids are normalised
//!   (`NamespacedSchema.ensureNamespaced`) and read hooks run (`V705.ADD_NAMES`,
//!   `V3818_5.UNPACK_PLAIN_ID`, `V1451_6` objectives).
//! - `DSL.optional(field)` falls back to "absent" when the field does not decode (unknown entity
//!   id anywhere in a list, missing tagged-choice key, wrong primitive type): such a field is left
//!   verbatim and no fix sees inside it.
//! - Fixes run in registration order; each rule is applied wherever its target type occurs. For
//!   recursive types (`registerType(true, ..)`) DFU folds the recursive family, so nested
//!   occurrences are fixed before the enclosing one (bottom-up); other types are top-down.
//! - The record is encoded with the target schema's write hooks.

use crate::ident::namespace_in_place;
use crate::schema::{Schema, schema_at, schema_before};
use crate::types::{ChoiceMap, HookKind, T, TypeRef};
use crate::value::{Map, Value};
use crate::{Error, UpgradeContext};
use std::sync::Arc;

pub type NodeFn = dyn Fn(&mut Value, &mut Cx) -> Result<(), Error> + Send + Sync;

/// What a rule matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Every value of this type.
    Type(TypeRef),
    /// Values of an entity / block-entity type whose (namespaced) id is the given one
    /// (vanilla `NamedEntityFix`'s `namedChoice`).
    Named(TypeRef, &'static str),
}

impl Target {
    pub fn ty(self) -> TypeRef {
        match self {
            Target::Type(t) | Target::Named(t, _) => t,
        }
    }
}

pub struct Rule {
    pub target: Target,
    pub f: Box<NodeFn>,
    /// Identity function (type-only changes such as `AddNewChoices`): never walked, but counts
    /// for DFU's "is the whole rule a no-op" check.
    pub identity: bool,
}

pub struct Fix {
    /// version * 10 + subversion of the fix's output schema.
    pub key: u32,
    pub name: &'static str,
    /// vanilla `DataFix.changesType`: when false the fix's input schema is its own schema,
    /// otherwise the parent schema.
    pub changes_type: bool,
    pub rules: Vec<Rule>,
}

impl Fix {
    pub fn input_schema(&self) -> Arc<Schema> {
        if self.changes_type { schema_before(self.key) } else { schema_at(self.key) }
    }
}

/// Per-fix execution context handed to node functions.
pub struct Cx<'a> {
    pub input: &'a Schema,
    pub output: Arc<Schema>,
    pub ctx: &'a UpgradeContext,
    pub fix: &'static str,
}

impl Cx<'_> {
    /// `readTyped` of `v` as `t` with the fix's output schema (after a `writeAndRead`).
    pub fn reread(&self, v: &mut Value, t: TypeRef) {
        read(v, &T::Ref(t), &self.output);
    }
    /// `readTyped` of `v` as template `t` with the input schema.
    pub fn read_input_as(&self, v: &mut Value, t: &T) {
        read(v, t, self.input);
    }
    /// `readTyped` of `v` as template `t` with the output schema.
    pub fn read_as(&self, v: &mut Value, t: &T) {
        read(v, t, &self.output);
    }
    /// `readTyped` with the input schema.
    pub fn reread_input(&self, v: &mut Value, t: TypeRef) {
        read(v, &T::Ref(t), self.input);
    }
    /// Apply `f` to every value of type `t` inside `v` (which has type `root`) using the input
    /// schema (bottom-up for recursive types), e.g. for fixes that rewrite nested stacks.
    pub fn everywhere_in(
        &mut self,
        v: &mut Value,
        root: TypeRef,
        t: TypeRef,
        f: &dyn Fn(&mut Value, &mut Cx) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let schema = self.input;
        walk_fn(v, &T::Ref(root), schema, Target::Type(t), f, self)
    }
}

// ------------------------------------------------------------------------ decodability

fn always_decodes(t: &T) -> bool {
    match t {
        T::Remainder | T::Opt(..) => true,
        T::And(p) => p.iter().all(always_decodes),
        T::Hook(inner, _) => always_decodes(inner),
        _ => false,
    }
}

/// The tagged-choice key of a value (namespaced like `namespacedString`).
pub fn choice_key(v: &Value) -> Option<String> {
    let mut k = v.get("id")?.as_str()?.to_owned();
    namespace_in_place(&mut k);
    Some(k)
}

/// Whether `v` decodes as `t` (DFU `codec().decode` succeeds without error).
pub fn decodes(v: &Value, t: &T, s: &Schema) -> bool {
    match t {
        T::Remainder | T::Opt(..) => true,
        T::NsString | T::Str => v.is_string(),
        T::Int => v.is_number(),
        T::Ref(x) => decodes(v, s.template(*x), s),
        T::Field(n, inner) => v.get(n).is_some_and(|c| decodes(c, inner, s)),
        T::And(parts) => parts.iter().all(|p| decodes(v, p, s)),
        T::List(inner) => match v {
            Value::List(l) => l.iter().all(|e| decodes(e, inner, s)),
            Value::ByteArray(_) | Value::IntArray(_) | Value::LongArray(_) => {
                v.stream().unwrap_or_default().iter().all(|e| decodes(e, inner, s))
            }
            _ => false,
        },
        T::CompoundList(k, vt) => match v {
            Value::Compound(m) => m.iter().all(|(key, val)| decodes(&Value::str(key.clone()), k, s) && decodes(val, vt, s)),
            _ => false,
        },
        T::Or(a, b) => decodes(v, a, s) || decodes(v, b, s),
        T::Choice(m) => match choice_key(v) {
            Some(k) => s.choice(*m, &k).is_some_and(|et| decodes(v, et, s)),
            None => false,
        },
        T::StrChoice(key, map) => match v.get(key).and_then(Value::as_str) {
            Some(k) => map.iter().find(|(n, _)| *n == k).is_some_and(|(_, et)| decodes(v, et, s)),
            None => false,
        },
        T::Hook(inner, h) => {
            if always_decodes(inner) {
                true
            } else {
                let mut c = v.clone();
                read_hook(*h, &mut c);
                decodes(&c, inner, s)
            }
        }
    }
}

// ------------------------------------------------------------------------ read / write passes

/// Decode normalisation of `v` as `t` (namespacing, read hooks), in place.
pub fn read(v: &mut Value, t: &T, s: &Schema) {
    match t {
        T::Remainder | T::Str | T::Int => {}
        T::NsString => {
            if let Value::String(x) = v {
                namespace_in_place(x);
            }
        }
        T::Ref(x) => {
            read(v, s.template(*x), s);
            // DFU keeps a stale remainder copy of typed fields, which EquipmentFormatFix exposes
            if *x == TypeRef::Entity {
                crate::fixes::v1_21_5::snapshot_stale(v, s.key);
            }
        }
        T::Field(n, inner) => {
            if let Some(c) = v.get_mut(n) {
                read(c, inner, s);
            }
        }
        T::Opt(n, inner) => {
            if let Some(c) = v.get_mut(n)
                && decodes(c, inner, s)
            {
                read(c, inner, s);
            }
        }
        T::And(parts) => {
            for p in parts {
                read(v, p, s);
            }
        }
        T::List(inner) => v.for_each_element_mut(|e| read(e, inner, s)),
        T::CompoundList(k, vt) => {
            if let Value::Compound(m) = v {
                let old = std::mem::take(m);
                for (key, mut val) in old {
                    let mut kv = Value::String(key);
                    read(&mut kv, k, s);
                    read(&mut val, vt, s);
                    if let Value::String(key) = kv {
                        m.insert(key, val);
                    }
                }
            }
        }
        T::Or(a, b) => {
            if decodes(v, a, s) {
                read(v, a, s)
            } else {
                read(v, b, s)
            }
        }
        T::Choice(m) => {
            if let Some(k) = choice_key(v) {
                v.set("id", Value::String(k.clone()));
                if let Some(et) = s.choice(*m, &k) {
                    read(v, et, s);
                }
            }
        }
        T::StrChoice(key, map) => {
            if let Some(k) = v.get(key).and_then(Value::as_str).map(str::to_owned)
                && let Some((_, et)) = map.iter().find(|(n, _)| *n == k)
            {
                read(v, et, s);
            }
        }
        T::Hook(inner, h) => {
            read_hook(*h, v);
            read(v, inner, s);
        }
    }
}

/// Encode pass: write hooks of `t`.
pub fn write(v: &mut Value, t: &T, s: &Schema) {
    match t {
        T::Remainder | T::Str | T::Int | T::NsString => {}
        T::Ref(x) => {
            if s.reaches(*x, TypeRef::Objective) {
                write(v, s.template(*x), s)
            }
        }
        T::Field(n, inner) | T::Opt(n, inner) => {
            if let Some(c) = v.get_mut(n)
                && decodes(c, inner, s)
            {
                write(c, inner, s);
            }
        }
        T::And(parts) => parts.iter().for_each(|p| write(v, p, s)),
        T::List(inner) => v.for_each_element_mut(|e| write(e, inner, s)),
        T::CompoundList(_, vt) => {
            if let Value::Compound(m) = v {
                m.values_mut().for_each(|e| write(e, vt, s));
            }
        }
        T::Or(a, b) => {
            if decodes(v, a, s) {
                write(v, a, s)
            } else {
                write(v, b, s)
            }
        }
        T::Choice(m) => {
            if let Some(k) = choice_key(v)
                && let Some(et) = s.choice(*m, &k)
            {
                write(v, et, s);
            }
        }
        T::StrChoice(key, map) => {
            if let Some(k) = v.get(key).and_then(Value::as_str).map(str::to_owned)
                && let Some((_, et)) = map.iter().find(|(n, _)| *n == k)
            {
                write(v, et, s);
            }
        }
        T::Hook(inner, h) => {
            write(v, inner, s);
            if *h == HookKind::Objective {
                crate::hooks::repack_objective(v);
            }
        }
    }
}

fn read_hook(h: HookKind, v: &mut Value) {
    match h {
        HookKind::AddNames => crate::hooks::add_names(v),
        HookKind::UnpackPlainId => crate::hooks::unpack_plain_id(v),
        HookKind::Objective => crate::hooks::unpack_objective(v),
    }
}

// ------------------------------------------------------------------------ rule application

fn matches(target: Target, v: &Value) -> bool {
    match target {
        Target::Type(_) => true,
        Target::Named(_, id) => choice_key(v).is_some_and(|k| k == id),
    }
}

/// Apply `f` at every occurrence of `target` inside `v` (decoded as `t`).
pub fn walk_fn(
    v: &mut Value,
    t: &T,
    s: &Schema,
    target: Target,
    f: &dyn Fn(&mut Value, &mut Cx) -> Result<(), Error>,
    cx: &mut Cx,
) -> Result<(), Error> {
    let tt = target.ty();
    match t {
        T::Remainder | T::NsString | T::Str | T::Int => Ok(()),
        T::Ref(x) => {
            let x = *x;
            if !s.reaches(x, tt) {
                return Ok(());
            }
            if s.is_recursive(x) {
                walk_fn(v, s.template(x), s, target, f, cx)?;
                if x == tt && matches(target, v) {
                    f(v, cx)?;
                }
                Ok(())
            } else if x == tt {
                if matches(target, v) { f(v, cx) } else { Ok(()) }
            } else {
                walk_fn(v, s.template(x), s, target, f, cx)
            }
        }
        T::Field(n, inner) => match v.get_mut(n) {
            Some(c) => walk_fn(c, inner, s, target, f, cx),
            None => Ok(()),
        },
        T::Opt(n, inner) => match v.get_mut(n) {
            Some(c) if decodes(c, inner, s) => walk_fn(c, inner, s, target, f, cx),
            _ => Ok(()),
        },
        T::And(parts) => {
            for p in parts {
                walk_fn(v, p, s, target, f, cx)?;
            }
            Ok(())
        }
        T::List(inner) => {
            if let Value::List(l) = v {
                for e in l.iter_mut() {
                    walk_fn(e, inner, s, target, f, cx)?;
                }
            } else if v.is_collection() {
                let mut els = v.stream().unwrap_or_default();
                for e in els.iter_mut() {
                    walk_fn(e, inner, s, target, f, cx)?;
                }
                if els.iter().zip(v.stream().unwrap_or_default().iter()).any(|(a, b)| !a.same(b)) {
                    *v = Value::List(els);
                }
            }
            Ok(())
        }
        T::CompoundList(k, vt) => {
            if let Value::Compound(m) = v {
                let old = std::mem::take(m);
                let mut out = Map::new();
                let mut err = None;
                for (key, mut val) in old {
                    let mut kv = Value::String(key.clone());
                    if err.is_none()
                        && let Err(e) = walk_fn(&mut kv, k, s, target, f, cx).and_then(|_| walk_fn(&mut val, vt, s, target, f, cx))
                    {
                        err = Some(e);
                    }
                    let key = match kv {
                        Value::String(k2) => k2,
                        _ => key,
                    };
                    out.insert(key, val);
                }
                *m = out;
                if let Some(e) = err {
                    return Err(e);
                }
            }
            Ok(())
        }
        T::Or(a, b) => {
            if decodes(v, a, s) {
                walk_fn(v, a, s, target, f, cx)
            } else {
                walk_fn(v, b, s, target, f, cx)
            }
        }
        T::Choice(m) => match choice_key(v).and_then(|k| s.choice(*m, &k).cloned()) {
            Some(et) => walk_fn(v, &et, s, target, f, cx),
            None => Ok(()),
        },
        T::StrChoice(key, map) => {
            let k = v.get(key).and_then(Value::as_str).map(str::to_owned);
            match k.and_then(|k| map.iter().find(|(n, _)| *n == k).map(|(_, et)| et.clone())) {
                Some(et) => walk_fn(v, &et, s, target, f, cx),
                None => Ok(()),
            }
        }
        T::Hook(inner, _) => walk_fn(v, inner, s, target, f, cx),
    }
}

// ------------------------------------------------------------------------ driver

/// Run every fix with `from_key < key <= to_version*10+9` on `v` of type `root`.
pub fn run(
    fixes: &[Fix],
    root: TypeRef,
    v: &mut Value,
    from_version: i32,
    to_version: i32,
    ctx: &UpgradeContext,
) -> Result<bool, Error> {
    let from_key = (from_version as i64 * 10).max(0) as u32;
    let selected: Vec<&Fix> = fixes
        .iter()
        .filter(|f| f.key > from_key && (f.key / 10) as i64 <= to_version as i64)
        .collect();
    // DFU: if the composed rule is a no-op for this type, the record is returned untouched.
    let touches = selected.iter().any(|f| {
        let s = f.input_schema();
        f.rules.iter().any(|r| s.reaches(root, r.target.ty()))
    });
    if !touches {
        return Ok(false);
    }
    let start = schema_at(from_key);
    if !decodes(v, &T::Ref(root), &start) {
        return Err(Error::Decode(format!(
            "record does not decode as {} at schema {}",
            root.name(),
            start.key
        )));
    }
    read(v, &T::Ref(root), &start);
    for fix in selected {
        let input = fix.input_schema();
        let output = schema_at(fix.key);
        for rule in &fix.rules {
            if rule.identity || !input.reaches(root, rule.target.ty()) {
                continue;
            }
            let mut cx = Cx { input: &input, output: output.clone(), ctx, fix: fix.name };
            walk_fn(v, &T::Ref(root), &input, rule.target, &*rule.f, &mut cx)
                .map_err(|e| e.in_fix(fix.name, fix.key))?;
        }
    }
    let end = schema_at(to_version as u32 * 10 + 9);
    write(v, &T::Ref(root), &end);
    crate::fixes::v1_21_5::strip_snapshots(v);
    Ok(true)
}

#[allow(dead_code)]
pub(crate) fn _choice_map_used(_: ChoiceMap) {}
