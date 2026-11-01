//! Feature flags (26.3 `FeatureFlags` / `FeatureFlagSet`).
use crate::{Error, Result};

/// Registered flags in registry (creation) order.
pub const FEATURE_FLAGS: [&str; 4] = [
    "minecraft:vanilla",
    "minecraft:trade_rebalance",
    "minecraft:redstone_experiments",
    "minecraft:minecart_improvements",
];

/// A set of the registered feature flags (a bit set in registry order).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FeatureSet(u8);

impl std::fmt::Debug for FeatureSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FeatureSet{:?}", self.names())
    }
}

impl FeatureSet {
    pub const EMPTY: FeatureSet = FeatureSet(0);
    /// `FeatureFlags.VANILLA_SET` = `DEFAULT_FLAGS`.
    pub const VANILLA: FeatureSet = FeatureSet(1);
    /// `FeatureFlags.REGISTRY.allFlags()`
    pub const ALL: FeatureSet = FeatureSet((1 << FEATURE_FLAGS.len()) - 1);

    fn bit(name: &str) -> Option<u8> {
        let full = if name.contains(':') { name.to_string() } else { format!("minecraft:{name}") };
        FEATURE_FLAGS.iter().position(|f| *f == full).map(|i| 1 << i)
    }
    /// `FeatureFlagRegistry.codec()`: unknown ids are an error.
    pub fn from_names<S: AsRef<str>>(names: &[S]) -> Result<FeatureSet> {
        let mut bits = 0;
        let mut unknown = Vec::new();
        for n in names {
            match Self::bit(n.as_ref()) {
                Some(b) => bits |= b,
                None => unknown.push(n.as_ref().to_string()),
            }
        }
        if unknown.is_empty() {
            Ok(FeatureSet(bits))
        } else {
            Err(Error(format!("Unknown feature ids: {unknown:?}")))
        }
    }
    /// Lenient variant (`FeatureFlagRegistry.fromNames`): unknown ids are returned separately.
    pub fn from_names_lenient<S: AsRef<str>>(names: &[S]) -> (FeatureSet, Vec<String>) {
        let mut bits = 0;
        let mut unknown = Vec::new();
        for n in names {
            match Self::bit(n.as_ref()) {
                Some(b) => bits |= b,
                None => unknown.push(n.as_ref().to_string()),
            }
        }
        (FeatureSet(bits), unknown)
    }
    /// Names in registry order.
    pub fn names(&self) -> Vec<String> {
        FEATURE_FLAGS
            .iter()
            .enumerate()
            .filter(|(i, _)| self.0 & (1 << i) != 0)
            .map(|(_, n)| n.to_string())
            .collect()
    }
    pub fn contains(&self, name: &str) -> bool {
        Self::bit(name).is_some_and(|b| self.0 & b != 0)
    }
    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }
    pub fn is_subset_of(&self, other: FeatureSet) -> bool {
        self.0 & !other.0 == 0
    }
    pub fn join(&self, other: FeatureSet) -> FeatureSet {
        FeatureSet(self.0 | other.0)
    }
    pub fn subtract(&self, other: FeatureSet) -> FeatureSet {
        FeatureSet(self.0 & !other.0)
    }
    pub fn intersects(&self, other: FeatureSet) -> bool {
        self.0 & other.0 != 0
    }
    /// `FeatureFlags.isExperimental`
    pub fn is_experimental(&self) -> bool {
        !self.is_subset_of(FeatureSet::VANILLA)
    }
}

/// Built-in registry elements that require a non-vanilla feature (derived from the 26.3 jar with
/// `tools/FeatureDump.java`): in 26.3 only this game rule is gated; blocks, items and entities
/// are not.
pub const GATED_ELEMENTS: &[(&str, &str, &str)] = &[("minecraft:game_rule", "minecraft:max_minecart_speed", "minecraft:minecart_improvements")];

/// `FeatureElement.requiredFeatures()` of a built-in registry element.
pub fn required_features(registry: &str, id: &str) -> FeatureSet {
    let reg = crate::qualified(registry);
    let id = crate::qualified(id);
    GATED_ELEMENTS
        .iter()
        .find(|(r, i, _)| *r == reg && *i == id)
        .map(|(_, _, f)| FeatureSet::from_names(&[*f]).unwrap_or(FeatureSet::EMPTY))
        .unwrap_or(FeatureSet::VANILLA)
}

/// `FeatureElement.isEnabled(enabled)`
pub fn is_enabled(registry: &str, id: &str, enabled: FeatureSet) -> bool {
    required_features(registry, id).is_subset_of(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sets() {
        let s = FeatureSet::from_names(&["minecraft:trade_rebalance", "vanilla"]).unwrap();
        assert_eq!(s.names(), ["minecraft:vanilla", "minecraft:trade_rebalance"]);
        assert!(FeatureSet::VANILLA.is_subset_of(s));
        assert!(!s.is_subset_of(FeatureSet::VANILLA));
        assert!(s.is_experimental() && !FeatureSet::VANILLA.is_experimental());
        assert!(FeatureSet::from_names(&["minecraft:nope"]).is_err());
        assert_eq!(FeatureSet::from_names_lenient(&["x:y", "minecraft:vanilla"]).1, ["x:y"]);
        assert_eq!(s.subtract(FeatureSet::VANILLA).names(), ["minecraft:trade_rebalance"]);
        assert!(s.intersects(FeatureSet::ALL) && !FeatureSet::EMPTY.intersects(s));
        assert!(!is_enabled("game_rule", "max_minecart_speed", FeatureSet::VANILLA));
        assert!(is_enabled("game_rule", "max_minecart_speed", FeatureSet::ALL));
        assert!(is_enabled("minecraft:item", "stone", FeatureSet::VANILLA));
    }
}
