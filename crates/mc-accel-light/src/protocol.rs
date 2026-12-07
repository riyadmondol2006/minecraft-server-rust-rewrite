//! Record stream of one batch (Java → native, a `long[]`), and the result layout.
//!
//! Input records (first long = tag). Positions use vanilla's packed longs (`ChunkPos.pack`,
//! `BlockPos.asLong`, `SectionPos.asLong`):
//!
//! | tag | payload |
//! |---|---|
//! | `TAG_CHUNK_ABSENT` | chunk — `getChunkForLighting` is null |
//! | `TAG_CHUNK_KEEP` | chunk — still visible, mirror up to date |
//! | `TAG_CHUNK` | chunk, per section `header` + palette ids + storage longs, then (sky dimensions) 256 × `getLowestSourceY(x, z)` (index `x + 16 z`) |
//! | `TAG_BLOCK` | block pos, state id |
//! | `TAG_SOURCE_COLUMN` | block pos (x, z used), `getLowestSourceY` |
//! | `TAG_LAYER` | layer, section, `LAYER_ABSENT` / `LAYER_FILLED` + level / `LAYER_DATA` + 256 longs (2048 bytes, little endian) |
//! | `TAG_LIGHT_ON` | chunk, 0/1 |
//! | `TAG_SKY_TOP` | chunk, present 0/1, top section y |
//! | `TAG_LOWEST_Y` | `currentLowestY` |
//! | `TAG_PROPAGATE` | layer, #decrease, #increase, #nodes, decrease pairs, increase pairs, nodes |
//! | `TAG_CHUNK_FORGET` | chunk — drop it from the mirror (not readable by this batch) |
//!
//! Every chunk the batch may read must be named by one of the three chunk records before
//! `TAG_PROPAGATE`. Section header: `kind | bits << 8 | palette_len << 16 | data_len << 32`
//! with kind `SECTION_SINGLE`, `SECTION_INDIRECT` or `SECTION_DIRECT` (vanilla
//! `SimpleBitStorage` packing, values never span two longs).
//!
//! Output, per `TAG_PROPAGATE` in order: layer, processed queue entries, #written, #affected,
//! #written × (section, 256 longs of data), #affected × section.

use mc_light::LightLayer;
use mc_world::ChunkPos;

use crate::{Error, Result};

pub const TAG_CHUNK_ABSENT: i64 = 1;
pub const TAG_CHUNK_KEEP: i64 = 2;
pub const TAG_CHUNK: i64 = 3;
pub const TAG_BLOCK: i64 = 4;
pub const TAG_SOURCE_COLUMN: i64 = 5;
pub const TAG_LAYER: i64 = 6;
pub const TAG_LIGHT_ON: i64 = 7;
pub const TAG_SKY_TOP: i64 = 8;
pub const TAG_LOWEST_Y: i64 = 9;
pub const TAG_PROPAGATE: i64 = 10;
pub const TAG_CHUNK_FORGET: i64 = 11;

pub const LAYER_ABSENT: i64 = 0;
pub const LAYER_FILLED: i64 = 1;
pub const LAYER_DATA: i64 = 2;
/// Longs per 2048-byte light layer.
pub const LAYER_LONGS: usize = 256;

pub const SECTION_SINGLE: i64 = 0;
pub const SECTION_INDIRECT: i64 = 1;
pub const SECTION_DIRECT: i64 = 2;

/// Bounds-checked reader over the input stream.
pub struct Reader<'a> {
    data: &'a [i64],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [i64]) -> Self {
        Reader { data, pos: 0 }
    }
    pub fn done(&self) -> bool {
        self.pos >= self.data.len()
    }
    pub fn position(&self) -> usize {
        self.pos
    }
    pub fn read(&mut self) -> Result<i64> {
        let v = *self.data.get(self.pos).ok_or_else(|| Error::new("truncated record stream"))?;
        self.pos += 1;
        Ok(v)
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [i64]> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len()).ok_or_else(|| Error::new("truncated record stream"))?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    /// A non-negative count that fits in the remaining input.
    pub fn count(&mut self) -> Result<usize> {
        let v = self.read()?;
        usize::try_from(v).ok().filter(|&n| n <= self.data.len()).ok_or_else(|| Error::new(format!("invalid count {v}")))
    }
    pub fn chunk_pos(&mut self) -> Result<ChunkPos> {
        let v = self.read()?;
        Ok(ChunkPos::new(v as i32, (v >> 32) as i32))
    }
    pub fn layer(&mut self) -> Result<LightLayer> {
        match self.read()? {
            0 => Ok(LightLayer::Block),
            1 => Ok(LightLayer::Sky),
            v => Err(Error::new(format!("unknown light layer {v}"))),
        }
    }
}
