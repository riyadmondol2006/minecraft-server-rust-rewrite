//! Point-of-interest storage (`<dimension>/poi/r.X.Z.mca`): vanilla `PoiSection`, `PoiRecord`,
//! `SectionStorage` chunk layout `{Sections: {"<sectionY>": {Valid, Records}}, DataVersion}` and the
//! block-state -> POI type table of `PoiTypes`.
use crate::{DATA_VERSION, Error, RegionStorage, Result, check_version, invalid};
use mc_nbt::{Compound, CompoundExt, List, Tag};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One point of interest. `free_tickets` is omitted from the file when 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoiRecord {
    pub pos: [i32; 3],
    /// POI type id (`minecraft:home`, ...).
    pub poi_type: String,
    pub free_tickets: i32,
}

/// One 16x16x16 section. `valid` is vanilla's `PoiSection.isValid` flag (written only when true).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PoiSection {
    pub valid: bool,
    pub records: Vec<PoiRecord>,
}

/// One chunk column of a POI region file.
#[derive(Clone, Debug, PartialEq)]
pub struct PoiChunk {
    pub data_version: i32,
    /// Sections by section Y (block y >> 4).
    pub sections: BTreeMap<i32, PoiSection>,
    /// Unknown top-level keys, retained.
    extra: Compound,
}

impl PoiRecord {
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("pos".into(), Tag::IntArray(self.pos.to_vec()));
        if self.free_tickets != 0 {
            c.insert("free_tickets".into(), Tag::Int(self.free_tickets));
        }
        c.insert("type".into(), Tag::String(self.poi_type.clone()));
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let pos = match c.get("pos") {
            Some(Tag::IntArray(v)) if v.len() == 3 => [v[0], v[1], v[2]],
            _ => return Err(invalid("POI record pos must be an int[3]")),
        };
        Ok(Self {
            pos,
            poi_type: crate::normalize_id(c.get_str("type").ok_or_else(|| invalid("POI record without type"))?)?,
            free_tickets: match c.get("free_tickets") {
                None => 0,
                Some(t) => t.as_i32().ok_or_else(|| invalid("POI free_tickets is not an int"))?,
            },
        })
    }
}

impl PoiSection {
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        if self.valid {
            c.insert("Valid".into(), Tag::Byte(1));
        }
        let recs: Vec<Compound> = self.records.iter().map(PoiRecord::to_nbt).collect();
        c.insert("Records".into(), Tag::List(if recs.is_empty() { List::Empty } else { List::Compound(recs) }));
        c
    }
    pub fn from_nbt(c: &Compound) -> Result<Self> {
        let records = match c.get("Records") {
            Some(Tag::List(List::Compound(v))) => v.iter().map(PoiRecord::from_nbt).collect::<Result<Vec<_>>>()?,
            Some(Tag::List(List::Empty)) => vec![],
            _ => return Err(invalid("POI section without Records list")),
        };
        Ok(Self { valid: c.get_bool("Valid").unwrap_or(false), records })
    }
}

impl PoiChunk {
    pub fn new() -> Self {
        Self { data_version: DATA_VERSION, sections: BTreeMap::new(), extra: Compound::new() }
    }
    pub fn from_nbt(root: &Compound) -> Result<Self> {
        check_version(root)?;
        let mut sections = BTreeMap::new();
        if let Some(t) = root.get("Sections") {
            let s = t.as_compound().ok_or_else(|| invalid("POI Sections is not a compound"))?;
            for (k, v) in s {
                let y: i32 = k.parse().map_err(|_| invalid(format!("POI section key {k:?} is not an integer")))?;
                let sec = v.as_compound().ok_or_else(|| invalid("POI section is not a compound"))?;
                sections.insert(y, PoiSection::from_nbt(sec)?);
            }
        }
        let mut extra = root.clone();
        extra.shift_remove("Sections");
        extra.shift_remove("DataVersion");
        Ok(Self { data_version: root.get_i32("DataVersion").unwrap_or(DATA_VERSION), sections, extra })
    }
    pub fn to_nbt(&self) -> Compound {
        let mut s = Compound::new();
        for (y, sec) in &self.sections {
            s.insert(y.to_string(), Tag::Compound(sec.to_nbt()));
        }
        let mut c = Compound::new();
        c.insert("Sections".into(), Tag::Compound(s));
        c.insert("DataVersion".into(), Tag::Int(self.data_version));
        for (k, v) in &self.extra {
            c.insert(k.clone(), v.clone());
        }
        c
    }
    /// All records with their absolute position.
    pub fn records(&self) -> impl Iterator<Item = &PoiRecord> + '_ {
        self.sections.values().flat_map(|s| s.records.iter())
    }
    pub fn record_count(&self) -> usize {
        self.sections.values().map(|s| s.records.len()).sum()
    }
    /// Consistency problems: records outside their section, unknown POI types, ticket counts above
    /// the type maximum, duplicate positions in a section.
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (y, sec) in &self.sections {
            let mut seen = std::collections::BTreeSet::new();
            for r in &sec.records {
                if r.pos[1] >> 4 != *y {
                    out.push(format!("record {:?} is not in section {y}", r.pos));
                }
                if !seen.insert(r.pos) {
                    out.push(format!("duplicate POI at {:?}", r.pos));
                }
                match poi_type_info(&r.poi_type) {
                    None => out.push(format!("unknown POI type {}", r.poi_type)),
                    Some(t) if r.free_tickets < 0 || r.free_tickets > t.max_tickets => {
                        out.push(format!("{:?}: free_tickets {} outside 0..={}", r.pos, r.free_tickets, t.max_tickets));
                    }
                    _ => {}
                }
            }
        }
        out
    }
}
impl Default for PoiChunk {
    fn default() -> Self {
        Self::new()
    }
}

/// `PoiType`: id, `maxTickets`, `validRange`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoiTypeInfo {
    pub id: &'static str,
    pub max_tickets: i32,
    pub valid_range: i32,
}
pub const POI_TYPES: &[PoiTypeInfo] = &[
    PoiTypeInfo { id: "minecraft:armorer", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:butcher", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:cartographer", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:cleric", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:farmer", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:fisherman", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:fletcher", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:leatherworker", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:librarian", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:mason", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:shepherd", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:toolsmith", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:weaponsmith", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:home", max_tickets: 1, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:meeting", max_tickets: 32, valid_range: 6 },
    PoiTypeInfo { id: "minecraft:beehive", max_tickets: 0, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:bee_nest", max_tickets: 0, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:nether_portal", max_tickets: 0, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:lodestone", max_tickets: 0, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:test_instance", max_tickets: 0, valid_range: 1 },
    PoiTypeInfo { id: "minecraft:lightning_rod", max_tickets: 0, valid_range: 1 },
];

pub fn poi_type_info(id: &str) -> Option<&'static PoiTypeInfo> {
    POI_TYPES.iter().find(|t| t.id == id)
}

const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// vanilla: `PoiTypes.forState`.
pub fn poi_type_for_state(state: mc_data::BlockState) -> Option<&'static PoiTypeInfo> {
    let name = state.block().name();
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    let id = match path {
        "blast_furnace" => "minecraft:armorer",
        "smoker" => "minecraft:butcher",
        "cartography_table" => "minecraft:cartographer",
        "brewing_stand" => "minecraft:cleric",
        "composter" => "minecraft:farmer",
        "barrel" => "minecraft:fisherman",
        "fletching_table" => "minecraft:fletcher",
        "cauldron" | "lava_cauldron" | "water_cauldron" | "powder_snow_cauldron" => "minecraft:leatherworker",
        "lectern" => "minecraft:librarian",
        "stonecutter" => "minecraft:mason",
        "loom" => "minecraft:shepherd",
        "smithing_table" => "minecraft:toolsmith",
        "grindstone" => "minecraft:weaponsmith",
        // `Blocks.BED` = the 16 dyed beds (the straw bed is not one of them); only the head
        // part is a POI
        p if DYES.iter().any(|d| p.strip_suffix("_bed") == Some(d)) => {
            if state.get("part") == Some("head") {
                "minecraft:home"
            } else {
                return None;
            }
        }
        "bell" => "minecraft:meeting",
        "beehive" => "minecraft:beehive",
        "bee_nest" => "minecraft:bee_nest",
        "nether_portal" => "minecraft:nether_portal",
        "lodestone" => "minecraft:lodestone",
        "test_instance_block" => "minecraft:test_instance",
        // plain, exposed/weathered/oxidized and waxed rods (`Blocks.LIGHTNING_ROD.asList()`)
        p if p.ends_with("lightning_rod") => "minecraft:lightning_rod",
        _ => return None,
    };
    poi_type_info(id)
}

/// A dimension's POI region folder. Blocking I/O (see `RegionStorage`).
pub struct PoiStorage {
    storage: RegionStorage,
    dir: PathBuf,
}
impl PoiStorage {
    /// `world/dimensions/<ns>/<path>/poi`
    pub fn open(world: &Path, dimension: &str, sync: bool) -> Result<Self> {
        let dim = crate::normalize_id(dimension)?;
        let (ns, path) = dim.split_once(':').ok_or_else(|| invalid("malformed dimension id"))?;
        if path.split('/').any(|s| s == ".." || s == ".") {
            return Err(invalid("unsafe dimension id"));
        }
        let dir = world.join("dimensions").join(ns).join(path).join("poi");
        Ok(Self { storage: RegionStorage::new(dir.clone(), sync), dir })
    }
    pub fn directory(&self) -> &Path {
        &self.dir
    }
    /// Read a chunk column (`None` when the chunk has no POI record).
    pub fn read(&self, chunk_x: i32, chunk_z: i32) -> Result<Option<PoiChunk>> {
        self.storage.read(chunk_x, chunk_z)?.map(|c| PoiChunk::from_nbt(&c)).transpose()
    }
    pub fn write(&self, chunk_x: i32, chunk_z: i32, chunk: &PoiChunk) -> Result<()> {
        self.storage.write(chunk_x, chunk_z, &chunk.to_nbt())
    }
    /// All stored chunk coordinates, by scanning the region headers.
    pub fn chunks(&self) -> Result<Vec<(i32, i32)>> {
        let mut out = Vec::new();
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Error::Io(e)),
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("r.").and_then(|n| n.strip_suffix(".mca")) else { continue };
            let Some((rx, rz)) = rest.split_once('.') else { continue };
            let (Ok(rx), Ok(rz)) = (rx.parse::<i32>(), rz.parse::<i32>()) else { continue };
            let region = crate::RegionFile::open_read_only(e.path())?;
            for slot in region.occupied_slots() {
                out.push((rx * 32 + (slot & 31) as i32, rz * 32 + (slot >> 5) as i32));
            }
        }
        out.sort_unstable();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunk_roundtrip_and_emission_rules() {
        let mut c = PoiChunk::new();
        c.sections.insert(
            4,
            PoiSection {
                valid: true,
                records: vec![
                    PoiRecord { pos: [-1, 64, 3], poi_type: "minecraft:home".into(), free_tickets: 0 },
                    PoiRecord { pos: [0, 65, 0], poi_type: "minecraft:meeting".into(), free_tickets: 32 },
                ],
            },
        );
        c.sections.insert(-2, PoiSection::default());
        let nbt = c.to_nbt();
        let s = nbt.get_compound("Sections").unwrap();
        let sec = s.get_compound("4").unwrap();
        assert_eq!(sec.get("Valid"), Some(&Tag::Byte(1)));
        let recs = sec.get_list("Records").unwrap().as_compounds();
        assert!(!recs[0].contains_key("free_tickets"), "0 tickets omitted");
        assert_eq!(recs[1].get("free_tickets"), Some(&Tag::Int(32)));
        assert!(!s.get_compound("-2").unwrap().contains_key("Valid"), "Valid=false omitted");
        assert_eq!(PoiChunk::from_nbt(&nbt).unwrap(), c);
        assert!(c.validate().is_empty(), "{:?}", c.validate());
        assert_eq!(c.record_count(), 2);
    }
    #[test]
    fn validation_and_errors() {
        let mut c = PoiChunk::new();
        c.sections.insert(
            0,
            PoiSection {
                valid: true,
                records: vec![
                    PoiRecord { pos: [0, 40, 0], poi_type: "minecraft:home".into(), free_tickets: 5 },
                    PoiRecord { pos: [0, 40, 0], poi_type: "minecraft:nope".into(), free_tickets: 0 },
                ],
            },
        );
        let v = c.validate();
        assert!(v.iter().any(|m| m.contains("not in section")));
        assert!(v.iter().any(|m| m.contains("free_tickets")));
        assert!(v.iter().any(|m| m.contains("duplicate")));
        assert!(v.iter().any(|m| m.contains("unknown POI type")));
        let mut bad = Compound::new();
        bad.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
        let mut s = Compound::new();
        s.insert("x".into(), Tag::Compound(Compound::new()));
        bad.insert("Sections".into(), Tag::Compound(s));
        assert!(PoiChunk::from_nbt(&bad).is_err());
        let mut old = Compound::new();
        old.insert("DataVersion".into(), Tag::Int(1));
        assert!(matches!(PoiChunk::from_nbt(&old), Err(Error::Version(1))));
    }
    #[test]
    fn state_table() {
        let s = |n: &str| mc_data::BlockState::parse(n).unwrap();
        assert_eq!(poi_type_for_state(s("minecraft:red_bed[facing=north,part=head]")).unwrap().id, "minecraft:home");
        assert!(poi_type_for_state(s("minecraft:red_bed[facing=north,part=foot]")).is_none());
        assert_eq!(poi_type_for_state(s("minecraft:bell[attachment=floor]")).unwrap().max_tickets, 32);
        assert!(poi_type_for_state(s("minecraft:stone")).is_none());
        assert!(poi_type_for_state(s("minecraft:straw_bed[facing=north,occupied=false,part=head]")).is_none(), "straw bed is no POI");
    }
    #[test]
    fn storage_roundtrip() {
        let dir = std::env::temp_dir().join(format!("mcrs-poi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = PoiStorage::open(&dir, "minecraft:overworld", false).unwrap();
        std::fs::create_dir_all(st.directory()).unwrap();
        let mut c = PoiChunk::new();
        c.sections.insert(
            1,
            PoiSection {
                valid: true,
                records: vec![PoiRecord { pos: [3, 20, 5], poi_type: "minecraft:lodestone".into(), free_tickets: 0 }],
            },
        );
        st.write(-33, 40, &c).unwrap();
        assert_eq!(st.read(-33, 40).unwrap().unwrap(), c);
        assert_eq!(st.read(0, 0).unwrap(), None);
        assert_eq!(st.chunks().unwrap(), vec![(-33, 40)]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
