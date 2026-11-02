//! vanilla `CollisionGetter.findFreePosition` and `Entity.fudgePositionAfterSizeChange`: the
//! point of an allowed box closest to a preferred centre that is not inside any block collision
//! box inflated by half the entity size (`Shapes.join(allowed, collisions, ONLY_FIRST)
//! .closestPointTo(preferred)`), computed exactly on the merged coordinate grid like
//! `VoxelShape` does.
//!
//! OWNERSHIP: gameplay (entities / physics).

use mc_protocol::types::Vec3;

use crate::entity::EntityBase;
use crate::game::ctx::Ctx;
use crate::physics::Aabb;
use crate::physics::collide::{CollisionContext, block_collisions};

/// vanilla `AABB.ofSize(center, x, y, z)`
pub fn aabb_of_size(c: Vec3, x: f64, y: f64, z: f64) -> Aabb {
    Aabb::new(c.x - x / 2.0, c.y - y / 2.0, c.z - z / 2.0, c.x + x / 2.0, c.y + y / 2.0, c.z + z / 2.0)
}

/// Sorted, de-duplicated coordinates of the cells inside `[lo, hi]`.
fn axis_coords(lo: f64, hi: f64, cuts: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut v: Vec<f64> = cuts.filter(|c| *c > lo && *c < hi).collect();
    v.push(lo);
    v.push(hi);
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v.dedup();
    v
}

/// vanilla `CollisionGetter.findFreePosition(source, allowedCenters, preferredCenter, sizeX,
/// sizeY, sizeZ)` for a box-shaped `allowed` region.
pub fn find_free_position(ctx: &Ctx, allowed: &Aabb, preferred: Vec3, size: [f64; 3]) -> Option<Vec3> {
    if allowed.min[0] >= allowed.max[0] || allowed.min[1] >= allowed.max[1] || allowed.min[2] >= allowed.max[2] {
        return None;
    }
    let search = allowed.inflate(size[0], size[1], size[2]);
    let cctx = CollisionContext { entity_bottom: None, descending: false, is_player: false };
    let mut obstacles: Vec<Aabb> = Vec::new();
    let border = ctx.level.border_box();
    block_collisions(&*ctx.level, &search, &cctx, |_, shape| {
        // vanilla: WorldBorder.isWithinBounds(shape.bounds()) (max − 1e-5)
        let cells: Vec<Aabb> = shape.cells_world().collect();
        let (mut x0, mut z0, mut x1, mut z1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for b in &cells {
            x0 = x0.min(b.min[0]);
            z0 = z0.min(b.min[2]);
            x1 = x1.max(b.max[0]);
            z1 = z1.max(b.max[2]);
        }
        if cells.is_empty()
            || !(border.is_within_bounds(x0, z0, 0.0) && border.is_within_bounds(x1 - 9.999999747378752E-6, z1 - 9.999999747378752E-6, 0.0))
        {
            return true;
        }
        for b in cells {
            obstacles.push(b.inflate(size[0] / 2.0, size[1] / 2.0, size[2] / 2.0));
        }
        obstacles.len() < 4096
    });
    let xs = axis_coords(allowed.min[0], allowed.max[0], obstacles.iter().flat_map(|o| [o.min[0], o.max[0]]));
    let ys = axis_coords(allowed.min[1], allowed.max[1], obstacles.iter().flat_map(|o| [o.min[1], o.max[1]]));
    let zs = axis_coords(allowed.min[2], allowed.max[2], obstacles.iter().flat_map(|o| [o.min[2], o.max[2]]));
    let mut best: Option<(f64, Vec3)> = None;
    for xi in 0..xs.len() - 1 {
        for yi in 0..ys.len() - 1 {
            for zi in 0..zs.len() - 1 {
                let (x0, x1, y0, y1, z0, z1) = (xs[xi], xs[xi + 1], ys[yi], ys[yi + 1], zs[zi], zs[zi + 1]);
                let covered = obstacles
                    .iter()
                    .any(|o| o.min[0] <= x0 && o.max[0] >= x1 && o.min[1] <= y0 && o.max[1] >= y1 && o.min[2] <= z0 && o.max[2] >= z1);
                if covered {
                    continue;
                }
                let p = Vec3::new(preferred.x.clamp(x0, x1), preferred.y.clamp(y0, y1), preferred.z.clamp(z0, z1));
                let d = crate::physics::vec::distance_to_sqr(preferred, p);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, p));
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// vanilla `Entity.fudgePositionAfterSizeChange(previousDimensions)`; `prev`/`new` are
/// (width, height).
pub fn fudge_position_after_size_change(ctx: &Ctx, e: &mut EntityBase, prev: (f32, f32), new: (f32, f32)) -> bool {
    let old_center = Vec3::new(e.pos.x, e.pos.y + prev.1 as f64 / 2.0, e.pos.z);
    let wd = (0.0f32.max(new.0 - prev.0)) as f64 + 1.0E-6;
    let hd = (0.0f32.max(new.1 - prev.1)) as f64 + 1.0E-6;
    let allowed = aabb_of_size(old_center, wd, hd, wd);
    if let Some(p) = find_free_position(ctx, &allowed, old_center, [new.0 as f64, new.1 as f64, new.0 as f64]) {
        e.pos = Vec3::new(p.x, p.y + (-(new.1 as f64)) / 2.0, p.z);
        return true;
    }
    if new.0 > prev.0 && new.1 > prev.1 {
        let allowed2 = aabb_of_size(old_center, wd, 1.0E-6, wd);
        if let Some(p) = find_free_position(ctx, &allowed2, old_center, [new.0 as f64, prev.1 as f64, new.0 as f64]) {
            e.pos = Vec3::new(p.x, p.y + (-(prev.1 as f64)) / 2.0 + 1.0E-6, p.z);
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_coordinates_are_clipped_and_sorted() {
        let v = axis_coords(0.0, 1.0, [0.5, -1.0, 2.0, 0.25, 0.5].into_iter());
        assert_eq!(v, vec![0.0, 0.25, 0.5, 1.0]);
    }
}
