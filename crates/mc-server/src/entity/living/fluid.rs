//! vanilla `EntityFluidInteraction` (fluid heights, eyes-in-fluid, fluid currents) and the
//! read-only part of `FlowingFluid` it needs (`getHeight`, `getHeightForCamera`, `getFlow`).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat). Fluid *simulation* is agent B's.

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::physics::collide::BlockView;
use crate::physics::{Aabb, floor, vec};

/// The two fluid tags with currents (vanilla FLUIDS_WITH_CURRENT = water, lava).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fluid {
    Water,
    Lava,
}

/// Which tag a fluid state belongs to.
pub fn fluid_of(state: BlockState) -> Option<Fluid> {
    let f = state.fluid();
    match f.kind {
        "minecraft:water" | "minecraft:flowing_water" => Some(Fluid::Water),
        "minecraft:lava" | "minecraft:flowing_lava" => Some(Fluid::Lava),
        _ => None,
    }
}

/// vanilla FlowingFluid.FALLING of a fluid state (liquid blocks with level ≥ 8).
fn is_falling(state: BlockState) -> bool {
    use crate::block::StateExt;
    matches!(state.block().name(), "minecraft:water" | "minecraft:lava") && state.int_prop("level").is_some_and(|l| l >= 8)
}

/// vanilla FluidState.getOwnHeight (amount / 9)
pub fn own_height(state: BlockState) -> f32 {
    let f = state.fluid();
    if f.is_empty() { 0.0 } else { f.amount as f32 / 9.0 }
}

/// vanilla FluidState.getHeight (1 if the same fluid is above)
pub fn height(view: &dyn BlockView, pos: BlockPos, state: BlockState) -> f32 {
    let above = view.block(BlockPos::new(pos.x, pos.y + 1, pos.z));
    if fluid_of(state).is_some() && fluid_of(above) == fluid_of(state) { 1.0 } else { own_height(state) }
}

/// vanilla FluidState.getHeightForCamera
fn height_for_camera(view: &dyn BlockView, pos: BlockPos, state: BlockState) -> f32 {
    if state.fluid().source {
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        if crate::block::shapes::is_face_sturdy(view.block(above), above, Direction::Down) {
            return 1.0;
        }
    }
    height(view, pos, state)
}

/// vanilla FlowingFluid.isSolidFace
fn is_solid_face(view: &dyn BlockView, pos: BlockPos, dir: Direction, fluid: Fluid) -> bool {
    let state = view.block(pos);
    if fluid_of(state) == Some(fluid) {
        return false;
    }
    if dir == Direction::Up {
        return true;
    }
    if crate::block::registry::is_instance(state.block(), "IceBlock") {
        return false;
    }
    crate::block::shapes::is_face_sturdy(state, pos, dir)
}

const HORIZONTAL: [Direction; 4] = [Direction::North, Direction::East, Direction::South, Direction::West];

/// vanilla FlowingFluid.getFlow
pub fn flow(view: &dyn BlockView, pos: BlockPos, state: BlockState) -> Vec3 {
    let Some(fluid) = fluid_of(state) else { return Vec3::ZERO };
    let affects = |s: BlockState| s.fluid().is_empty() || fluid_of(s) == Some(fluid);
    let (mut fx, mut fz) = (0.0f64, 0.0f64);
    for dir in HORIZONTAL {
        let n = pos.relative(dir);
        let ns = view.block(n);
        if !affects(ns) {
            continue;
        }
        let nh = own_height(ns);
        let mut distance = 0.0f32;
        if nh == 0.0 {
            if !crate::block::tags::state_has(ns, "minecraft:blocks_fluid_flow") {
                let below = BlockPos::new(n.x, n.y - 1, n.z);
                let bs = view.block(below);
                if affects(bs) {
                    let bh = own_height(bs);
                    if bh > 0.0 {
                        distance = own_height(state) - (bh - 0.8888889);
                    }
                }
            }
        } else if nh > 0.0 {
            distance = own_height(state) - nh;
        }
        if distance != 0.0 {
            let (dx, _, dz) = dir.offset();
            fx += (dx as f32 * distance) as f64;
            fz += (dz as f32 * distance) as f64;
        }
    }
    let mut f = Vec3::new(fx, 0.0, fz);
    if is_falling(state) {
        for dir in HORIZONTAL {
            let n = pos.relative(dir);
            if is_solid_face(view, n, dir, fluid) || is_solid_face(view, BlockPos::new(n.x, n.y + 1, n.z), dir, fluid) {
                f = vec::add(vec::normalize(f), Vec3::new(0.0, -6.0, 0.0));
                break;
            }
        }
    }
    vec::normalize(f)
}

#[derive(Clone, Copy, Debug, Default)]
struct Current {
    height: f64,
    accumulated: Vec3,
    count: i32,
}

/// vanilla EntityFluidInteraction state (per fluid tag).
#[derive(Clone, Debug, Default)]
pub struct FluidInteraction {
    pub water_height: f64,
    pub lava_height: f64,
    pub eye_in_water: bool,
    pub eye_in_lava: bool,
    water_current: Current,
    lava_current: Current,
}

impl FluidInteraction {
    pub fn height(&self, f: Fluid) -> f64 {
        match f {
            Fluid::Water => self.water_height,
            Fluid::Lava => self.lava_height,
        }
    }
    pub fn in_fluid(&self, f: Fluid) -> bool {
        self.height(f) > 0.0
    }
    pub fn eye_in(&self, f: Fluid) -> bool {
        match f {
            Fluid::Water => self.eye_in_water,
            Fluid::Lava => self.eye_in_lava,
        }
    }
    /// vanilla update(entity, ignoreCurrent); `bb` = the entity box, `eye` = (blockX, eyeY,
    /// blockZ). Returns whether any fluid was found.
    pub fn update(&mut self, view: &dyn BlockView, bb: &Aabb, eye: (i32, f64, i32), ignore_current: bool) -> bool {
        *self = FluidInteraction::default();
        let b = bb.deflate(0.001);
        let x0 = floor(b.min[0]);
        let y0 = floor(b.min[1]);
        let z0 = floor(b.min[2]);
        let x1 = b.max[0].ceil() as i32 - 1;
        let y1 = b.max[1].ceil() as i32 - 1;
        let z1 = b.max[2].ceil() as i32 - 1;
        // vanilla hasFluidAndLoaded: every chunk of the (x0-1..x1+1, z0-1..z1+1) area loaded
        for cz in (z0 - 1) >> 4..=(z1 + 1) >> 4 {
            for cx in (x0 - 1) >> 4..=(x1 + 1) >> 4 {
                if view.chunk(cx, cz).is_none() {
                    return false;
                }
            }
        }
        let entity_y = bb.min[1];
        let mut found = false;
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let pos = BlockPos::new(x, y, z);
                    let state = view.block(pos);
                    let Some(fluid) = fluid_of(state) else { continue };
                    let bottom = y as f64;
                    let top = bottom + height(view, pos, state) as f64;
                    if top < b.min[1] {
                        continue;
                    }
                    found = true;
                    if x == eye.0 && z == eye.2 && eye.1 >= bottom {
                        let cam = bottom + height_for_camera(view, pos, state) as f64;
                        if eye.1 <= cam {
                            match fluid {
                                Fluid::Water => self.eye_in_water = true,
                                Fluid::Lava => self.eye_in_lava = true,
                            }
                        }
                    }
                    let h = match fluid {
                        Fluid::Water => &mut self.water_height,
                        Fluid::Lava => &mut self.lava_height,
                    };
                    *h = (top - entity_y).max(*h);
                    let tracker_height = *h;
                    if !ignore_current {
                        let mut fl = flow(view, pos, state);
                        let cur = match fluid {
                            Fluid::Water => &mut self.water_current,
                            Fluid::Lava => &mut self.lava_current,
                        };
                        cur.height = tracker_height.max(cur.height);
                        if cur.height < 0.4 {
                            fl = vec::scale(fl, cur.height);
                        }
                        cur.accumulated = vec::add(cur.accumulated, fl);
                        cur.count += 1;
                    }
                }
            }
        }
        found
    }
    /// vanilla CurrentAccumulator.applyTo → the new delta movement.
    pub fn apply_current(&self, f: Fluid, delta: Vec3, scale: f64, is_player: bool) -> Vec3 {
        let c = match f {
            Fluid::Water => &self.water_current,
            Fluid::Lava => &self.lava_current,
        };
        if c.count == 0 || vec::length_sqr(c.accumulated) < 9.999999747378752E-6 {
            return delta;
        }
        let impulse = if is_player { vec::scale(c.accumulated, 1.0 / c.count as f64) } else { vec::normalize(c.accumulated) };
        let mut imp = vec::scale(impulse, scale);
        if delta.x.abs() < 0.003 && delta.z.abs() < 0.003 && vec::length_sqr(imp).sqrt() < 0.0045000000000000005 {
            imp = vec::scale(vec::normalize(imp), 0.0045000000000000005);
        }
        vec::add(delta, imp)
    }
}

/// vanilla Entity.WATER_FLOW_SCALE / LAVA_*_FLOW_SCALE
pub const WATER_FLOW_SCALE: f64 = 0.014;
pub const LAVA_FAST_FLOW_SCALE: f64 = 0.007;
pub const LAVA_SLOW_FLOW_SCALE: f64 = 0.0023333333333333335;

/// vanilla Level.containsAnyLiquid(box)
pub fn contains_any_liquid(view: &dyn BlockView, b: &Aabb) -> bool {
    let (x0, x1) = (floor(b.min[0]), b.max[0].ceil() as i32);
    let (y0, y1) = (floor(b.min[1]), b.max[1].ceil() as i32);
    let (z0, z1) = (floor(b.min[2]), b.max[2].ceil() as i32);
    for x in x0..x1 {
        for y in y0..y1 {
            for z in z0..z1 {
                if !view.block(BlockPos::new(x, y, z)).fluid().is_empty() {
                    return true;
                }
            }
        }
    }
    false
}
