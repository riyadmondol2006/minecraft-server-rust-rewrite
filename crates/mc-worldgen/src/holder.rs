//! vanilla `RegistryCodecs.holderSet` / `holder` decoding for data-pack registries: a single id,
//! a `#tag`, an inline object, or a list of ids / inline objects.

use serde_json::Value;

use crate::density::parse::{normalize_id, Loader, PResult};
use crate::density::DfError;
use crate::tags::resolve_tag;

/// Elements of a holder set, each either `Value::String(id)` (registry reference, normalized) or
/// an inline definition. Tags are expanded in tag order.
pub fn holder_set(loader: &Loader, registry_dir: &str, v: &Value) -> PResult<Vec<Value>> {
    match v {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                Ok(resolve_tag(loader, registry_dir, tag)?.into_iter().map(Value::String).collect())
            } else {
                Ok(vec![Value::String(normalize_id(s))])
            }
        }
        Value::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for e in a {
                match e {
                    Value::String(s) if s.starts_with('#') => {
                        return Err(DfError(format!("tags are not allowed inside holder lists: {s}")));
                    }
                    Value::String(s) => out.push(Value::String(normalize_id(s))),
                    Value::Object(_) => out.push(e.clone()),
                    _ => return Err(DfError("invalid holder list element".into())),
                }
            }
            Ok(out)
        }
        Value::Object(_) => Ok(vec![v.clone()]),
        _ => Err(DfError("invalid holder set".into())),
    }
}
