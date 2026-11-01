use crate::{Result, check_version, invalid};
use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};
use mc_world::{
    Chunk, ChunkPos, ChunkStatus, Heightmap, HeightmapType, LightNibbles, PalettedContainer,
};
/// Implement with the world's dynamic registry; IDs must match configuration registry order.
pub trait BiomeMap {
    fn id(&self, name: &str) -> Option<u16>;
    fn name(&self, id: u16) -> Option<&str>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
impl BiomeMap for Vec<String> {
    fn id(&self, name: &str) -> Option<u16> {
        self.iter()
            .position(|n| n == name)
            .and_then(|n| n.try_into().ok())
    }
    fn name(&self, id: u16) -> Option<&str> {
        self.get(id as usize).map(String::as_str)
    }
    fn len(&self) -> usize {
        Vec::len(self)
    }
}
/// Raw fields include structures, carving masks, postprocessing, entities, and unknown keys.
#[derive(Clone, Debug)]
pub struct ChunkData {
    pub chunk: Chunk,
    pub block_entities: Vec<Compound>,
    pub block_ticks: List,
    pub fluid_ticks: List,
    pub raw_extra: Compound,
}
fn int(c: &Compound, k: &str) -> Result<i32> {
    match c.get(k) {
        Some(Tag::Int(v)) => Ok(*v),
        _ => Err(invalid(format!("missing/int {k}"))),
    }
}
fn text<'a>(c: &'a Compound, k: &str) -> Result<&'a str> {
    match c.get(k) {
        Some(Tag::String(v)) => Ok(v),
        _ => Err(invalid(format!("missing/string {k}"))),
    }
}
fn compound<'a>(c: &'a Compound, k: &str) -> Result<&'a Compound> {
    match c.get(k) {
        Some(Tag::Compound(v)) => Ok(v),
        _ => Err(invalid(format!("missing/compound {k}"))),
    }
}
fn list(c: &Compound, k: &str) -> Result<List> {
    match c.get(k) {
        Some(Tag::List(v)) => Ok(v.clone()),
        None => Ok(List::Empty),
        _ => Err(invalid(format!("invalid list {k}"))),
    }
}
fn palette<const A: u32>(c: &Compound, ids: Vec<u16>, size: usize) -> Result<PalettedContainer<A>> {
    let n = ids.len();
    if n == 0 || n > PalettedContainer::<A>::ENTRIES {
        return Err(invalid("invalid palette size"));
    }
    let data = match c.get("data") {
        Some(Tag::LongArray(v)) => Some(v.as_slice()),
        None => None,
        _ => return Err(invalid("invalid palette data")),
    };
    if n > 1 {
        let bits =
            ((usize::BITS - (n - 1).leading_zeros()) as usize).max(if A == 4 { 4 } else { 1 });
        let per = 64 / bits;
        let d = data.ok_or_else(|| invalid("missing palette data"))?;
        if d.len() != PalettedContainer::<A>::ENTRIES.div_ceil(per) {
            return Err(invalid("invalid packed data length"));
        }
        for i in 0..PalettedContainer::<A>::ENTRIES {
            if (((d[i / per] as u64) >> ((i % per) * bits)) & ((1 << bits) - 1)) as usize >= n {
                return Err(invalid("palette index out of bounds"));
            }
        }
    }
    Ok(PalettedContainer::from_disk(&ids, data, size))
}
fn light(c: &Compound, k: &str) -> Result<Option<LightNibbles>> {
    match c.get(k) {
        None => Ok(None),
        Some(Tag::ByteArray(v)) if v.len() == 2048 => {
            let mut a = Box::new([0; 2048]);
            for (o, &i) in a.iter_mut().zip(v) {
                *o = i as u8;
            }
            Ok(Some(LightNibbles(a)))
        }
        _ => Err(invalid(format!("invalid {k}"))),
    }
}
impl ChunkData {
    /// Dimension geometry is supplied by dimension_type; extra light-only sections remain raw.
    pub fn from_nbt(raw: Compound, min_y: i32, height: u32, biomes: &dyn BiomeMap) -> Result<Self> {
        check_version(&raw)?;
        if height == 0
            || height > 4096
            || !height.is_multiple_of(16)
            || min_y % 16 != 0
            || min_y.checked_add(height as i32).is_none()
            || biomes.is_empty()
            || biomes.len() > 65536
        {
            return Err(invalid("invalid dimension geometry/biomes"));
        }
        let mut chunk = Chunk::new(
            ChunkPos::new(int(&raw, "xPos")?, int(&raw, "zPos")?),
            min_y,
            height,
            0,
        );
        chunk.status = ChunkStatus::from_name(text(&raw, "Status")?).ok_or_else(|| {
            invalid(format!(
                "unknown chunk Status {}",
                text(&raw, "Status").unwrap_or("?")
            ))
        })?;
        if let Some(Tag::Long(v)) = raw.get("LastUpdate") {
            chunk.last_update = *v;
        }
        if let Some(Tag::Long(v)) = raw.get("InhabitedTime") {
            chunk.inhabited_time = *v;
        }
        chunk.is_light_on = matches!(raw.get("isLightOn"),Some(Tag::Byte(v)) if *v!=0);
        let sections = list(&raw, "sections")?;
        let mut seen = std::collections::BTreeSet::new();
        for s in sections.as_compounds() {
            let y = match s.get("Y") {
                Some(Tag::Byte(v)) => *v as i32,
                _ => return Err(invalid("invalid section Y")),
            };
            if !seen.insert(y) {
                return Err(invalid("duplicate section Y"));
            }
            let index = y - (min_y >> 4);
            if index < 0 || index as usize >= chunk.sections.len() {
                continue;
            }
            let section = &mut chunk.sections[index as usize];
            if s.contains_key("block_states") {
                let c = compound(s, "block_states")?;
                let p = match c.get("palette") {
                    Some(Tag::List(v)) => v,
                    _ => return Err(invalid("invalid block palette")),
                };
                let mut ids = Vec::new();
                for mut state in p.iter() {
                    // vanilla: BlockState.CODEC; NbtOps wraps mixed list scalars in {"": value}.
                    if let Tag::Compound(ref c) = state
                        && let Some(v) = c.get("")
                    {
                        state = v.clone();
                    }
                    let block = match &state {
                        Tag::String(name) => mc_data::Block::from_name(name)
                            .ok_or_else(|| invalid("unknown block"))?,
                        Tag::Compound(c) => mc_data::Block::from_name(text(c, "id")?)
                            .ok_or_else(|| invalid("unknown block"))?,
                        _ => return Err(invalid("invalid block state")),
                    };
                    let mut props = Vec::new();
                    if let Tag::Compound(c) = &state
                        && let Some(Tag::Compound(p)) = c.get("properties")
                    {
                        for (k, v) in p {
                            if let Tag::String(v) = v {
                                props.push((k.as_str(), v.as_str()));
                            } else {
                                return Err(invalid("invalid block property"));
                            }
                        }
                    }
                    ids.push(
                        BlockState::from_properties(block, props)
                            .ok_or_else(|| invalid("invalid block properties"))?
                            .0,
                    );
                }
                section.blocks = palette(c, ids, BlockState::COUNT)?;
            }
            if s.contains_key("biomes") {
                let c = compound(s, "biomes")?;
                let p = match c.get("palette") {
                    Some(Tag::List(List::String(v))) => v,
                    _ => return Err(invalid("invalid biome palette")),
                };
                let ids = p
                    .iter()
                    .map(|name| {
                        biomes
                            .id(name)
                            .ok_or_else(|| invalid(format!("unknown biome {name}")))
                    })
                    .collect::<Result<Vec<_>>>()?;
                section.biomes = palette(c, ids, biomes.len())?;
            }
            section.sky_light = light(s, "SkyLight")?;
            section.block_light = light(s, "BlockLight")?;
            section.recount();
        }
        if let Some(Tag::Compound(maps)) = raw.get("Heightmaps") {
            for (key, v) in maps {
                if let (Some(kind), Tag::LongArray(data)) = (HeightmapType::from_key(key), v) {
                    chunk.heightmaps.push(
                        Heightmap::from_longs(kind, data, height)
                            .ok_or_else(|| invalid("invalid heightmap length"))?,
                    );
                }
            }
        }
        let block_entities = list(&raw, "block_entities")?.as_compounds().to_vec();
        let block_ticks = list(&raw, "block_ticks")?;
        let fluid_ticks = list(&raw, "fluid_ticks")?;
        Ok(Self {
            chunk,
            block_entities,
            block_ticks,
            fluid_ticks,
            raw_extra: raw,
        })
    }
    pub fn to_nbt(&self, biomes: &dyn BiomeMap) -> Result<Compound> {
        let mut out = self.raw_extra.clone();
        let c = &self.chunk;
        out.insert("DataVersion".into(), Tag::Int(crate::DATA_VERSION));
        out.insert("xPos".into(), Tag::Int(c.pos.x));
        out.insert("zPos".into(), Tag::Int(c.pos.z));
        out.insert("yPos".into(), Tag::Int(c.min_section_y()));
        out.insert("Status".into(), Tag::String(c.status.name().into()));
        out.insert("LastUpdate".into(), Tag::Long(c.last_update));
        out.insert("InhabitedTime".into(), Tag::Long(c.inhabited_time));
        out.insert("isLightOn".into(), Tag::Byte(c.is_light_on as i8));
        let mut sections = list(&out, "sections")?.as_compounds().to_vec();
        for (i, s) in c.sections.iter().enumerate() {
            let y = c.min_section_y() + i as i32;
            let y = i8::try_from(y).map_err(|_| invalid("section Y exceeds byte"))?;
            let existing = sections
                .iter()
                .position(|s| s.get("Y") == Some(&Tag::Byte(y)));
            let mut raw = existing.map(|i| sections[i].clone()).unwrap_or_default();
            raw.insert("Y".into(), Tag::Byte(y));
            let (p, data) = s.blocks.to_disk();
            let states = p
                .into_iter()
                .map(|id| {
                    if id as usize >= BlockState::COUNT {
                        return Err(invalid("invalid block id"));
                    }
                    let b = BlockState(id);
                    if b == b.block().default_state() {
                        return Ok(Tag::String(b.block().name().into()));
                    }
                    let mut state = Compound::new();
                    state.insert("id".into(), Tag::String(b.block().name().into()));
                    let props: Compound = b
                        .properties()
                        .map(|(k, v)| (k.into(), Tag::String(v.into())))
                        .collect();
                    if !props.is_empty() {
                        state.insert("properties".into(), Tag::Compound(props));
                    }
                    Ok(Tag::Compound(state))
                })
                .collect::<Result<Vec<_>>>()?;
            let mut blocks = raw
                .get("block_states")
                .and_then(|t| {
                    if let Tag::Compound(c) = t {
                        Some(c.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            blocks.insert("palette".into(), Tag::List(List::from_tags(states)));
            if let Some(d) = data {
                blocks.insert("data".into(), Tag::LongArray(d));
            } else {
                blocks.shift_remove("data");
            }
            raw.insert("block_states".into(), Tag::Compound(blocks));
            let (p, data) = s.biomes.to_disk();
            let names = p
                .into_iter()
                .map(|id| {
                    biomes
                        .name(id)
                        .map(str::to_owned)
                        .ok_or_else(|| invalid("invalid biome id"))
                })
                .collect::<Result<Vec<_>>>()?;
            let mut b = raw
                .get("biomes")
                .and_then(|t| {
                    if let Tag::Compound(c) = t {
                        Some(c.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            b.insert("palette".into(), Tag::List(List::String(names)));
            if let Some(d) = data {
                b.insert("data".into(), Tag::LongArray(d));
            } else {
                b.shift_remove("data");
            }
            raw.insert("biomes".into(), Tag::Compound(b));
            for (key, value) in [("SkyLight", &s.sky_light), ("BlockLight", &s.block_light)] {
                if let Some(v) = value {
                    raw.insert(
                        key.into(),
                        Tag::ByteArray(v.0.iter().map(|&b| b as i8).collect()),
                    );
                } else {
                    raw.shift_remove(key);
                }
            }
            if let Some(i) = existing {
                sections[i] = raw;
            } else {
                sections.push(raw);
            }
        }
        out.insert("sections".into(), Tag::List(List::Compound(sections)));
        let mut maps = out
            .get("Heightmaps")
            .and_then(|t| {
                if let Tag::Compound(c) = t {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();
        for hm in &c.heightmaps {
            maps.insert(
                hm.kind.key().into(),
                Tag::LongArray(hm.to_longs(c.height())),
            );
        }
        out.insert("Heightmaps".into(), Tag::Compound(maps));
        out.insert(
            "block_entities".into(),
            Tag::List(List::Compound(self.block_entities.clone())),
        );
        out.insert("block_ticks".into(), Tag::List(self.block_ticks.clone()));
        out.insert("fluid_ticks".into(), Tag::List(self.fluid_ticks.clone()));
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_palette_unknown_data_and_version() {
        let biomes = vec!["minecraft:plains".into()];
        let chunk = Chunk::new(ChunkPos::new(-2, 5), -64, 384, 0);
        let mut raw = Compound::new();
        raw.insert("future_key".into(), Tag::String("retained".into()));
        let mut data = ChunkData {
            chunk,
            block_entities: vec![],
            block_ticks: List::Empty,
            fluid_ticks: List::Empty,
            raw_extra: raw,
        };
        data.chunk.status = ChunkStatus::Full;
        data.chunk.set_block(
            1,
            0,
            2,
            BlockState::parse("minecraft:oak_stairs[facing=east]").unwrap(),
        );
        let raw = data.to_nbt(&biomes).unwrap();
        let back = ChunkData::from_nbt(raw.clone(), -64, 384, &biomes).unwrap();
        assert_eq!(back.raw_extra["future_key"], Tag::String("retained".into()));
        for (a, b) in data.chunk.sections.iter().zip(&back.chunk.sections) {
            assert_eq!(a.blocks.to_values(), b.blocks.to_values());
            assert_eq!(a.biomes.to_values(), b.biomes.to_values());
        }
        let mut older = raw.clone();
        older.insert("DataVersion".into(), Tag::Int(1));
        assert!(matches!(
            ChunkData::from_nbt(older, -64, 384, &biomes),
            Err(crate::Error::Version(1))
        ));
        let mut bad = raw;
        if let Some(Tag::List(List::Compound(sections))) = bad.get_mut("sections")
            && let Some(Tag::Compound(p)) = sections[0].get_mut("block_states")
        {
            p.insert("palette".into(), Tag::List(List::Empty));
        }
        assert!(ChunkData::from_nbt(bad, -64, 384, &biomes).is_err());
    }
}
