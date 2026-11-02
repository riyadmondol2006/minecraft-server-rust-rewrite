//! Client-side world model for persona bots: decodes chunk sections from
//! `level_chunk_with_light`, keeps full block data for chunks near the bot's home/position and a
//! compact surface summary (top motion-blocking block per column) for every other chunk in view,
//! applies block updates, and holds the block tags sent during configuration. Memory stays
//! bounded at large view distances (a surface summary is 1 KiB per chunk).

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use mc_data::BlockState;
use mc_data::properties::Aabb;
use mc_protocol::codec::Reader;

/// One decoded paletted container, kept as received (compact).
#[derive(Clone, Debug)]
enum Container {
    Single(u16),
    /// `palette` empty = direct (values are global ids).
    Packed {
        bits: u8,
        palette: Vec<u16>,
        data: Vec<u64>,
    },
    /// Expanded on first write.
    Full(Box<[u16]>),
}

impl Container {
    fn get(&self, i: usize) -> u16 {
        match self {
            Container::Single(v) => *v,
            Container::Packed { bits, palette, data } => {
                let per = 64 / *bits as usize;
                let w = data.get(i / per).copied().unwrap_or(0);
                let v = ((w >> ((i % per) * *bits as usize)) & ((1u64 << *bits) - 1)) as u16;
                if palette.is_empty() { v } else { palette.get(v as usize).copied().unwrap_or(0) }
            }
            Container::Full(v) => v[i],
        }
    }
    fn set(&mut self, i: usize, v: u16) {
        if let Container::Full(a) = self {
            a[i] = v;
            return;
        }
        let mut a = vec![0u16; 4096].into_boxed_slice();
        for (j, slot) in a.iter_mut().enumerate() {
            *slot = self.get(j);
        }
        a[i] = v;
        *self = Container::Full(a);
    }
    fn is_single_air(&self) -> bool {
        matches!(self, Container::Single(v) if BlockState(*v).is_air())
    }
}

/// vanilla `PalettedContainer` network form: bits byte, palette (by strategy), packed longs.
fn read_container(r: &mut Reader<'_>, entries: usize, blocks: bool) -> Result<Container> {
    let bits = r.u8()?;
    if bits == 0 {
        let v = r.varint()?;
        return Ok(Container::Single(v.clamp(0, u16::MAX as i32) as u16));
    }
    if bits > 32 {
        bail!("bad palette bits {bits}");
    }
    let indirect = if blocks { bits <= 8 } else { bits <= 3 };
    let mut palette = Vec::new();
    if indirect {
        let n = r.varint()?;
        if !(0..=4096).contains(&n) {
            bail!("bad palette length {n}");
        }
        for _ in 0..n {
            palette.push(r.varint()?.clamp(0, u16::MAX as i32) as u16);
        }
    }
    let per = 64 / bits as usize;
    let longs = entries.div_ceil(per);
    let mut data = Vec::with_capacity(longs);
    for _ in 0..longs {
        data.push(r.i64()? as u64);
    }
    Ok(Container::Packed { bits, palette, data })
}

#[derive(Clone, Debug)]
struct Column {
    /// Full block sections (None = only the surface summary is kept).
    sections: Option<Vec<Container>>,
    /// Per column (x + z*16): y of the top motion-blocking block (i32::MIN = none) and its state.
    top_y: Box<[i16; 256]>,
    top_state: Box<[u16; 256]>,
}

pub struct ClientWorld {
    pub min_y: i32,
    pub height: i32,
    cols: HashMap<(i32, i32), Column>,
    /// Chunks whose full data is kept: within `full_radius` of one of `anchors`.
    pub full_radius: i32,
    pub anchors: Vec<(i32, i32)>,
    /// Block tags (`minecraft:block` registry) from configuration `update_tags`.
    pub block_tags: HashMap<String, HashSet<u16>>,
    pub chunks_decoded: u64,
    pub decode_errors: u64,
}

/// Blocks (or fluids) that stop motion — vanilla `Heightmap.Types.MOTION_BLOCKING`.
pub fn motion_blocking(s: BlockState) -> bool {
    !s.collision_shapes().is_empty() || s.has_fluid()
}

impl ClientWorld {
    pub fn new() -> Self {
        ClientWorld {
            min_y: -64,
            height: 384,
            cols: HashMap::new(),
            full_radius: 3,
            anchors: Vec::new(),
            block_tags: HashMap::new(),
            chunks_decoded: 0,
            decode_errors: 0,
        }
    }

    pub fn clear(&mut self) {
        self.cols.clear();
    }

    pub fn set_dimension(&mut self, dimension: &str) {
        let (min_y, h) = match dimension {
            "minecraft:the_nether" | "minecraft:the_end" => (0, 256),
            _ => (-64, 384),
        };
        self.min_y = min_y;
        self.height = h;
        self.cols.clear();
    }

    pub fn loaded(&self, cx: i32, cz: i32) -> bool {
        self.cols.contains_key(&(cx, cz))
    }

    pub fn has_full(&self, cx: i32, cz: i32) -> bool {
        self.cols.get(&(cx, cz)).is_some_and(|c| c.sections.is_some())
    }

    fn wants_full(&self, cx: i32, cz: i32) -> bool {
        self.anchors.iter().any(|&(ax, az)| (cx - ax).abs() <= self.full_radius && (cz - az).abs() <= self.full_radius)
    }

    /// Decode the section data of a chunk packet.
    pub fn load_chunk(&mut self, cx: i32, cz: i32, data: &[u8]) {
        match self.decode(cx, cz, data) {
            Ok(col) => {
                self.chunks_decoded += 1;
                self.cols.insert((cx, cz), col);
            }
            Err(_) => self.decode_errors += 1,
        }
    }

    fn decode(&self, cx: i32, cz: i32, data: &[u8]) -> Result<Column> {
        let n = (self.height / 16) as usize;
        let mut r = Reader::new(data);
        let mut secs = Vec::with_capacity(n);
        for _ in 0..n {
            let _non_empty = r.i16()?;
            let _fluids = r.i16()?;
            secs.push(read_container(&mut r, 4096, true)?);
            let _biomes = read_container(&mut r, 64, false)?;
        }
        let mut top_y = Box::new([i16::MIN; 256]);
        let mut top_state = Box::new([0u16; 256]);
        for (i, (ty, ts)) in top_y.iter_mut().zip(top_state.iter_mut()).enumerate() {
            let (x, z) = (i & 15, i >> 4);
            'col: for (si, s) in secs.iter().enumerate().rev() {
                if s.is_single_air() {
                    continue;
                }
                for y in (0..16).rev() {
                    let v = s.get((y << 8) | (z << 4) | x);
                    if motion_blocking(BlockState(v)) {
                        *ty = (self.min_y + si as i32 * 16 + y as i32) as i16;
                        *ts = v;
                        break 'col;
                    }
                }
            }
        }
        let sections = self.wants_full(cx, cz).then_some(secs);
        Ok(Column { sections, top_y, top_state })
    }

    pub fn unload_chunk(&mut self, cx: i32, cz: i32) {
        self.cols.remove(&(cx, cz));
    }

    /// Exact state if full data is kept; `None` if the chunk is not loaded or only summarized.
    pub fn exact(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let c = self.cols.get(&(x >> 4, z >> 4))?;
        let secs = c.sections.as_ref()?;
        let ry = y - self.min_y;
        if ry < 0 || ry >= self.height {
            return Some(BlockState::AIR);
        }
        let s = secs.get((ry >> 4) as usize)?;
        Some(BlockState(s.get((((ry & 15) as usize) << 8) | (((z & 15) as usize) << 4) | (x & 15) as usize)))
    }

    /// Best knowledge of a block: exact state, or from the surface summary (below the top =
    /// stone, the top block itself, above = air). `None` = chunk not loaded (treat as solid).
    pub fn block(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let c = self.cols.get(&(x >> 4, z >> 4))?;
        if let Some(secs) = &c.sections {
            let ry = y - self.min_y;
            if ry < 0 || ry >= self.height {
                return Some(BlockState::AIR);
            }
            let s = secs.get((ry >> 4) as usize)?;
            return Some(BlockState(s.get((((ry & 15) as usize) << 8) | (((z & 15) as usize) << 4) | (x & 15) as usize)));
        }
        let i = ((z & 15) as usize) << 4 | (x & 15) as usize;
        let ty = c.top_y[i] as i32;
        Some(if y > ty || c.top_y[i] == i16::MIN {
            BlockState::AIR
        } else if y == ty {
            BlockState(c.top_state[i])
        } else {
            stone()
        })
    }

    /// Top motion-blocking block of a column: (y, state).
    pub fn top(&self, x: i32, z: i32) -> Option<(i32, BlockState)> {
        let c = self.cols.get(&(x >> 4, z >> 4))?;
        let i = ((z & 15) as usize) << 4 | (x & 15) as usize;
        (c.top_y[i] != i16::MIN).then(|| (c.top_y[i] as i32, BlockState(c.top_state[i])))
    }

    pub fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        let min_y = self.min_y;
        let height = self.height;
        let Some(c) = self.cols.get_mut(&(x >> 4, z >> 4)) else { return };
        let ry = y - min_y;
        if ry < 0 || ry >= height {
            return;
        }
        if let Some(secs) = &mut c.sections
            && let Some(s) = secs.get_mut((ry >> 4) as usize)
        {
            s.set((((ry & 15) as usize) << 8) | (((z & 15) as usize) << 4) | (x & 15) as usize, state);
        }
        // keep the surface summary consistent
        let i = ((z & 15) as usize) << 4 | (x & 15) as usize;
        let ty = c.top_y[i] as i32;
        let st = BlockState(state);
        if c.top_y[i] == i16::MIN || y > ty {
            if motion_blocking(st) {
                c.top_y[i] = y as i16;
                c.top_state[i] = state;
            }
        } else if y == ty {
            if motion_blocking(st) {
                c.top_state[i] = state;
            } else if let Some(secs) = &c.sections {
                // rescan downwards
                c.top_y[i] = i16::MIN;
                for yy in (min_y..y).rev() {
                    let r2 = yy - min_y;
                    let v = secs[(r2 >> 4) as usize].get((((r2 & 15) as usize) << 8) | (((z & 15) as usize) << 4) | (x & 15) as usize);
                    if motion_blocking(BlockState(v)) {
                        c.top_y[i] = yy as i16;
                        c.top_state[i] = v;
                        break;
                    }
                }
            } else {
                c.top_y[i] = (y - 1) as i16;
                c.top_state[i] = stone().0;
            }
        }
    }

    /// Collision boxes (world coordinates) of every block overlapping `bb`. Unloaded chunks are
    /// solid, like the vanilla client's "chunk not loaded" wall.
    pub fn collisions(&self, bb: &Aabb, out: &mut Vec<Aabb>) {
        out.clear();
        let x0 = (bb.min[0] - 1e-7).floor() as i32;
        let y0 = (bb.min[1] - 1e-7).floor() as i32 - 1; // fences etc. extend 0.5 above their cell
        let z0 = (bb.min[2] - 1e-7).floor() as i32;
        let x1 = (bb.max[0] + 1e-7).floor() as i32;
        let y1 = (bb.max[1] + 1e-7).floor() as i32;
        let z1 = (bb.max[2] + 1e-7).floor() as i32;
        for x in x0..=x1 {
            for z in z0..=z1 {
                for y in y0..=y1 {
                    let Some(s) = self.block(x, y, z) else {
                        out.push(Aabb { min: [x as f64, y as f64, z as f64], max: [x as f64 + 1.0, y as f64 + 1.0, z as f64 + 1.0] });
                        continue;
                    };
                    for b in s.collision_shapes_at(x, y, z) {
                        let w = Aabb {
                            min: [b.min[0] + x as f64, b.min[1] + y as f64, b.min[2] + z as f64],
                            max: [b.max[0] + x as f64, b.max[1] + y as f64, b.max[2] + z as f64],
                        };
                        if w.max[0] > bb.min[0]
                            && w.min[0] < bb.max[0]
                            && w.max[1] > bb.min[1]
                            && w.min[1] < bb.max[1]
                            && w.max[2] > bb.min[2]
                            && w.min[2] < bb.max[2]
                        {
                            out.push(w);
                        }
                    }
                }
            }
        }
    }

    pub fn in_tag(&self, tag: &str, s: BlockState) -> bool {
        self.block_tags.get(tag).is_some_and(|t| t.contains(&s.block().0))
    }
}

impl Default for ClientWorld {
    fn default() -> Self {
        Self::new()
    }
}

pub fn stone() -> BlockState {
    use std::sync::OnceLock;
    static S: OnceLock<BlockState> = OnceLock::new();
    *S.get_or_init(|| BlockState::parse("minecraft:stone").unwrap_or(BlockState(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_world::ChunkSection;

    fn section_bytes(fill: impl Fn(u32, u32, u32) -> u16) -> Vec<u8> {
        let mut s = ChunkSection::empty(0);
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    s.set_block(x, y, z, BlockState(fill(x, y, z)));
                }
            }
        }
        let mut out = Vec::new();
        s.write_network(&mut out);
        out
    }

    #[test]
    fn decodes_vanilla_section_encoding_and_surface() {
        let stone = stone().0;
        let ore = BlockState::parse("minecraft:diamond_ore").unwrap().0;
        let water = BlockState::parse("minecraft:water[level=0]").unwrap().0;
        let mut data = Vec::new();
        // 24 sections: 0..4 stone with an ore; 4 = mixed (water column); rest air
        for i in 0..24 {
            let b = match i {
                0..=3 => section_bytes(|x, y, z| if (x, y, z) == (3, 4, 5) { ore } else { stone }),
                4 => section_bytes(|x, y, _| {
                    if y < 2 {
                        stone
                    } else if x == 0 && y < 5 {
                        water
                    } else {
                        0
                    }
                }),
                _ => section_bytes(|_, _, _| 0),
            };
            data.extend(b);
        }
        let mut w = ClientWorld::new();
        w.anchors = vec![(0, 0)];
        w.load_chunk(0, 0, &data);
        assert_eq!(w.decode_errors, 0);
        assert_eq!(w.exact(3, -64 + 4, 5), Some(BlockState(ore)));
        assert_eq!(w.exact(1, 1, 1), Some(BlockState(stone)));
        assert_eq!(w.top(1, 1).map(|t| t.0), Some(1));
        assert_eq!(w.top(0, 7), Some((4, BlockState(water))));
        // summary-only chunk
        w.load_chunk(10, 10, &data);
        assert!(!w.has_full(10, 10));
        assert_eq!(w.block(160, 10, 160), Some(BlockState::AIR));
        assert_eq!(w.block(161, -64 + 65, 161), Some(BlockState(stone)));
        // block update keeps the summary right
        w.set_block(1, -64 + 70, 1, stone);
        assert_eq!(w.top(1, 1).map(|t| t.0), Some(-64 + 70));
        w.set_block(1, -64 + 70, 1, 0);
        assert_eq!(w.top(1, 1).map(|t| t.0), Some(-64 + 65));
    }
}
