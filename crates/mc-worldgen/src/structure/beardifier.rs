//! vanilla: `Beardifier` — terrain adaptation around structure pieces (`beard_thin`,
//! `beard_box`, `bury`, `encapsulate`) plus jigsaw junction beards, bound into the noise sampling
//! context as `minecraft:beardifier`.

use std::sync::OnceLock;

use super::StructureGenerator;
use super::data::TerrainAdjustment;
use super::geom::BoundingBox;
use super::jigsaw::{JigsawJunction, Projection};
use super::piece::PieceData;
use super::start::StructureStart;
use crate::density::ContextSampler;
use crate::volume::DensityVolume;

/// vanilla: `Beardifier.Rigid`.
#[derive(Clone, Copy, Debug)]
pub struct Rigid {
    pub bb: BoundingBox,
    pub adjustment: TerrainAdjustment,
    pub ground_level_delta: i32,
}

/// vanilla: `Beardifier` (non-empty instances only; `None` = `Beardifier.EMPTY`).
#[derive(Clone, Debug)]
pub struct Beardifier {
    pub pieces: Vec<Rigid>,
    pub junctions: Vec<JigsawJunction>,
    pub affected: BoundingBox,
}

/// vanilla: `Beardifier.BEARD_KERNEL` (24³ floats of `exp(-d²/16)`).
fn kernel() -> &'static [f32] {
    static K: OnceLock<Vec<f32>> = OnceLock::new();
    K.get_or_init(|| {
        let mut k = vec![0f32; 24 * 24 * 24];
        for zi in 0..24i32 {
            for xi in 0..24i32 {
                for yi in 0..24i32 {
                    let (dx, dy, dz) = ((xi - 12) as f64, (yi - 12) as f64 + 0.5, (zi - 12) as f64);
                    let d2 = dx * dx + dy * dy + dz * dz;
                    k[(zi * 24 * 24 + xi * 24 + yi) as usize] = std::f64::consts::E.powf(-d2 / 16.0) as f32;
                }
            }
        }
        k
    })
}

/// vanilla: `Mth.fastInvSqrt(double)`.
fn fast_inv_sqrt(x: f64) -> f64 {
    let xhalf = 0.5 * x;
    let i = x.to_bits() as i64;
    let x2 = f64::from_bits(6910469410427058090i64.wrapping_sub(i >> 1) as u64);
    x2 * (1.5 - xhalf * x2 * x2)
}

#[inline]
fn len_sq(x: f32, y: f32, z: f32) -> f32 {
    x * x + y * y + z * z
}

/// vanilla: `getBuryContribution`.
fn bury(dx: f32, dy: f32, dz: f32) -> f32 {
    let d = len_sq(dx, dy, dz);
    if d >= 36.0 {
        return 0.0;
    }
    1.0 - (d.sqrt()) / 6.0
}

/// vanilla: `getBeardContribution`.
fn beard(dx: i32, dy: i32, dz: i32, y_to_ground: i32) -> f32 {
    let (xi, yi, zi) = (dx + 12, dy + 12, dz + 12);
    if !(0..24).contains(&xi) || !(0..24).contains(&yi) || !(0..24).contains(&zi) {
        return 0.0;
    }
    let dy_off = y_to_ground as f32 + 0.5;
    let d = len_sq(dx as f32, dy_off, dz as f32);
    let value = (-dy_off * fast_inv_sqrt((d / 2.0) as f64) as f32) / 2.0;
    value * kernel()[(zi * 24 * 24 + xi * 24 + yi) as usize]
}

impl Beardifier {
    /// vanilla: `Beardifier.forStructuresInChunk`; `starts` are the valid starts referenced by the
    /// chunk whose structure has terrain adaptation, in reference order.
    pub fn for_structures_in_chunk<'a>(
        g: &StructureGenerator,
        starts: impl IntoIterator<Item = &'a StructureStart>,
        cx: i32,
        cz: i32,
    ) -> Option<Beardifier> {
        let (bx, bz) = (cx << 4, cz << 4);
        let mut pieces = Vec::new();
        let mut junctions = Vec::new();
        let mut any: Option<BoundingBox> = None;
        let include = |any: &mut Option<BoundingBox>, b: BoundingBox| {
            *any = Some(match *any {
                None => b,
                Some(a) => BoundingBox::encapsulating(&a, &b),
            });
        };
        for start in starts {
            let adjustment = g.reg.structures[start.structure].terrain_adaptation;
            if adjustment == TerrainAdjustment::None {
                continue;
            }
            for p in &start.pieces {
                if !p.is_close_to_chunk(cx, cz, 12) {
                    continue;
                }
                match &p.data {
                    PieceData::Jigsaw(d) => {
                        if d.element.projection() == Projection::Rigid {
                            pieces.push(Rigid { bb: p.frame.bb, adjustment, ground_level_delta: d.ground_level_delta });
                            include(&mut any, p.frame.bb);
                        }
                        for j in &d.junctions {
                            if j.source_x > bx - 12 && j.source_z > bz - 12 && j.source_x < bx + 15 + 12 && j.source_z < bz + 15 + 12 {
                                junctions.push(*j);
                                include(
                                    &mut any,
                                    BoundingBox::new(j.source_x, j.source_ground_y, j.source_z, j.source_x, j.source_ground_y, j.source_z),
                                );
                            }
                        }
                    }
                    _ => {
                        pieces.push(Rigid { bb: p.frame.bb, adjustment, ground_level_delta: 0 });
                        include(&mut any, p.frame.bb);
                    }
                }
            }
        }
        let any = any?;
        Some(Beardifier { pieces, junctions, affected: any.inflated_by(24) })
    }

    /// vanilla: `Beardifier.sampleValueUnchecked`.
    pub fn sample_unchecked(&self, x: i32, y: i32, z: i32) -> f32 {
        let mut noise = 0.0f32;
        for r in &self.pieces {
            let b = r.bb;
            let dx = 0.max((b.min_x - x).max(x - b.max_x));
            let dz = 0.max((b.min_z - z).max(z - b.max_z));
            let ground_y = b.min_y + r.ground_level_delta;
            let dy_to_ground = y - ground_y;
            let c = match r.adjustment {
                TerrainAdjustment::None => 0.0,
                TerrainAdjustment::Bury => bury(dx as f32, dy_to_ground as f32 / 2.0, dz as f32),
                TerrainAdjustment::BeardThin => beard(dx, dy_to_ground, dz, dy_to_ground) * 0.8,
                TerrainAdjustment::BeardBox => {
                    let dy = 0.max((ground_y - y).max(y - b.max_y));
                    beard(dx, dy, dz, dy_to_ground) * 0.8
                }
                TerrainAdjustment::Encapsulate => {
                    let dy = 0.max((b.min_y - y).max(y - b.max_y));
                    bury(dx as f32 / 2.0, dy as f32 / 2.0, dz as f32 / 2.0) * 0.8
                }
            };
            noise += c;
        }
        for j in &self.junctions {
            let dx = x - j.source_x;
            let dy = y - j.source_ground_y;
            noise += beard(dx, dy, z - j.source_z, dy) * 0.4;
        }
        noise
    }
}

impl ContextSampler for Beardifier {
    /// vanilla: `Beardifier.sampleValue`.
    fn sample_value(&self, x: i32, y: i32, z: i32) -> f32 {
        if !self.affected.is_inside(x, y, z) {
            return 0.0;
        }
        self.sample_unchecked(x, y, z)
    }
    /// vanilla: `Beardifier.sampleVolume`.
    fn sample_volume(&self, out: &mut [f32], v: &DensityVolume) {
        out.fill(0.0);
        let a = &self.affected;
        if !v.intersects([a.min_x, a.min_y, a.min_z], [a.max_x, a.max_y, a.max_z]) {
            return;
        }
        let fd = crate::mth::floor_div;
        let min_x = fd(0.max(a.min_x - v.min_x), v.step_x);
        let min_y = fd(0.max(a.min_y - v.min_y), v.step_y);
        let min_z = fd(0.max(a.min_z - v.min_z), v.step_z);
        let max_x = (v.size_x - 1).min(fd(a.max_x - v.min_x, v.step_x));
        let max_y = (v.size_y - 1).min(fd(a.max_y - v.min_y, v.step_y));
        let max_z = (v.size_z - 1).min(fd(a.max_z - v.min_z, v.step_z));
        for z in min_z..=max_z {
            let bz = v.block_z(z);
            for x in min_x..=max_x {
                let bx = v.block_x(x);
                for y in min_y..=max_y {
                    let i = v.index_unchecked(x, y, z);
                    out[i] = self.sample_unchecked(bx, v.block_y(y), bz);
                }
            }
        }
    }
}

/// The kernel for tests (`BEARD_KERNEL`).
pub fn beard_kernel() -> &'static [f32] {
    kernel()
}
