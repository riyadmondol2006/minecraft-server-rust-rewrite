//! vanilla `GossipContainer` / `GossipType` (reputation per entity UUID, decay, transfer).
//!
//! Vanilla keeps `HashMap<UUID, EntityGossips>` with enum-keyed fastutil maps (identity hash
//! codes: iteration order varies between JVM runs); mcrs keeps insertion order.
//!
//! OWNERSHIP: agent A2.

use mc_nbt::{Compound, List, Tag};
use uuid::Uuid;

/// vanilla `GossipType` (id, weight, max, decayPerDay, decayPerTransfer)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GossipType {
    MajorNegative,
    MinorNegative,
    MinorPositive,
    MajorPositive,
    Trading,
}

impl GossipType {
    pub const ALL: [GossipType; 5] =
        [GossipType::MajorNegative, GossipType::MinorNegative, GossipType::MinorPositive, GossipType::MajorPositive, GossipType::Trading];
    pub fn id(self) -> &'static str {
        match self {
            GossipType::MajorNegative => "major_negative",
            GossipType::MinorNegative => "minor_negative",
            GossipType::MinorPositive => "minor_positive",
            GossipType::MajorPositive => "major_positive",
            GossipType::Trading => "trading",
        }
    }
    pub fn weight(self) -> i32 {
        match self {
            GossipType::MajorNegative => -5,
            GossipType::MinorNegative => -1,
            GossipType::MinorPositive => 1,
            GossipType::MajorPositive => 5,
            GossipType::Trading => 1,
        }
    }
    pub fn max(self) -> i32 {
        match self {
            GossipType::MajorNegative => 100,
            GossipType::MinorNegative => 200,
            GossipType::MinorPositive => 25,
            GossipType::MajorPositive => 20,
            GossipType::Trading => 25,
        }
    }
    pub fn decay_per_day(self) -> i32 {
        match self {
            GossipType::MajorNegative => 10,
            GossipType::MinorNegative => 20,
            GossipType::MinorPositive => 1,
            GossipType::MajorPositive => 0,
            GossipType::Trading => 2,
        }
    }
    pub fn decay_per_transfer(self) -> i32 {
        match self {
            GossipType::MajorNegative => 10,
            GossipType::MinorNegative => 20,
            GossipType::MinorPositive => 5,
            GossipType::MajorPositive => 20,
            GossipType::Trading => 20,
        }
    }
    pub fn from_id(s: &str) -> Option<GossipType> {
        GossipType::ALL.into_iter().find(|t| t.id() == s)
    }
}

/// vanilla `GossipContainer.DISCARD_THRESHOLD`
const DISCARD: i32 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GossipContainer {
    /// (target, [(type, value)])
    pub gossips: Vec<(Uuid, Vec<(GossipType, i32)>)>,
}

impl GossipContainer {
    fn get_or_create(&mut self, target: Uuid) -> &mut Vec<(GossipType, i32)> {
        if let Some(i) = self.gossips.iter().position(|(u, _)| *u == target) {
            return &mut self.gossips[i].1;
        }
        self.gossips.push((target, Vec::new()));
        &mut self.gossips.last_mut().expect("pushed").1
    }
    fn unpack(&self) -> Vec<(Uuid, GossipType, i32)> {
        self.gossips.iter().flat_map(|(u, v)| v.iter().map(move |(t, val)| (*u, *t, *val))).collect()
    }
    /// vanilla decay (daily)
    pub fn decay(&mut self) {
        for (_, v) in self.gossips.iter_mut() {
            v.retain_mut(|(t, val)| {
                let nv = *val - t.decay_per_day();
                if nv < DISCARD {
                    false
                } else {
                    *val = nv;
                    true
                }
            });
        }
        self.gossips.retain(|(_, v)| !v.is_empty());
    }
    /// vanilla selectGossipsForTransfer (weighted by |value × weight|, deduplicated)
    fn select_for_transfer(&self, random: &mut mc_worldgen::random::LegacyRandom, max: i32) -> Vec<(Uuid, GossipType, i32)> {
        let entries = self.unpack();
        if entries.is_empty() {
            return Vec::new();
        }
        let mut ranges = Vec::with_capacity(entries.len());
        let mut end = 0i32;
        for (_, t, v) in &entries {
            end = end.wrapping_add((v.wrapping_mul(t.weight())).wrapping_abs());
            ranges.push(end - 1);
        }
        let mut out: Vec<usize> = Vec::new();
        for _ in 0..max {
            if end <= 0 {
                break;
            }
            let choice = random.next_int_bound(end);
            // vanilla Arrays.binarySearch: exact index or insertion point
            let idx = match ranges.binary_search(&choice) {
                Ok(i) => i,
                Err(i) => i,
            };
            if !out.contains(&idx) {
                out.push(idx);
            }
        }
        out.into_iter().map(|i| entries[i]).collect()
    }
    /// vanilla transferFrom(source, random, maxCount): number of gossips selected
    pub fn transfer_from(&mut self, source: &GossipContainer, random: &mut mc_worldgen::random::LegacyRandom, max: i32) -> usize {
        let sel = source.select_for_transfer(random, max);
        for (u, t, v) in &sel {
            let decayed = v - t.decay_per_transfer();
            if decayed >= DISCARD {
                let e = self.get_or_create(*u);
                match e.iter_mut().find(|(k, _)| k == t) {
                    Some((_, old)) => *old = (*old).max(decayed),
                    None => e.push((*t, decayed)),
                }
            }
        }
        sel.len()
    }
    /// vanilla getReputation(uuid, types)
    pub fn reputation(&self, target: Uuid, filter: impl Fn(GossipType) -> bool) -> i32 {
        self.gossips
            .iter()
            .find(|(u, _)| *u == target)
            .map(|(_, v)| v.iter().filter(|(t, _)| filter(*t)).map(|(t, val)| val * t.weight()).sum())
            .unwrap_or(0)
    }
    /// vanilla getCountForType(type, valueTest)
    pub fn count_for_type(&self, t: GossipType, test: impl Fn(f64) -> bool) -> usize {
        self.gossips
            .iter()
            .filter(|(_, v)| test((v.iter().find(|(k, _)| *k == t).map(|(_, x)| *x).unwrap_or(0) * t.weight()) as f64))
            .count()
    }
    /// vanilla add(target, type, amount)
    pub fn add(&mut self, target: Uuid, t: GossipType, amount: i32) {
        let e = self.get_or_create(target);
        match e.iter_mut().find(|(k, _)| *k == t) {
            Some((_, old)) => {
                let sum = *old + amount;
                *old = if sum > t.max() { t.max().max(*old) } else { sum };
            }
            None => e.push((t, amount)),
        }
        // vanilla makeSureValueIsntTooLowOrTooHigh
        if let Some(i) = e.iter().position(|(k, _)| *k == t) {
            if e[i].1 > t.max() {
                e[i].1 = t.max();
            }
            if e[i].1 < DISCARD {
                e.remove(i);
            }
        }
        if e.is_empty() {
            self.gossips.retain(|(u, _)| *u != target);
        }
    }
    /// vanilla remove(target, type, amount)
    pub fn remove_amount(&mut self, target: Uuid, t: GossipType, amount: i32) {
        self.add(target, t, -amount);
    }
    /// vanilla remove(type) for every target
    pub fn remove_type(&mut self, t: GossipType) {
        for (_, v) in self.gossips.iter_mut() {
            v.retain(|(k, _)| *k != t);
        }
        self.gossips.retain(|(_, v)| !v.is_empty());
    }
    /// vanilla putAll(container)
    pub fn put_all(&mut self, o: &GossipContainer) {
        for (u, v) in &o.gossips {
            let e = self.get_or_create(*u);
            for (t, val) in v {
                match e.iter_mut().find(|(k, _)| k == t) {
                    Some((_, x)) => *x = *val,
                    None => e.push((*t, *val)),
                }
            }
        }
    }
    /// vanilla CODEC: list of `{Target: uuid, Type: string, Value: positive int}`
    pub fn to_nbt(&self) -> Tag {
        let list: Vec<Compound> = self
            .unpack()
            .into_iter()
            .map(|(u, t, v)| {
                let mut c = Compound::new();
                c.insert("Target".into(), crate::entity::persist::uuid_tag(&u));
                c.insert("Type".into(), Tag::String(t.id().into()));
                c.insert("Value".into(), Tag::Int(v));
                c
            })
            .collect();
        Tag::List(if list.is_empty() { List::Empty } else { List::Compound(list) })
    }
    pub fn from_nbt(t: &Tag) -> GossipContainer {
        let mut g = GossipContainer::default();
        if let Tag::List(l) = t {
            for e in l.iter() {
                let Some(c) = e.as_compound() else { continue };
                let (Some(u), Some(ty), Some(v)) = (
                    c.get("Target").and_then(crate::entity::persist::uuid_from_tag),
                    c.get("Type").and_then(|x| x.as_str()).and_then(GossipType::from_id),
                    c.get("Value").and_then(|x| x.as_i32()),
                ) else {
                    continue;
                };
                if v <= 0 {
                    continue;
                }
                let entry = g.get_or_create(u);
                match entry.iter_mut().find(|(k, _)| *k == ty) {
                    Some((_, x)) => *x = v,
                    None => entry.push((ty, v)),
                }
            }
        }
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_caps_and_reputation() {
        let mut g = GossipContainer::default();
        let p = Uuid::from_u128(7);
        g.add(p, GossipType::Trading, 2);
        g.add(p, GossipType::Trading, 30);
        // sum 32 > max 25 → max(25, old 2) = 25
        assert_eq!(g.reputation(p, |_| true), 25);
        g.add(p, GossipType::MinorNegative, 25);
        // trading +25, minor_negative -25
        assert_eq!(g.reputation(p, |_| true), 0);
        g.add(p, GossipType::MajorPositive, 20);
        g.add(p, GossipType::MinorPositive, 25);
        // + major_positive 20×5 + minor_positive 25
        assert_eq!(g.reputation(p, |_| true), 125);
        g.decay();
        // trading 25-2, minor_negative 25-20=5, minor_positive 24, major_positive 20
        assert_eq!(g.reputation(p, |_| true), 23 - 5 + 24 + 100);
        let back = GossipContainer::from_nbt(&g.to_nbt());
        assert_eq!(back, g);
    }

    #[test]
    fn transfer_decays_and_merges_with_max() {
        let mut a = GossipContainer::default();
        let p = Uuid::from_u128(1);
        a.add(p, GossipType::MinorNegative, 100);
        let mut b = GossipContainer::default();
        let mut r = mc_worldgen::random::LegacyRandom::new(5);
        let n = b.transfer_from(&a, &mut r, 10);
        assert_eq!(n, 1, "one entry, deduplicated");
        assert_eq!(b.reputation(p, |_| true), -(100 - 20));
    }
}
