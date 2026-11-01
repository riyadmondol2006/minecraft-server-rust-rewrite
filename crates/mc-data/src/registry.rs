use std::collections::HashMap;
use std::sync::OnceLock;

/// A built-in (non-data-driven) vanilla registry with its protocol id order.
pub struct StaticRegistry {
    pub name: &'static str,
    pub default: Option<&'static str>,
    /// Entry names indexed by protocol id.
    pub entries: &'static [&'static str],
}

impl StaticRegistry {
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    #[inline]
    pub fn name_of(&self, id: u32) -> Option<&'static str> {
        self.entries.get(id as usize).copied()
    }
    /// Look up a protocol id by name. Accepts names with or without the `minecraft:` namespace.
    pub fn id_of(&self, name: &str) -> Option<u32> {
        let full;
        let name = if name.contains(':') {
            name
        } else {
            full = format!("minecraft:{name}");
            &full
        };
        index_for(self).get(name).copied()
    }
    /// Protocol id of the registry default (or 0 if none).
    pub fn default_id(&self) -> u32 {
        self.default.and_then(|d| self.id_of(d)).unwrap_or(0)
    }
}

fn index_for(reg: &StaticRegistry) -> &'static HashMap<&'static str, u32> {
    static INDEXES: OnceLock<HashMap<&'static str, HashMap<&'static str, u32>>> = OnceLock::new();
    let all = INDEXES.get_or_init(|| {
        crate::registries::ALL
            .iter()
            .map(|r| {
                let m = r
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (*e, i as u32))
                    .collect();
                (r.name, m)
            })
            .collect()
    });
    &all[reg.name]
}

/// Find a static registry by its name, e.g. `minecraft:item`.
pub fn by_name(name: &str) -> Option<&'static StaticRegistry> {
    crate::registries::ALL
        .iter()
        .copied()
        .find(|r| r.name == name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn item_lookup() {
        let items = &crate::registries::ITEM;
        assert_eq!(items.id_of("minecraft:air"), Some(0));
        let stone = items.id_of("stone").unwrap();
        assert_eq!(items.name_of(stone), Some("minecraft:stone"));
    }
}
