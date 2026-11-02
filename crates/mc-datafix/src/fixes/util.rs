//! Builders shared by the fix modules (vanilla generic fix classes).

use crate::Result;
use crate::engine::{Cx, Fix, Rule, Target};
use crate::ident::ensure_namespaced;
use crate::types::TypeRef;
use crate::value::Value;

pub type Renamer = std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>;

pub const fn k(version: u32, sub: u32) -> u32 {
    version * 10 + sub
}

/// A fix with `changesType = false` (input schema = its own schema).
pub fn fix(key: u32, name: &'static str, rules: Vec<Rule>) -> Fix {
    Fix { key, name, changes_type: false, rules }
}
/// A fix with `changesType = true` (input schema = the parent schema).
pub fn fix_t(key: u32, name: &'static str, rules: Vec<Rule>) -> Fix {
    Fix { key, name, changes_type: true, rules }
}

pub fn on(t: TypeRef, f: impl Fn(&mut Value, &mut Cx) -> Result<()> + Send + Sync + 'static) -> Rule {
    Rule { target: Target::Type(t), f: Box::new(f), identity: false }
}

pub fn on_named(t: TypeRef, id: &'static str, f: impl Fn(&mut Value, &mut Cx) -> Result<()> + Send + Sync + 'static) -> Rule {
    Rule { target: Target::Named(t, id), f: Box::new(f), identity: false }
}

/// A type-only change (`AddNewChoices`, `convertUnchecked`, ...).
pub fn type_change(t: TypeRef) -> Rule {
    Rule { target: Target::Type(t), f: Box::new(|_, _| Ok(())), identity: true }
}

/// `AddNewChoices(schema, name, type)`
pub fn add_choices(key: u32, name: &'static str, t: TypeRef) -> Fix {
    fix_t(key, name, vec![type_change(t)])
}

/// `DataFixers.createRenamer(Map)`: looks up the namespaced id, keeps the input otherwise.
pub fn renamer(pairs: &'static [(&'static str, &'static str)]) -> Renamer {
    std::sync::Arc::new(move |id: &str| {
        let ns = ensure_namespaced(id);
        pairs.iter().find(|(a, _)| *a == ns).map(|(_, b)| (*b).to_owned()).unwrap_or_else(|| id.to_owned())
    })
}
/// `map.getOrDefault(id, id)` without namespacing.
pub fn raw_renamer(pairs: &'static [(&'static str, &'static str)]) -> Renamer {
    std::sync::Arc::new(move |id: &str| pairs.iter().find(|(a, _)| *a == id).map(|(_, b)| (*b).to_owned()).unwrap_or_else(|| id.to_owned()))
}
/// `DataFixers.createRenamer(from, to)`
pub fn renamer1(from: &'static str, to: &'static str) -> Renamer {
    std::sync::Arc::new(move |id: &str| if ensure_namespaced(id) == from { to.to_owned() } else { id.to_owned() })
}

fn rename_string(v: &mut Value, r: &Renamer) {
    if let Value::String(s) = v {
        let n = r(s);
        if n != *s {
            *s = n;
        }
    }
}

/// `NamespacedTypeRenameFix` / `ItemRenameFix` (rename every value of a namespaced-string type).
pub fn rename_type(key: u32, name: &'static str, t: TypeRef, r: Renamer) -> Fix {
    fix(
        key,
        name,
        vec![on(t, move |v, _| {
            rename_string(v, &r);
            Ok(())
        })],
    )
}

/// `LegacyBlockRenameFix` (block names, `{Name}` block states, flat block state strings).
pub fn legacy_block_rename(key: u32, name: &'static str, r: Renamer) -> Fix {
    let r1 = r.clone();
    let r2 = r.clone();
    fix(
        key,
        name,
        vec![
            on(TypeRef::BlockName, move |v, _| {
                rename_string(v, &r1);
                Ok(())
            }),
            on(TypeRef::BlockState, move |v, _| {
                if let Some(n) = v.get_str("Name").map(|s| r2(s)) {
                    v.set("Name", Value::String(n));
                }
                Ok(())
            }),
            on(TypeRef::FlatBlockState, move |v, _| {
                if let Value::String(s) = v {
                    *s = fix_flat_block_state(s, &r);
                }
                Ok(())
            }),
        ],
    )
}

/// vanilla: LegacyBlockRenameFix.fixFlatBlockState
fn fix_flat_block_state(s: &str, r: &Renamer) -> String {
    let props = s.find('[');
    let nbt = s.find('{');
    let mut end = s.len();
    if let Some(p) = props
        && p > 0
    {
        end = p;
    }
    if let Some(n) = nbt
        && n > 0
    {
        end = end.min(n);
    }
    format!("{}{}", r(&s[..end]), &s[end..])
}

/// `BlockEntityRenameFix` / `EntityRenameFix` choice-key renames.
pub fn rename_choice(key: u32, name: &'static str, t: TypeRef, r: Renamer) -> Fix {
    fix(
        key,
        name,
        vec![on(t, move |v, _| {
            if let Some(id) = v.get_str("id").map(|s| r(s)) {
                v.set("id", Value::String(id));
            }
            Ok(())
        })],
    )
}

/// The namespaced id of an item stack (typed `id` field).
pub fn item_id(v: &Value) -> Option<&str> {
    v.get_str("id")
}

/// `ItemStackTagFix`: apply `f` to the `tag` of stacks whose id passes `filter`.
pub fn item_tag_fix(
    key: u32,
    name: &'static str,
    filter: impl Fn(&str) -> bool + Send + Sync + 'static,
    f: impl Fn(&mut Value, &mut Cx) -> Result<()> + Send + Sync + 'static,
) -> Fix {
    fix(
        key,
        name,
        vec![on(TypeRef::ItemStack, move |v, cx| {
            if item_id(v).is_some_and(&filter)
                && let Some(tag) = v.get_mut("tag")
            {
                f(tag, cx)?;
            }
            Ok(())
        })],
    )
}

/// `Dynamic.updateMapValues` on keys.
pub fn rename_keys(v: &mut Value, f: impl Fn(&str) -> String) {
    if let Value::Compound(m) = v {
        let old = std::mem::take(m);
        for (key, val) in old {
            m.insert(f(&key), val);
        }
    }
}

/// `ExtraDataFixUtils.fixBlockPos`: `{X,Y,Z}` -> int array.
pub fn fix_block_pos(v: &mut Value) {
    let (Some(x), Some(y), Some(z)) =
        (v.get("X").and_then(Value::as_number), v.get("Y").and_then(Value::as_number), v.get("Z").and_then(Value::as_number))
    else {
        return;
    };
    *v = Value::IntArray(vec![x.int_value(), y.int_value(), z.int_value()]);
}

/// `ExtraDataFixUtils.fixInlineBlockPos`
pub fn fix_inline_block_pos(v: &mut Value, fx: &str, fy: &str, fz: &str, new_field: &str) {
    let (Some(x), Some(y), Some(z)) =
        (v.get(fx).and_then(Value::as_number), v.get(fy).and_then(Value::as_number), v.get(fz).and_then(Value::as_number))
    else {
        return;
    };
    v.remove(fx);
    v.remove(fy);
    v.remove(fz);
    v.set(new_field, Value::IntArray(vec![x.int_value(), y.int_value(), z.int_value()]));
}

/// `ExtraDataFixUtils.dyeColorIdToName`
pub fn dye_color_name(id: i32) -> &'static str {
    match id {
        1 => "orange",
        2 => "magenta",
        3 => "light_blue",
        4 => "yellow",
        5 => "lime",
        6 => "pink",
        7 => "gray",
        8 => "light_gray",
        9 => "cyan",
        10 => "purple",
        11 => "blue",
        12 => "brown",
        13 => "green",
        14 => "red",
        15 => "black",
        _ => "white",
    }
}

/// `Dynamic.asString(default)`
pub fn as_string_or(v: Option<&Value>, d: &str) -> String {
    v.and_then(Value::as_str).unwrap_or(d).to_owned()
}
/// `Dynamic.asInt(default)`
pub fn as_int_or(v: Option<&Value>, d: i32) -> i32 {
    v.and_then(Value::as_int).unwrap_or(d)
}
/// `Dynamic.asBoolean(default)`
pub fn as_bool_or(v: Option<&Value>, d: bool) -> bool {
    v.and_then(Value::as_bool).unwrap_or(d)
}
