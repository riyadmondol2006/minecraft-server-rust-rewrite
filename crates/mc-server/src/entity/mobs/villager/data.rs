//! vanilla `VillagerData` (type, profession, level), `VillagerProfession` (job sites, requested
//! items, secondary POI blocks, work sounds, trade sets by level), `VillagerType.byBiome`.
//!
//! OWNERSHIP: agent A2.

use mc_nbt::{Compound, Tag};

use crate::entity::poi::types;

/// vanilla `VillagerProfession` registry entries (registry order = network ids).
pub const PROFESSIONS: [&str; 15] = [
    "minecraft:none",
    "minecraft:armorer",
    "minecraft:butcher",
    "minecraft:cartographer",
    "minecraft:cleric",
    "minecraft:farmer",
    "minecraft:fisherman",
    "minecraft:fletcher",
    "minecraft:leatherworker",
    "minecraft:librarian",
    "minecraft:mason",
    "minecraft:nitwit",
    "minecraft:shepherd",
    "minecraft:toolsmith",
    "minecraft:weaponsmith",
];
pub const NONE: u8 = 0;
pub const FARMER: u8 = 5;
pub const NITWIT: u8 = 11;

/// vanilla `VillagerType` registry entries.
pub const TYPES: [&str; 7] = [
    "minecraft:desert",
    "minecraft:jungle",
    "minecraft:plains",
    "minecraft:savanna",
    "minecraft:snow",
    "minecraft:swamp",
    "minecraft:taiga",
];
pub const PLAINS: u8 = 2;

/// vanilla `VillagerData`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VillagerData {
    pub ty: u8,
    pub profession: u8,
    pub level: i32,
}

impl Default for VillagerData {
    /// vanilla `Villager.createDefaultVillagerData()`: plains, none, level 1
    fn default() -> Self {
        VillagerData { ty: PLAINS, profession: NONE, level: 1 }
    }
}

/// vanilla NEXT_LEVEL_XP_THRESHOLDS
const XP_THRESHOLDS: [i32; 5] = [0, 10, 70, 150, 250];

impl VillagerData {
    pub fn new(ty: u8, profession: u8, level: i32) -> VillagerData {
        VillagerData { ty, profession, level: level.max(1) }
    }
    pub fn can_level_up(level: i32) -> bool {
        (1..5).contains(&level)
    }
    pub fn min_xp_per_level(level: i32) -> i32 {
        if Self::can_level_up(level) { XP_THRESHOLDS[(level - 1) as usize] } else { 0 }
    }
    pub fn max_xp_per_level(level: i32) -> i32 {
        if Self::can_level_up(level) { XP_THRESHOLDS[level as usize] } else { 0 }
    }
    pub fn profession_name(&self) -> &'static str {
        PROFESSIONS.get(self.profession as usize).copied().unwrap_or("minecraft:none")
    }
    pub fn type_name(&self) -> &'static str {
        TYPES.get(self.ty as usize).copied().unwrap_or("minecraft:plains")
    }
    /// vanilla `VillagerData.CODEC`: `{type, profession, level}` (missing fields default)
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("level".into(), Tag::Int(self.level));
        c.insert("profession".into(), Tag::String(self.profession_name().into()));
        c.insert("type".into(), Tag::String(self.type_name().into()));
        c
    }
    pub fn from_nbt(c: &Compound) -> VillagerData {
        let ty = c
            .get("type")
            .and_then(|t| t.as_str())
            .and_then(|s| TYPES.iter().position(|x| *x == mc_registry::qualified(s)))
            .map(|i| i as u8)
            .unwrap_or(PLAINS);
        let profession = c
            .get("profession")
            .and_then(|t| t.as_str())
            .and_then(|s| PROFESSIONS.iter().position(|x| *x == mc_registry::qualified(s)))
            .map(|i| i as u8)
            .unwrap_or(NONE);
        let level = c.get("level").and_then(|t| t.as_i32()).unwrap_or(1);
        VillagerData::new(ty, profession, level)
    }
    /// vanilla `VillagerData.STREAM_CODEC` (holder ids + level), the VILLAGER_DATA serializer
    pub fn network(&self) -> Vec<u8> {
        use mc_protocol::codec::WriteExt;
        let mut w = Vec::new();
        w.put_varint(self.ty as i32);
        w.put_varint(self.profession as i32);
        w.put_varint(self.level);
        w
    }
}

/// vanilla `EntityDataSerializers.VILLAGER_DATA` id
pub const SERIALIZER_VILLAGER_DATA: i32 = 18;

/// The job-site POI a profession holds (vanilla `heldJobSite`); `None` = `PoiType.NONE`.
pub fn held_job_site(profession: u8) -> Option<u8> {
    Some(match profession {
        1 => types::ARMORER,
        2 => types::BUTCHER,
        3 => types::CARTOGRAPHER,
        4 => types::CLERIC,
        5 => types::FARMER,
        6 => types::FISHERMAN,
        7 => types::FLETCHER,
        8 => types::LEATHERWORKER,
        9 => types::LIBRARIAN,
        10 => types::MASON,
        12 => types::SHEPHERD,
        13 => types::TOOLSMITH,
        14 => types::WEAPONSMITH,
        _ => return None,
    })
}

/// vanilla `heldJobSite().test(type)`
pub fn holds_job_site(profession: u8, poi: u8) -> bool {
    held_job_site(profession) == Some(poi)
}

/// vanilla `acquirableJobSite().test(type)`: NONE = any `#acquirable_job_site`, NITWIT = none,
/// others = their own job site. `acquirable` = the tag test result for `poi`.
pub fn acquires_job_site(profession: u8, poi: u8, acquirable: bool) -> bool {
    match profession {
        NONE => acquirable,
        NITWIT => false,
        p => held_job_site(p) == Some(poi),
    }
}

/// The first profession (registry order) whose held job site is `poi` (vanilla
/// `AssignProfessionFromJobSite`: `listElements().filter(heldJobSite.test).findFirst()`).
pub fn profession_for_job_site(poi: u8) -> Option<u8> {
    (0..PROFESSIONS.len() as u8).find(|p| holds_job_site(*p, poi))
}

/// vanilla `VillagerProfession.workSound`
pub fn work_sound(profession: u8) -> Option<&'static str> {
    Some(match profession {
        1 => "minecraft:entity.villager.work_armorer",
        2 => "minecraft:entity.villager.work_butcher",
        3 => "minecraft:entity.villager.work_cartographer",
        4 => "minecraft:entity.villager.work_cleric",
        5 => "minecraft:entity.villager.work_farmer",
        6 => "minecraft:entity.villager.work_fisherman",
        7 => "minecraft:entity.villager.work_fletcher",
        8 => "minecraft:entity.villager.work_leatherworker",
        9 => "minecraft:entity.villager.work_librarian",
        10 => "minecraft:entity.villager.work_mason",
        12 => "minecraft:entity.villager.work_shepherd",
        13 => "minecraft:entity.villager.work_toolsmith",
        14 => "minecraft:entity.villager.work_weaponsmith",
        _ => return None,
    })
}

/// vanilla `requestedItems` (farmer only)
pub fn requested_items(profession: u8) -> &'static [&'static str] {
    if profession == FARMER {
        &["minecraft:wheat", "minecraft:wheat_seeds", "minecraft:beetroot_seeds", "minecraft:bone_meal"]
    } else {
        &[]
    }
}

/// vanilla `secondaryPoi` (farmer: farmland)
pub fn secondary_poi(profession: u8) -> &'static [&'static str] {
    if profession == FARMER { &["minecraft:farmland"] } else { &[] }
}

/// vanilla `getTrades(level)`: `minecraft:<profession>/level_<n>` trade sets
pub fn trade_set(profession: u8, level: i32) -> Option<String> {
    if profession == NONE || profession == NITWIT || !(1..=5).contains(&level) {
        return None;
    }
    let p = PROFESSIONS[profession as usize].strip_prefix("minecraft:").unwrap_or("none");
    Some(format!("minecraft:{p}/level_{level}"))
}

/// vanilla `VillagerType.byBiome` (default plains)
pub fn type_by_biome(biome: &str) -> u8 {
    let t = match biome.strip_prefix("minecraft:").unwrap_or(biome) {
        "badlands" | "desert" | "eroded_badlands" | "wooded_badlands" => "desert",
        "bamboo_jungle" | "jungle" | "sparse_jungle" => "jungle",
        "savanna_plateau" | "savanna" | "windswept_savanna" => "savanna",
        "deep_frozen_ocean" | "frozen_ocean" | "frozen_river" | "ice_spikes" | "snowy_beach" | "snowy_taiga" | "snowy_plains" | "grove"
        | "snowy_slopes" | "frozen_peaks" | "jagged_peaks" => "snow",
        "swamp" | "mangrove_swamp" => "swamp",
        "old_growth_spruce_taiga"
        | "old_growth_pine_taiga"
        | "windswept_gravelly_hills"
        | "windswept_hills"
        | "taiga"
        | "windswept_forest" => "taiga",
        _ => "plains",
    };
    TYPES.iter().position(|x| x.strip_prefix("minecraft:") == Some(t)).map(|i| i as u8).unwrap_or(PLAINS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_codecs() {
        assert_eq!(VillagerData::max_xp_per_level(1), 10);
        assert_eq!(VillagerData::max_xp_per_level(4), 250);
        assert_eq!(VillagerData::max_xp_per_level(5), 0);
        let d = VillagerData::new(4, 9, 3);
        assert_eq!(VillagerData::from_nbt(&d.to_nbt()), d);
        assert_eq!(profession_for_job_site(types::LIBRARIAN), Some(9));
        assert_eq!(trade_set(9, 2).as_deref(), Some("minecraft:librarian/level_2"));
        assert_eq!(type_by_biome("minecraft:snowy_taiga"), 4);
        assert_eq!(type_by_biome("minecraft:forest"), PLAINS);
        assert!(acquires_job_site(NONE, types::MASON, true));
        assert!(!acquires_job_site(NITWIT, types::MASON, true));
        assert_eq!(VillagerData::new(2, 0, 0).level, 1, "level clamped to >= 1");
        assert_eq!(PROFESSIONS.len(), mc_data::registries::VILLAGER_PROFESSION.entries.len());
        assert_eq!(TYPES.len(), mc_data::registries::VILLAGER_TYPE.entries.len());
    }
}
