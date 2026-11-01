//! Schema read/write hooks (`DSL.hook`).

use crate::data::names::{ITEM_TO_BLOCK_ENTITY, ITEM_TO_ENTITY};
use crate::ident::{ensure_namespaced, try_parse};
use crate::map;
use crate::value::Value;

fn lookup(table: &[(&str, &'static str)], k: &str) -> Option<&'static str> {
    // later duplicates win, like HashMap.put
    table.iter().rev().find(|(a, _)| *a == k).map(|(_, b)| *b)
}

/// vanilla: V99.addNames with V704.ITEM_TO_BLOCKENTITY / V705.ITEM_TO_ENTITY (V705.ADD_NAMES)
pub fn add_names(item: &mut Value) {
    let item_id = item.get("id").and_then(Value::as_str).map(ensure_namespaced);
    let Some(tag) = item.get_mut("tag") else { return };
    if let Some(be) = tag.get_mut("BlockEntityTag") {
        let id = item_id.clone().unwrap_or_else(|| "minecraft:air".to_owned());
        if id != "minecraft:air"
            && let Some(expected) = lookup(ITEM_TO_BLOCK_ENTITY, &id)
        {
            be.set("id", Value::str(expected));
        }
    }
    if let Some(entity) = tag.get_mut("EntityTag") {
        if entity.get("id").is_some() {
            return;
        }
        let id = ensure_namespaced(item_id.as_deref().unwrap_or(""));
        if let Some(expected) = lookup(ITEM_TO_ENTITY, &id) {
            entity.set("id", Value::str(expected));
        }
    }
}

/// vanilla: V3818_5.UNPACK_PLAIN_ID
pub fn unpack_plain_id(item: &mut Value) {
    if let Value::String(s) = item {
        let id = std::mem::take(s);
        *item = map! { "id" => id, "count" => 1 };
    }
}

/// vanilla: V1451_6.UNPACK_OBJECTIVE_ID
pub fn unpack_objective(v: &mut Value) {
    let Some(name) = v.get("CriteriaName").and_then(Value::as_str).map(str::to_owned) else { return };
    let (ty, id) = match name.find(':') {
        None => ("_special".to_owned(), name.clone()),
        Some(colon) => {
            match (by_dot(&name[..colon]), by_dot(&name[colon + 1..])) {
                (Some(a), Some(b)) => (a, b),
                _ => ("_special".to_owned(), name.clone()),
            }
        }
    };
    v.set("CriteriaType", map! { "type" => ty, "id" => id });
}

/// `Identifier.bySeparator(s, '.')` (throws on invalid input).
fn by_dot(s: &str) -> Option<String> {
    let (ns, path) = match s.find('.') {
        Some(0) => ("minecraft", &s[1..]),
        Some(i) => (&s[..i], &s[i + 1..]),
        None => ("minecraft", s),
    };
    if crate::ident::is_valid_namespace(ns) && crate::ident::is_valid_path(path) {
        Some(format!("{ns}:{path}"))
    } else {
        None
    }
}

fn pack_with_dot(loc: &str) -> String {
    match try_parse(loc) {
        Some((ns, path)) => format!("{ns}.{path}"),
        None => loc.to_owned(),
    }
}

/// vanilla: V1451_6.REPACK_OBJECTIVE_ID
pub fn repack_objective(v: &mut Value) {
    let Some(ct) = v.get("CriteriaType") else { return };
    let (Some(ty), Some(id)) = (ct.get_str("type").map(str::to_owned), ct.get_str("id").map(str::to_owned)) else {
        return;
    };
    let packed = if ty == "_special" { id } else { format!("{}:{}", pack_with_dot(&ty), pack_with_dot(&id)) };
    v.set("CriteriaName", Value::str(packed));
    v.remove("CriteriaType");
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_nbt::parse_snbt;

    fn v(s: &str) -> Value {
        Value::from_tag(parse_snbt(s).unwrap())
    }

    #[test]
    fn add_names_sets_ids() {
        let mut i = v(r#"{id:"red_shulker_box",tag:{BlockEntityTag:{Items:[]},EntityTag:{}}}"#);
        add_names(&mut i);
        assert_eq!(i.get("tag").unwrap().get("BlockEntityTag").unwrap().get_str("id"), Some("minecraft:shulker_box"));
        let mut e = v(r#"{id:"minecraft:zombie_spawn_egg",tag:{EntityTag:{}}}"#);
        add_names(&mut e);
        assert_eq!(e.get("tag").unwrap().get("EntityTag").unwrap().get_str("id"), Some("minecraft:zombie"));
    }

    #[test]
    fn objective_roundtrip() {
        let mut o = v(r#"{CriteriaName:"minecraft.mined:minecraft.stone"}"#);
        unpack_objective(&mut o);
        assert_eq!(o.get("CriteriaType").unwrap().get_str("type"), Some("minecraft:mined"));
        repack_objective(&mut o);
        assert_eq!(o.get_str("CriteriaName"), Some("minecraft.mined:minecraft.stone"));
        let mut d = v(r#"{CriteriaName:"dummy"}"#);
        unpack_objective(&mut d);
        repack_objective(&mut d);
        assert_eq!(d.get_str("CriteriaName"), Some("dummy"));
        assert!(d.get("CriteriaType").is_none());
    }
}
