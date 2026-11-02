//! mc-light integration (crates/mc-light/README.md "Integrating into mc-server"): the chunk
//! getter over a level's chunks, saved light ⇄ chunk records (including the light-only sections
//! one below and one above the world), and the packet form.

use std::collections::HashMap;

use mc_anvil::ChunkData;
use mc_light::{DataLayer, LevelLight, LightPacketData, SavedSection};
use mc_nbt::{Compound, List, Tag};
use mc_protocol::packets::play::LightData;
use mc_protocol::types::BitSet;
use mc_world::{Chunk, ChunkPos, LightNibbles};

use crate::chunk::Entry;
use crate::game::level::LoadedChunk;

/// Chunks the light engine may read: full chunks of the level and pipeline chunks at
/// `initialize_light` or later (vanilla: status ≥ `features` with the light engine attached).
pub struct LightView<'a> {
    pub full: &'a HashMap<ChunkPos, LoadedChunk>,
    pub entries: &'a crate::chunk::PosMap<Entry>,
}

impl mc_light::LightChunkGetter for LightView<'_> {
    #[inline]
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&Chunk> {
        let p = ChunkPos::new(x, z);
        if let Some(c) = self.full.get(&p) {
            return Some(&c.data.chunk);
        }
        self.entries.get(&p).and_then(|e| e.lit.as_deref()).map(|d| &d.chunk)
    }
}

/// The stored light of a record: in-world sections from `ChunkSection::{block,sky}_light`,
/// the outer ones from the raw `sections` list (mc-anvil keeps them there).
pub fn stored_light(data: &ChunkData) -> Vec<(i32, Option<DataLayer>, Option<DataLayer>)> {
    let base = data.chunk.min_section_y();
    let mut out: Vec<(i32, Option<DataLayer>, Option<DataLayer>)> = data
        .chunk
        .sections
        .iter()
        .enumerate()
        .map(|(i, s)| {
            (
                base + i as i32,
                s.block_light.as_ref().and_then(|l| DataLayer::from_slice(&l.0[..])),
                s.sky_light.as_ref().and_then(|l| DataLayer::from_slice(&l.0[..])),
            )
        })
        .collect();
    let n = data.chunk.sections.len() as i32;
    if let Some(Tag::List(List::Compound(list))) = data.raw_extra.get("sections") {
        for s in list {
            let Some(y) = s.get("Y").and_then(|v| v.as_i32()) else { continue };
            if y >= base && y < base + n {
                continue;
            }
            let layer = |k: &str| match s.get(k) {
                Some(Tag::ByteArray(b)) if b.len() == 2048 => {
                    let bytes: Vec<u8> = b.iter().map(|&v| v as u8).collect();
                    DataLayer::from_slice(&bytes)
                }
                _ => None,
            };
            out.push((y, layer("BlockLight"), layer("SkyLight")));
        }
    }
    out
}

/// Drop the light copies of a chunk's sections (the engine owns the light).
pub fn strip_section_light(chunk: &mut Chunk) {
    for s in &mut chunk.sections {
        s.sky_light = None;
        s.block_light = None;
    }
}

/// Write the light vanilla saves (`SerializableChunkData.copyOf`) into a record: in-world layers
/// into the sections, the outer ones as `{Y, BlockLight?, SkyLight?}` compounds.
pub fn apply_saved_light(data: &mut ChunkData, saved: Vec<SavedSection>, lit: bool) {
    let base = data.chunk.min_section_y();
    let n = data.chunk.sections.len() as i32;
    strip_section_light(&mut data.chunk);
    let mut outer: Vec<SavedSection> = Vec::new();
    for s in saved {
        let i = s.y - base;
        if i >= 0 && i < n {
            let sec = &mut data.chunk.sections[i as usize];
            sec.block_light = s.block_light.map(LightNibbles);
            sec.sky_light = s.sky_light.map(LightNibbles);
        } else {
            outer.push(s);
        }
    }
    let mut list: Vec<Compound> = match data.raw_extra.get("sections") {
        Some(Tag::List(List::Compound(l))) => l.clone(),
        _ => Vec::new(),
    };
    // outer sections: replace whatever was stored
    list.retain(|s| s.get("Y").and_then(|v| v.as_i32()).is_none_or(|y| y >= base && y < base + n));
    for s in outer {
        let mut c = Compound::new();
        if let Some(b) = s.block_light {
            c.insert("BlockLight".into(), Tag::ByteArray(b.iter().map(|&v| v as i8).collect()));
        }
        if let Some(b) = s.sky_light {
            c.insert("SkyLight".into(), Tag::ByteArray(b.iter().map(|&v| v as i8).collect()));
        }
        c.insert("Y".into(), Tag::Byte(s.y as i8));
        list.push(c);
    }
    list.sort_by_key(|s| s.get("Y").and_then(|v| v.as_i32()).unwrap_or(0));
    data.raw_extra.insert("sections".into(), Tag::List(if list.is_empty() { List::Empty } else { List::Compound(list) }));
    data.chunk.is_light_on = lit;
}

pub fn packet_light(p: LightPacketData) -> LightData {
    LightData {
        sky_y_mask: BitSet(p.sky_y_mask),
        block_y_mask: BitSet(p.block_y_mask),
        empty_sky_y_mask: BitSet(p.empty_sky_y_mask),
        empty_block_y_mask: BitSet(p.empty_block_y_mask),
        sky_updates: p.sky_updates,
        block_updates: p.block_updates,
    }
}

/// `LevelLight` for a dimension type.
pub fn engine_for(min_y: i32, height: u32, has_skylight: bool) -> LevelLight {
    LevelLight::new(min_y, height, has_skylight)
}
