//! vanilla: `Aquifer` (`NoiseBasedAquifer`, disabled aquifer, `FluidStatus`, global fluid picker).

use std::collections::HashMap;

use mc_data::{Block, BlockState};

use crate::density::{Program, SamplerContext};
use crate::mth::{self, block_pos_as_long, block_pos_x, block_pos_y, block_pos_z, chunk_pos_pack, floor_div};
use crate::random::PositionalRandomFactory;
use crate::state::AquiferNodes;
use crate::volume::DensityVolume;

/// vanilla: `DimensionType.WAY_BELOW_MIN_Y`.
pub const WAY_BELOW_MIN_Y: i32 = -2032 << 4;
/// vanilla: `DimensionType.MIN_Y`.
pub const DIM_MIN_Y: i32 = -2032;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluidStatus {
    pub fluid_level: i32,
    pub fluid_type: BlockState,
}

impl FluidStatus {
    #[inline(always)]
    pub fn at(&self, y: i32) -> BlockState {
        if y < self.fluid_level { self.fluid_type } else { BlockState::AIR }
    }
}

/// Cached block constants used by fluid logic.
#[derive(Clone, Copy, Debug)]
pub struct Blocks {
    pub water_block: Block,
    pub lava_block: Block,
    pub lava: BlockState,
}

impl Blocks {
    pub fn get() -> Blocks {
        let water = Block::from_name("minecraft:water").expect("water");
        let lava = Block::from_name("minecraft:lava").expect("lava");
        Blocks { water_block: water, lava_block: lava, lava: lava.default_state() }
    }
}

/// vanilla: `NoiseBasedChunkGenerator.createFluidPicker`.
#[derive(Clone, Copy, Debug)]
pub struct FluidPicker {
    lava: FluidStatus,
    sea: FluidStatus,
    sea_level: i32,
}

impl FluidPicker {
    pub fn new(sea_level: i32, default_fluid: BlockState, blocks: &Blocks) -> Self {
        FluidPicker {
            lava: FluidStatus { fluid_level: -54, fluid_type: blocks.lava },
            sea: FluidStatus { fluid_level: sea_level, fluid_type: default_fluid },
            sea_level,
        }
    }
    #[inline(always)]
    pub fn compute(&self, _x: i32, y: i32, _z: i32) -> FluidStatus {
        if y < (-54).min(self.sea_level) { self.lava } else { self.sea }
    }
}

/// vanilla: `Aquifer` (disabled or noise based).
pub enum Aquifer {
    Disabled(FluidPicker),
    Noise(Box<NoiseAquifer>),
}

impl Aquifer {
    /// `None` means "use the default block".
    #[inline]
    pub fn compute_substance(
        &mut self,
        prog: &Program,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        density: f64,
    ) -> Option<BlockState> {
        match self {
            Aquifer::Disabled(p) => {
                if density > 0.0 {
                    None
                } else {
                    Some(p.compute(x, y, z).at(y))
                }
            }
            Aquifer::Noise(a) => a.compute_substance(prog, ctx, x, y, z, density),
        }
    }
    pub fn should_schedule_fluid_update(&self) -> bool {
        match self {
            Aquifer::Disabled(_) => false,
            Aquifer::Noise(a) => a.should_schedule_fluid_update,
        }
    }
}

/// vanilla: `Aquifer.NoiseBasedAquifer`.
pub struct NoiseAquifer {
    nodes: AquiferNodes,
    random: PositionalRandomFactory,
    picker: FluidPicker,
    blocks: Blocks,
    aquifer_cache: Vec<Option<FluidStatus>>,
    location_cache: Vec<i64>,
    pub should_schedule_fluid_update: bool,
    skip_sampling_above_y: i32,
    min_grid_x: i32,
    min_grid_y: i32,
    min_grid_z: i32,
    grid_size_x: i32,
    grid_size_z: i32,
    surface_level_cache: HashMap<i64, i32>,
    /// The 12 grid points around the last grid cell searched (`nb_key`), in vanilla's visit order:
    /// block position and cache index. Consecutive blocks of a column share the cell.
    nb_key: (i32, i32, i32),
    nb_pos: [[i32; 3]; 12],
    nb_idx: [usize; 12],
}

#[inline(always)]
fn grid_x(c: i32) -> i32 {
    c >> 4
}
#[inline(always)]
fn from_grid_x(g: i32, o: i32) -> i32 {
    (g << 4) + o
}
#[inline(always)]
fn grid_y(c: i32) -> i32 {
    floor_div(c, 12)
}
#[inline(always)]
fn from_grid_y(g: i32, o: i32) -> i32 {
    g * 12 + o
}

const SURFACE_SAMPLING_OFFSETS: [[i32; 2]; 13] =
    [[0, 0], [-2, -1], [-1, -1], [0, -1], [1, -1], [-3, 0], [-2, 0], [-1, 0], [1, 0], [-2, 1], [-1, 1], [0, 1], [1, 1]];

#[inline(always)]
fn similarity(d1: i32, d2: i32) -> f64 {
    1.0 - (d2.wrapping_sub(d1)) as f64 / 25.0
}

/// `similarity(10*10, 12*12)`.
const FLOWING_UPDATE_SIMILARITY: f64 = 1.0 - 44.0 / 25.0;

impl NoiseAquifer {
    /// vanilla: `NoiseBasedAquifer` constructor (samples the surface level over the area).
    pub fn new(
        prog: &Program,
        ctx: &mut SamplerContext,
        nodes: AquiferNodes,
        random: PositionalRandomFactory,
        vol: &DensityVolume,
        picker: FluidPicker,
        blocks: Blocks,
    ) -> Self {
        let min_grid_x = grid_x(vol.min_x - 5);
        let max_grid_x = grid_x(vol.max_block_x() - 5) + 1;
        let grid_size_x = max_grid_x - min_grid_x + 1;
        let min_grid_y = grid_y(vol.min_y + 1) - 1;
        let max_grid_y = grid_y(vol.max_block_y() + 1) + 1;
        let grid_size_y = max_grid_y - min_grid_y + 1;
        let min_grid_z = grid_x(vol.min_z - 5);
        let max_grid_z = grid_x(vol.max_block_z() - 5) + 1;
        let grid_size_z = max_grid_z - min_grid_z + 1;
        let total = (grid_size_x * grid_size_y * grid_size_z) as usize;
        let mut a = NoiseAquifer {
            nodes,
            random,
            picker,
            blocks,
            aquifer_cache: vec![None; total],
            location_cache: vec![i64::MAX; total],
            should_schedule_fluid_update: false,
            skip_sampling_above_y: 0,
            min_grid_x,
            min_grid_y,
            min_grid_z,
            grid_size_x,
            grid_size_z,
            surface_level_cache: HashMap::new(),
            nb_key: (i32::MIN, i32::MIN, i32::MIN),
            nb_pos: [[0; 3]; 12],
            nb_idx: [0; 12],
        };
        let max_surface = a.max_surface_level(
            prog,
            ctx,
            from_grid_x(min_grid_x, 0),
            from_grid_x(min_grid_z, 0),
            from_grid_x(max_grid_x, 9),
            from_grid_x(max_grid_z, 9),
        );
        let max_adjusted = max_surface + 8;
        let skip_grid_y = grid_y(max_adjusted + 12) + 1;
        a.skip_sampling_above_y = from_grid_y(skip_grid_y, 11) - 1;
        a
    }

    fn surface_level(&mut self, prog: &Program, ctx: &mut SamplerContext, x: i32, z: i32) -> i32 {
        let qx = mth::quart_to_block(mth::quart_from_block(x));
        let qz = mth::quart_to_block(mth::quart_from_block(z));
        let key = chunk_pos_pack(qx, qz);
        if let Some(&v) = self.surface_level_cache.get(&key) {
            return v;
        }
        let v = mth::floor_f(prog.sample_value(ctx, self.nodes.surface_level, qx, 0, qz));
        self.surface_level_cache.insert(key, v);
        v
    }

    fn max_surface_level(&mut self, prog: &Program, ctx: &mut SamplerContext, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> i32 {
        let min_qx = mth::quart_from_block(min_x);
        let max_qx = mth::quart_from_block(max_x);
        let min_qz = mth::quart_from_block(min_z);
        let max_qz = mth::quart_from_block(max_z);
        let vol = DensityVolume::new(
            max_qx - min_qx + 1,
            1,
            max_qz - min_qz + 1,
            mth::quart_to_block(min_qx),
            0,
            mth::quart_to_block(min_qz),
            4,
            1,
            4,
        );
        let mut buf = ctx.acquire(vol.size());
        prog.sample_volume(ctx, self.nodes.surface_level, &mut buf, &vol);
        let mut max_y = i32::MIN;
        for iz in 0..vol.size_z {
            for ix in 0..vol.size_x {
                let s = mth::floor_f(buf[vol.index_unchecked(ix, 0, iz)]);
                self.surface_level_cache.insert(chunk_pos_pack(vol.block_x(ix), vol.block_z(iz)), s);
                if s > max_y {
                    max_y = s;
                }
            }
        }
        ctx.release(buf);
        max_y
    }

    #[inline(always)]
    fn index(&self, gx: i32, gy: i32, gz: i32) -> usize {
        let x = gx - self.min_grid_x;
        let y = gy - self.min_grid_y;
        let z = gz - self.min_grid_z;
        ((y * self.grid_size_z + z) * self.grid_size_x + x) as usize
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_substance(
        &mut self,
        prog: &Program,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        density: f64,
    ) -> Option<BlockState> {
        if density > 0.0 {
            self.should_schedule_fluid_update = false;
            return None;
        }
        let global = self.picker.compute(x, y, z);
        if y > self.skip_sampling_above_y {
            self.should_schedule_fluid_update = false;
            return Some(global.at(y));
        }
        if global.at(y).block() == self.blocks.lava_block {
            self.should_schedule_fluid_update = false;
            return Some(self.blocks.lava);
        }
        let xa = grid_x(x - 5);
        let ya = grid_y(y + 1);
        let za = grid_x(z - 5);
        if self.nb_key != (xa, ya, za) {
            self.load_neighbourhood(xa, ya, za);
        }
        let (mut d1, mut d2, mut d3, mut d4) = (i32::MAX, i32::MAX, i32::MAX, i32::MAX);
        let (mut i1, mut i2, mut i3, mut i4) = (0usize, 0usize, 0usize, 0usize);
        for k in 0..12 {
            let [lx, ly, lz] = self.nb_pos[k];
            let index = self.nb_idx[k];
            let dx = lx - x;
            let dy = ly - y;
            let dz = lz - z;
            let nd = dx * dx + dy * dy + dz * dz;
            if d1 >= nd {
                i4 = i3;
                i3 = i2;
                i2 = i1;
                i1 = index;
                d4 = d3;
                d3 = d2;
                d2 = d1;
                d1 = nd;
            } else if d2 >= nd {
                i4 = i3;
                i3 = i2;
                i2 = index;
                d4 = d3;
                d3 = d2;
                d2 = nd;
            } else if d3 >= nd {
                i4 = i3;
                i3 = index;
                d4 = d3;
                d3 = nd;
            } else if d4 >= nd {
                i4 = index;
                d4 = nd;
            }
        }
        let s1 = self.status(prog, ctx, i1);
        let sim12 = similarity(d1, d2);
        let fluid_state = s1.at(y);
        if sim12 <= 0.0 {
            if sim12 >= FLOWING_UPDATE_SIMILARITY {
                let s2 = self.status(prog, ctx, i2);
                self.should_schedule_fluid_update = s1 != s2;
            } else {
                self.should_schedule_fluid_update = false;
            }
            return Some(fluid_state);
        }
        if fluid_state.block() == self.blocks.water_block && self.picker.compute(x, y - 1, z).at(y - 1).block() == self.blocks.lava_block {
            self.should_schedule_fluid_update = true;
            return Some(fluid_state);
        }
        let mut barrier = f64::NAN;
        let s2 = self.status(prog, ctx, i2);
        let b12 = sim12 * self.pressure(prog, ctx, x, y, z, &mut barrier, s1, s2);
        if density + b12 > 0.0 {
            self.should_schedule_fluid_update = false;
            return None;
        }
        let s3 = self.status(prog, ctx, i3);
        let sim13 = similarity(d1, d3);
        if sim13 > 0.0 {
            let b13 = sim12 * sim13 * self.pressure(prog, ctx, x, y, z, &mut barrier, s1, s3);
            if density + b13 > 0.0 {
                self.should_schedule_fluid_update = false;
                return None;
            }
        }
        let sim23 = similarity(d2, d3);
        if sim23 > 0.0 {
            let b23 = sim12 * sim23 * self.pressure(prog, ctx, x, y, z, &mut barrier, s2, s3);
            if density + b23 > 0.0 {
                self.should_schedule_fluid_update = false;
                return None;
            }
        }
        let may12 = s1 != s2;
        let may23 = sim23 >= FLOWING_UPDATE_SIMILARITY && s2 != s3;
        let may13 = sim13 >= FLOWING_UPDATE_SIMILARITY && s1 != s3;
        if !may12 && !may23 && !may13 {
            self.should_schedule_fluid_update =
                sim13 >= FLOWING_UPDATE_SIMILARITY && similarity(d1, d4) >= FLOWING_UPDATE_SIMILARITY && s1 != self.status(prog, ctx, i4);
        } else {
            self.should_schedule_fluid_update = true;
        }
        Some(fluid_state)
    }

    /// The 12 grid points vanilla's search visits for grid cell `(xa, ya, za)` (x, then y, then z
    /// offsets), with their random locations (memoized in `location_cache` like vanilla).
    fn load_neighbourhood(&mut self, xa: i32, ya: i32, za: i32) {
        let mut k = 0;
        for x1 in 0..=1 {
            for y1 in -1..=1 {
                for z1 in 0..=1 {
                    let gx = xa + x1;
                    let gy = ya + y1;
                    let gz = za + z1;
                    let index = self.index(gx, gy, gz);
                    let existing = self.location_cache[index];
                    let location = if existing != i64::MAX {
                        existing
                    } else {
                        let mut r = self.random.at(gx, gy, gz);
                        let lx = from_grid_x(gx, r.next_int_bound(10));
                        let ly = from_grid_y(gy, r.next_int_bound(9));
                        let lz = from_grid_x(gz, r.next_int_bound(10));
                        let l = block_pos_as_long(lx, ly, lz);
                        self.location_cache[index] = l;
                        l
                    };
                    self.nb_pos[k] = [block_pos_x(location), block_pos_y(location), block_pos_z(location)];
                    self.nb_idx[k] = index;
                    k += 1;
                }
            }
        }
        self.nb_key = (xa, ya, za);
    }

    #[allow(clippy::too_many_arguments)]
    fn pressure(
        &self,
        prog: &Program,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        barrier: &mut f64,
        a: FluidStatus,
        b: FluidStatus,
    ) -> f64 {
        let t1 = a.at(y).block();
        let t2 = b.at(y).block();
        let (w, l) = (self.blocks.water_block, self.blocks.lava_block);
        if (t1 == l && t2 == w) || (t1 == w && t2 == l) {
            return 2.0;
        }
        let diff = (a.fluid_level - b.fluid_level).abs();
        if diff == 0 {
            return 0.0;
        }
        let avg = 0.5 * (a.fluid_level + b.fluid_level) as f64;
        let above = y as f64 + 0.5 - avg;
        let base = diff as f64 / 2.0;
        let toward_middle = base - above.abs();
        let gradient = if above > 0.0 {
            let c = 0.0 + toward_middle;
            if c > 0.0 { c / 1.5 } else { c / 2.5 }
        } else {
            let c = 3.0 + toward_middle;
            if c > 0.0 { c / 3.0 } else { c / 10.0 }
        };
        let noise = if !(-2.0..=2.0).contains(&gradient) {
            0.0
        } else if barrier.is_nan() {
            let v = prog.sample_value(ctx, self.nodes.barrier, x, y, z) as f64;
            *barrier = v;
            v
        } else {
            *barrier
        };
        2.0 * (noise + gradient)
    }

    fn status(&mut self, prog: &Program, ctx: &mut SamplerContext, index: usize) -> FluidStatus {
        if let Some(s) = self.aquifer_cache[index] {
            return s;
        }
        let l = self.location_cache[index];
        let s = self.compute_fluid(prog, ctx, block_pos_x(l), block_pos_y(l), block_pos_z(l));
        self.aquifer_cache[index] = Some(s);
        s
    }

    fn compute_fluid(&mut self, prog: &Program, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> FluidStatus {
        let global = self.picker.compute(x, y, z);
        let mut lowest = i32::MAX;
        let top = y + 12;
        let bottom = y - 12;
        let mut center_under_fluid = false;
        for off in SURFACE_SAMPLING_OFFSETS {
            let sx = x + (off[0] << 4);
            let sz = z + (off[1] << 4);
            let surface = self.surface_level(prog, ctx, sx, sz);
            let adjusted = surface + 8;
            let start = off[0] == 0 && off[1] == 0;
            if start && bottom > adjusted {
                return global;
            }
            let pokes = top > adjusted;
            if pokes || start {
                let at_surface = self.picker.compute(sx, adjusted, sz);
                if !at_surface.at(adjusted).is_air() {
                    if start {
                        center_under_fluid = true;
                    }
                    if pokes {
                        return at_surface;
                    }
                }
            }
            lowest = lowest.min(surface);
        }
        let level = self.compute_surface_level(prog, ctx, x, y, z, global, lowest, center_under_fluid);
        FluidStatus { fluid_level: level, fluid_type: self.compute_fluid_type(prog, ctx, x, y, z, global, level) }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_surface_level(
        &mut self,
        prog: &Program,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        global: FluidStatus,
        lowest: i32,
        center_under_fluid: bool,
    ) -> i32 {
        let (partially, fully);
        if prog.sample_value(ctx, self.nodes.exclusion, x, y, z) as f64 > 0.0 {
            partially = -1.0;
            fully = -1.0;
        } else {
            let below = lowest + 8 - y;
            let factor = if center_under_fluid { mth::clamped_map_d(below as f64, 0.0, 64.0, 1.0, 0.0) } else { 0.0 };
            let noise = mth::clamp_d(prog.sample_value(ctx, self.nodes.floodedness, x, y, z) as f64, -1.0, 1.0);
            let fully_threshold = mth::map_d(factor, 1.0, 0.0, -0.3, 0.8);
            let partially_threshold = mth::map_d(factor, 1.0, 0.0, -0.8, 0.4);
            partially = noise - partially_threshold;
            fully = noise - fully_threshold;
        }
        if fully > 0.0 {
            global.fluid_level
        } else if partially > 0.0 {
            self.randomized_surface_level(prog, ctx, x, y, z, lowest)
        } else {
            WAY_BELOW_MIN_Y
        }
    }

    fn randomized_surface_level(&mut self, prog: &Program, ctx: &mut SamplerContext, x: i32, y: i32, z: i32, lowest: i32) -> i32 {
        let cx = floor_div(x, 16);
        let cy = floor_div(y, 40);
        let cz = floor_div(z, 16);
        let middle = cy * 40 + 20;
        let spread = (prog.sample_value(ctx, self.nodes.spread, cx, cy, cz) * 10.0f32) as f64;
        let q = mth::quantize(spread, 3);
        lowest.min(middle + q)
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_fluid_type(
        &mut self,
        prog: &Program,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        global: FluidStatus,
        level: i32,
    ) -> BlockState {
        let mut t = global.fluid_type;
        if level <= -10 && level != WAY_BELOW_MIN_Y && global.fluid_type != self.blocks.lava {
            let cx = floor_div(x, 64);
            let cy = floor_div(y, 40);
            let cz = floor_div(z, 64);
            let v = prog.sample_value(ctx, self.nodes.lava, cx, cy, cz) as f64;
            if v.abs() > 0.3 {
                t = self.blocks.lava;
            }
        }
        t
    }
}
