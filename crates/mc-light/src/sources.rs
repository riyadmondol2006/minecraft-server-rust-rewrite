//! vanilla: `net.minecraft.world.level.lighting.ChunkSkyLightSources` — per column the lowest
//! y from which the sky is visible ("lowest source y"), with `min_y - 1` meaning "the sky
//! reaches below the world" (reported as [`NEGATIVE_INFINITY`]).

use mc_data::BlockState;
use mc_world::Chunk;

use crate::props::LightTable;

/// vanilla `ChunkSkyLightSources.NEGATIVE_INFINITY` (`Integer.MIN_VALUE`).
pub const NEGATIVE_INFINITY: i32 = i32::MIN;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkyLightSources {
    /// `level.getMinY() - 1`.
    min_y: i32,
    /// Absolute lowest source y per column (index x + z*16); `min_y` = below the world.
    values: [i32; 256],
}

impl SkyLightSources {
    /// A fresh (all-zero storage) instance: every column reports [`NEGATIVE_INFINITY`].
    pub fn new(level_min_y: i32) -> Self {
        let min_y = level_min_y - 1;
        SkyLightSources { min_y, values: [min_y; 256] }
    }

    /// Sources as reported by vanilla `getLowestSourceY(x, z)` for every column (index
    /// `x + z * 16`; [`NEGATIVE_INFINITY`] = the sky reaches below the world).
    pub fn from_lowest(level_min_y: i32, lowest: &[i32; 256]) -> Self {
        let mut s = SkyLightSources::new(level_min_y);
        for (i, &v) in lowest.iter().enumerate() {
            s.values[i] = if v == NEGATIVE_INFINITY { s.min_y } else { v };
        }
        s
    }

    /// Overwrite one column with a vanilla `getLowestSourceY(x, z)` value.
    pub fn set_lowest_source_y(&mut self, x: usize, z: usize, lowest: i32) {
        self.values[(x & 15) + (z & 15) * 16] = if lowest == NEGATIVE_INFINITY { self.min_y } else { lowest };
    }

    /// vanilla `fillFrom(ChunkAccess)`.
    pub fn fill_from(&mut self, t: &LightTable, chunk: &Chunk) {
        let top = chunk.sections.iter().rposition(|s| !s.has_only_air());
        let Some(top) = top else {
            self.values = [self.min_y; 256];
            return;
        };
        for z in 0..16 {
            for x in 0..16 {
                let y = self.find_lowest_source_y(t, chunk, top, x, z).max(self.min_y);
                self.values[x + z * 16] = y;
            }
        }
    }

    // vanilla: ChunkSkyLightSources.findLowestSourceY
    fn find_lowest_source_y(&self, t: &LightTable, chunk: &Chunk, top: usize, x: usize, z: usize) -> i32 {
        let min_section = chunk.min_y >> 4;
        let mut top_y = (min_section + top as i32 + 1) << 4;
        let mut top_state = t.get(BlockState::AIR);
        for si in (0..=top).rev() {
            let section = &chunk.sections[si];
            if section.has_only_air() {
                top_state = t.get(BlockState::AIR);
                top_y = (min_section + si as i32) << 4;
            } else {
                for y in (0..16u32).rev() {
                    let bottom_state = t.get(section.get_block(x as u32, y, z as u32));
                    if t.is_edge_occluded(top_state, bottom_state) {
                        return top_y;
                    }
                    top_state = bottom_state;
                    top_y -= 1;
                }
            }
        }
        self.min_y
    }

    /// vanilla `update(BlockGetter, x, y, z)` after the block at local `x`/`z`, absolute `y`
    /// changed in `chunk`. Returns whether the stored value changed.
    pub fn update(&mut self, t: &LightTable, chunk: &Chunk, x: usize, y: i32, z: usize) -> bool {
        let upper_edge_y = y + 1;
        let index = x + z * 16;
        let current = self.values[index];
        if upper_edge_y < current {
            return false;
        }
        let state = |yy: i32| t.get(chunk.get_block(x as u32, yy, z as u32));
        let top = state(y + 1);
        let middle = state(y);
        if self.update_edge(t, chunk, index, current, y + 1, top, middle, x, z) {
            return true;
        }
        let bottom = state(y - 1);
        self.update_edge(t, chunk, index, current, y, middle, bottom, x, z)
    }

    #[allow(clippy::too_many_arguments)]
    fn update_edge(
        &mut self,
        t: &LightTable,
        chunk: &Chunk,
        index: usize,
        old_top_edge_y: i32,
        top_y: i32,
        top: &crate::props::StateLight,
        bottom: &crate::props::StateLight,
        x: usize,
        z: usize,
    ) -> bool {
        let checked_edge_y = top_y;
        if t.is_edge_occluded(top, bottom) {
            if checked_edge_y > old_top_edge_y {
                self.values[index] = checked_edge_y;
                return true;
            }
            return false;
        }
        if checked_edge_y == old_top_edge_y {
            let v = self.find_lowest_source_below(t, chunk, top_y - 1, bottom, x, z);
            self.values[index] = v;
            return true;
        }
        false
    }

    // vanilla: ChunkSkyLightSources.findLowestSourceBelow
    fn find_lowest_source_below(
        &self,
        t: &LightTable,
        chunk: &Chunk,
        start_y: i32,
        start: &crate::props::StateLight,
        x: usize,
        z: usize,
    ) -> i32 {
        let mut top_y = start_y;
        let mut top_state = start;
        let mut bottom_y = start_y - 1;
        while bottom_y >= self.min_y {
            let bottom_state = t.get(chunk.get_block(x as u32, bottom_y, z as u32));
            if t.is_edge_occluded(top_state, bottom_state) {
                return top_y;
            }
            top_state = bottom_state;
            top_y = bottom_y;
            bottom_y -= 1;
        }
        self.min_y
    }

    /// vanilla `getLowestSourceY(x, z)` (local coordinates).
    #[inline]
    pub fn lowest_source_y(&self, x: usize, z: usize) -> i32 {
        self.extend(self.values[x + z * 16])
    }

    /// vanilla `getHighestLowestSourceY()`.
    pub fn highest_lowest_source_y(&self) -> i32 {
        let max = self.values.iter().copied().max().unwrap_or(self.min_y);
        self.extend(max)
    }

    #[inline]
    fn extend(&self, v: i32) -> i32 {
        if v == self.min_y { NEGATIVE_INFINITY } else { v }
    }
}
