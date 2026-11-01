//! Core world data structures shared by world generation, storage, simulation and networking.

pub mod chunk;
pub mod heightmap;
pub mod light;
pub mod palette;
pub mod pos;

pub use chunk::{Chunk, ChunkSection, ChunkStatus};
pub use heightmap::{Heightmap, HeightmapType};
pub use light::LightNibbles;
pub use palette::{BiomeContainer, BlockContainer, PalettedContainer};
pub use pos::{BlockPos, ChunkPos, SectionPos};

/// Varint helpers needed for palette network encoding (no dependency on mc-protocol).
pub mod varint {
    pub fn write(out: &mut Vec<u8>, mut v: i32) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v = ((v as u32) >> 7) as i32;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    pub fn len(v: i32) -> usize {
        let v = v as u32;
        match v {
            0..=0x7F => 1,
            0x80..=0x3FFF => 2,
            0x4000..=0x1F_FFFF => 3,
            0x20_0000..=0x0FFF_FFFF => 4,
            _ => 5,
        }
    }
    /// Returns (value, bytes consumed).
    pub fn read(buf: &[u8]) -> Option<(i32, usize)> {
        let mut v: u32 = 0;
        for i in 0..5 {
            let b = *buf.get(i)?;
            v |= ((b & 0x7F) as u32) << (7 * i);
            if b & 0x80 == 0 {
                return Some((v as i32, i + 1));
            }
        }
        None
    }
}
