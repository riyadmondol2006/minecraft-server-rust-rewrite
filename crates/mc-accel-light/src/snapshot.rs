//! Decode a chunk's block states from Java's `PalettedContainer` data (palette ids + raw
//! `SimpleBitStorage` longs) into an `mc_world::Chunk` holding the server's own state ids.

use mc_world::palette::{BlockContainer, Storage};
use mc_world::{Chunk, ChunkPos};

use crate::protocol::{Reader, SECTION_DIRECT, SECTION_INDIRECT, SECTION_SINGLE};
use crate::{Error, Result};

const ENTRIES: usize = 4096;

pub(crate) fn decode(r: &mut Reader<'_>, pos: ChunkPos, min_y: i32, sections: usize, states: usize) -> Result<Chunk> {
    let mut chunk = Chunk::new(pos, min_y, (sections * 16) as u32, 0);
    let id = |v: i64| -> Result<u16> {
        if v >= 0 && (v as usize) < states { Ok(v as u16) } else { Err(Error::new(format!("block state id {v} outside the table"))) }
    };
    for section in &mut chunk.sections {
        let header = r.read()?;
        let kind = header & 0xFF;
        let bits = ((header >> 8) & 0xFF) as u32;
        let palette_len = ((header >> 16) & 0xFFFF) as usize;
        let data_len = ((header >> 32) & 0xFFFF_FFFF) as usize;
        let palette = r.take(palette_len)?;
        let data = r.take(data_len)?;
        section.blocks = match kind {
            SECTION_SINGLE => {
                if palette_len != 1 || data_len != 0 {
                    return Err(Error::new("invalid single-value section"));
                }
                BlockContainer::new(id(palette[0])?)
            }
            SECTION_INDIRECT => {
                if !(1..=8).contains(&bits) || palette_len == 0 || palette_len > 1 << bits || data_len != longs(bits) {
                    return Err(Error::new(format!("invalid indirect section: {bits} bits, palette {palette_len}, {data_len} longs")));
                }
                // Pad the palette to 2^bits so every stored index is valid (the padding is
                // never referenced by data that came from a vanilla container).
                let mut ids = Vec::with_capacity(1 << bits);
                for &v in palette {
                    ids.push(id(v)?);
                }
                ids.resize(1 << bits, 0);
                let data = data.iter().map(|&w| w as u64).collect::<Vec<_>>().into_boxed_slice();
                BlockContainer::from_raw(Storage::Indirect { bits: bits as u8, palette: ids, data })
            }
            SECTION_DIRECT => {
                if !(1..=16).contains(&bits) || palette_len != 0 || data_len != longs(bits) {
                    return Err(Error::new(format!("invalid direct section: {bits} bits, {data_len} longs")));
                }
                let per_long = 64 / bits as usize;
                let mask = (1u64 << bits) - 1;
                for i in 0..ENTRIES {
                    let v = ((data[i / per_long] as u64) >> ((i % per_long) * bits as usize)) & mask;
                    id(v as i64)?;
                }
                let data = data.iter().map(|&w| w as u64).collect::<Vec<_>>().into_boxed_slice();
                BlockContainer::from_raw(Storage::Direct { bits: bits as u8, data })
            }
            _ => return Err(Error::new(format!("unknown section kind {kind}"))),
        };
    }
    Ok(chunk)
}

fn longs(bits: u32) -> usize {
    ENTRIES.div_ceil(64 / bits as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Reader;

    #[test]
    fn indirect_and_direct_sections() {
        // section 0: indirect 4 bits, palette [5, 7], index 1 at block 0; section 1: direct
        let mut input = vec![1 | 4 << 8 | 2 << 16 | 256 << 32, 5, 7];
        let mut data = vec![0i64; 256];
        data[0] = 1;
        input.extend_from_slice(&data);
        input.push(2 | 5 << 8 | (longs(5) as i64) << 32);
        let mut direct = vec![0i64; longs(5)];
        direct[0] = 9 << 5; // block 1 = 9
        input.extend_from_slice(&direct);
        let mut r = Reader::new(&input);
        let c = decode(&mut r, ChunkPos::new(0, 0), 0, 2, 20).unwrap();
        assert!(r.done());
        assert_eq!(c.sections[0].blocks.get(0, 0, 0), 7);
        assert_eq!(c.sections[0].blocks.get(1, 0, 0), 5);
        assert_eq!(c.sections[1].blocks.get(1, 0, 0), 9);
    }

    #[test]
    fn rejects_bad_sections() {
        for input in [
            vec![1 << 16, 99],                         // id outside the table
            vec![1 | 4 << 8 | 17 << 16 | 256 << 32],   // palette larger than 2^bits
            vec![2 | 5 << 8 | 1 << 16],                // direct with a palette
            vec![7],                                   // unknown kind
            vec![1 | 4 << 8 | 1 << 16 | 256 << 32, 0], // truncated data
        ] {
            let mut r = Reader::new(&input);
            assert!(decode(&mut r, ChunkPos::new(0, 0), 0, 1, 20).is_err(), "{input:?}");
        }
        // direct value outside the table
        let mut input = vec![2 | 5 << 8 | (longs(5) as i64) << 32];
        let mut direct = vec![0i64; longs(5)];
        direct[3] = 31;
        input.extend_from_slice(&direct);
        assert!(decode(&mut Reader::new(&input), ChunkPos::new(0, 0), 0, 1, 20).is_err());
    }
}
