//! Client-side player movement for persona bots, ported from the vanilla client's movement so
//! the server's "moved wrongly" / collision checks see what a real client would send:
//! `LivingEntity.travel` (ground/air/water), `jumpFromGround`, `Entity.collide` with step-up and
//! `Shapes.collide` axis ordering. Block shapes come from mc-data (vanilla collision shapes).

use mc_data::BlockState;
use mc_data::properties::Aabb;

use crate::world::ClientWorld;

pub const WIDTH: f64 = 0.6;
pub const HEIGHT: f64 = 1.8;
pub const EYE: f64 = 1.62;
const STEP: f64 = 0.6;
const EPS: f64 = 1.0e-7;

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// -1..1 (vanilla multiplies by 0.98).
    pub forward: f32,
    pub strafe: f32,
    pub jump: bool,
    pub sprint: bool,
    pub sneak: bool,
}

#[derive(Clone, Debug)]
pub struct Body {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub horizontal_collision: bool,
    pub in_water: bool,
    pub in_lava: bool,
    pub no_jump_delay: u8,
    /// Accumulated fall distance (for the bot's own bookkeeping only; the server computes damage).
    pub fall: f64,
}

impl Body {
    pub fn new(pos: [f64; 3]) -> Self {
        Body {
            pos,
            vel: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            on_ground: false,
            horizontal_collision: false,
            in_water: false,
            in_lava: false,
            no_jump_delay: 0,
            fall: 0.0,
        }
    }

    pub fn aabb_at(p: [f64; 3]) -> Aabb {
        let h = WIDTH / 2.0;
        Aabb { min: [p[0] - h, p[1], p[2] - h], max: [p[0] + h, p[1] + HEIGHT, p[2] + h] }
    }

    pub fn aabb(&self) -> Aabb {
        Self::aabb_at(self.pos)
    }

    pub fn block_pos(&self) -> (i32, i32, i32) {
        (self.pos[0].floor() as i32, (self.pos[1] + 1e-4).floor() as i32, self.pos[2].floor() as i32)
    }

    /// One client tick (vanilla `LivingEntity.aiStep` → `travel`).
    pub fn tick(&mut self, w: &ClientWorld, inp: Input) {
        if self.no_jump_delay > 0 {
            self.no_jump_delay -= 1;
        }
        for v in &mut self.vel {
            if v.abs() < 0.003 {
                *v = 0.0;
            }
        }
        self.update_fluids(w);
        let forward = inp.forward as f64 * 0.98;
        let strafe = inp.strafe as f64 * 0.98;
        let sprint = inp.sprint && inp.forward > 0.0 && !inp.sneak;
        if inp.jump {
            if self.in_water || self.in_lava {
                self.vel[1] += 0.04; // vanilla jumpInLiquid
            } else if self.on_ground && self.no_jump_delay == 0 {
                let jf = self.below_state(w).map(|s| s.physical().jump_factor as f64).unwrap_or(1.0);
                self.vel[1] = self.vel[1].max(0.42 * jf);
                if sprint {
                    let r = (self.yaw as f64).to_radians();
                    self.vel[0] += -r.sin() * 0.2;
                    self.vel[2] += r.cos() * 0.2;
                }
                self.no_jump_delay = 10;
            }
        }
        let (fw, st) = if inp.sneak { (forward * 0.3, strafe * 0.3) } else { (forward, strafe) };
        if self.in_water || self.in_lava {
            let slow = if self.in_lava {
                0.5
            } else if sprint {
                0.9
            } else {
                0.8
            };
            self.move_relative(0.02, st, fw);
            self.do_move(w, inp.sneak);
            self.vel[0] *= slow;
            self.vel[1] *= 0.8;
            self.vel[2] *= slow;
            self.vel[1] -= 0.08 / 16.0;
        } else {
            let bf = if self.on_ground { self.below_state(w).map(|s| s.physical().friction as f64).unwrap_or(0.6) } else { 1.0 };
            let friction = bf * 0.91;
            let speed = if self.on_ground {
                let base = if sprint { 0.13 } else { 0.1 };
                // vanilla getFrictionInfluencedSpeed uses the block friction itself (0.6 → ×1.0)
                base * (0.21600002 / (bf * bf * bf))
            } else if sprint {
                0.025999999
            } else {
                0.02
            };
            self.move_relative(speed, st, fw);
            self.do_move(w, inp.sneak);
            self.vel[1] -= 0.08;
            self.vel[0] *= friction;
            self.vel[1] *= 0.98;
            self.vel[2] *= friction;
        }
    }

    fn below_state(&self, w: &ClientWorld) -> Option<BlockState> {
        // vanilla getBlockPosBelowThatAffectsMyMovement: 0.5 below the feet
        w.block(self.pos[0].floor() as i32, (self.pos[1] - 0.500001).floor() as i32, self.pos[2].floor() as i32)
    }

    fn update_fluids(&mut self, w: &ClientWorld) {
        let bb = self.aabb();
        self.in_water = false;
        self.in_lava = false;
        let (x0, x1) = ((bb.min[0] + 0.001).floor() as i32, (bb.max[0] - 0.001).floor() as i32);
        let (z0, z1) = ((bb.min[2] + 0.001).floor() as i32, (bb.max[2] - 0.001).floor() as i32);
        let (y0, y1) = ((bb.min[1] + 0.001).floor() as i32, (bb.min[1] + 0.4).floor() as i32);
        for x in x0..=x1 {
            for z in z0..=z1 {
                for y in y0..=y1 {
                    if let Some(s) = w.block(x, y, z) {
                        let f = s.fluid();
                        if !f.is_empty() {
                            if f.kind.contains("lava") {
                                self.in_lava = true;
                            } else {
                                self.in_water = true;
                            }
                        }
                    }
                }
            }
        }
    }

    /// vanilla Entity.moveRelative / getInputVector.
    fn move_relative(&mut self, speed: f64, strafe: f64, forward: f64) {
        let len = strafe * strafe + forward * forward;
        if len < 1.0e-7 {
            return;
        }
        let (mut sx, mut fz) = (strafe, forward);
        if len > 1.0 {
            let l = len.sqrt();
            sx /= l;
            fz /= l;
        }
        sx *= speed;
        fz *= speed;
        let r = (self.yaw as f64).to_radians();
        let (s, c) = (r.sin(), r.cos());
        self.vel[0] += sx * c - fz * s;
        self.vel[2] += fz * c + sx * s;
    }

    fn do_move(&mut self, w: &ClientWorld, sneak: bool) {
        let mut d = self.vel;
        if sneak && self.on_ground {
            d = self.back_off_from_edge(w, d);
        }
        let bb = self.aabb();
        let m = collide(w, &bb, d, self.on_ground);
        let xc = (d[0] - m[0]).abs() > 1e-5;
        let zc = (d[2] - m[2]).abs() > 1e-5;
        let yc = (d[1] - m[1]).abs() > 1e-5;
        self.pos = [self.pos[0] + m[0], self.pos[1] + m[1], self.pos[2] + m[2]];
        self.horizontal_collision = xc || zc;
        let was = self.on_ground;
        self.on_ground = yc && d[1] < 0.0;
        if self.on_ground {
            self.fall = 0.0;
        } else if m[1] < 0.0 {
            self.fall -= m[1];
        }
        let _ = was;
        if xc {
            self.vel[0] = 0.0;
        }
        if zc {
            self.vel[2] = 0.0;
        }
        if yc {
            self.vel[1] = 0.0;
        }
    }

    /// vanilla Player.maybeBackOffFromEdge (sneaking does not walk off edges).
    fn back_off_from_edge(&self, w: &ClientWorld, mut d: [f64; 3]) -> [f64; 3] {
        let has_floor = |dx: f64, dz: f64| {
            let bb = Self::aabb_at([self.pos[0] + dx, self.pos[1] - 0.6, self.pos[2] + dz]);
            let mut v = Vec::new();
            w.collisions(&bb, &mut v);
            !v.is_empty()
        };
        while d[0] != 0.0 && !has_floor(d[0], 0.0) {
            d[0] = if d[0].abs() < 0.05 { 0.0 } else { d[0] - 0.05 * d[0].signum() };
        }
        while d[2] != 0.0 && !has_floor(d[0], d[2]) {
            d[2] = if d[2].abs() < 0.05 { 0.0 } else { d[2] - 0.05 * d[2].signum() };
        }
        d
    }
}

fn overlaps(a: &Aabb, b: &Aabb, skip: usize) -> bool {
    (0..3).filter(|&i| i != skip).all(|i| a.max[i] > b.min[i] + EPS && a.min[i] < b.max[i] - EPS)
}

/// vanilla Shapes.collide for one axis.
fn collide_axis(axis: usize, bb: &Aabb, boxes: &[Aabb], mut dist: f64) -> f64 {
    for b in boxes {
        if dist.abs() < EPS {
            return 0.0;
        }
        if !overlaps(bb, b, axis) {
            continue;
        }
        if dist > 0.0 && b.min[axis] >= bb.max[axis] - EPS {
            dist = dist.min(b.min[axis] - bb.max[axis]);
        } else if dist < 0.0 && b.max[axis] <= bb.min[axis] + EPS {
            dist = dist.max(b.max[axis] - bb.min[axis]);
        }
    }
    dist
}

fn moved(bb: &Aabb, d: [f64; 3]) -> Aabb {
    Aabb { min: [bb.min[0] + d[0], bb.min[1] + d[1], bb.min[2] + d[2]], max: [bb.max[0] + d[0], bb.max[1] + d[1], bb.max[2] + d[2]] }
}

fn expand(bb: &Aabb, d: [f64; 3]) -> Aabb {
    let mut r = *bb;
    for (i, &v) in d.iter().enumerate() {
        if v < 0.0 {
            r.min[i] += v;
        } else {
            r.max[i] += v;
        }
    }
    r
}

/// vanilla Entity.collideWithShapes (axis order Y, then the larger horizontal axis last).
fn collide_with(bb: &Aabb, d: [f64; 3], boxes: &[Aabb]) -> [f64; 3] {
    let mut r = [0.0; 3];
    let order: [usize; 3] = if d[0].abs() < d[2].abs() { [1, 2, 0] } else { [1, 0, 2] };
    for axis in order {
        if d[axis] != 0.0 {
            let c = collide_axis(axis, &moved(bb, r), boxes, d[axis]);
            r[axis] = c;
        }
    }
    r
}

/// vanilla Entity.collide including the step-up search.
pub fn collide(w: &ClientWorld, bb: &Aabb, d: [f64; 3], on_ground: bool) -> [f64; 3] {
    let mut boxes = Vec::new();
    w.collisions(&expand(bb, d), &mut boxes);
    let m = collide_with(bb, d, &boxes);
    let xc = (d[0] - m[0]).abs() > 1e-5;
    let zc = (d[2] - m[2]).abs() > 1e-5;
    let yc = (d[1] - m[1]).abs() > 1e-5;
    let grounded_after = yc && d[1] < 0.0;
    if (grounded_after || on_ground) && (xc || zc) {
        let gbb = if grounded_after { moved(bb, [0.0, m[1], 0.0]) } else { *bb };
        let mut sbb = expand(&gbb, [d[0], STEP, d[2]]);
        if !grounded_after {
            sbb = expand(&sbb, [0.0, -1.0e-5, 0.0]);
        }
        let mut cols = Vec::new();
        w.collisions(&sbb, &mut cols);
        // vanilla collectCandidateStepUpHeights: tops of colliders within the step height
        let mut cands: Vec<f64> = cols.iter().map(|b| b.max[1] - gbb.min[1]).filter(|h| *h >= 0.0 && *h > m[1] && *h <= STEP).collect();
        cands.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        cands.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        for h in cands {
            let s = collide_with(&gbb, [d[0], h, d[2]], &cols);
            if s[0] * s[0] + s[2] * s[2] > m[0] * m[0] + m[2] * m[2] {
                let to_ground = bb.min[1] - gbb.min[1];
                return [s[0], s[1] - to_ground, s[2]];
            }
        }
    }
    m
}

/// Can a standing player occupy `p` (feet position) without colliding?
#[cfg(test)]
pub fn free_at(w: &ClientWorld, p: [f64; 3]) -> bool {
    let mut v = Vec::new();
    let bb = Body::aabb_at(p);
    let shrunk =
        Aabb { min: [bb.min[0] + 1e-4, bb.min[1] + 1e-4, bb.min[2] + 1e-4], max: [bb.max[0] - 1e-4, bb.max[1] - 1e-4, bb.max[2] - 1e-4] };
    w.collisions(&shrunk, &mut v);
    v.is_empty()
}

/// Yaw (degrees, vanilla convention: 0 = +Z, 90 = -X) looking from `from` to `to`.
pub fn yaw_to(from: [f64; 3], to: [f64; 3]) -> f32 {
    let dx = to[0] - from[0];
    let dz = to[2] - from[2];
    ((-dx).atan2(dz).to_degrees()) as f32
}

pub fn pitch_to(from: [f64; 3], to: [f64; 3]) -> f32 {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let h = (dx * dx + dz * dz).sqrt();
    (-(dy.atan2(h)).to_degrees()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_world::ChunkSection;

    /// Flat world: stone up to y = 63 (top at 64), with a 1-block step at x ≥ 8 and a wall at x ≥ 12.
    fn flat() -> ClientWorld {
        world(true)
    }

    fn world(steps: bool) -> ClientWorld {
        let stone = crate::world::stone();
        let mut data = Vec::new();
        for i in 0..24 {
            let mut s = ChunkSection::empty(0);
            for y in 0..16u32 {
                for z in 0..16u32 {
                    for x in 0..16u32 {
                        let wy = -64 + i * 16 + y as i32;
                        let solid = wy <= 63 || steps && ((x >= 8 && wy == 64) || (x >= 12 && wy <= 70));
                        if solid {
                            s.set_block(x, y, z, stone);
                        }
                    }
                }
            }
            s.write_network(&mut data);
        }
        let mut w = ClientWorld::new();
        w.anchors = vec![(0, 0)];
        w.full_radius = 4;
        w.load_chunk(0, 0, &data);
        if !steps {
            for cz in 1..3 {
                w.load_chunk(0, cz, &data);
            }
        }
        w
    }

    #[test]
    fn falls_lands_walks_steps_and_jumps() {
        let w = flat();
        let mut b = Body::new([2.5, 66.0, 2.5]);
        b.yaw = -90.0; // facing +X
        for _ in 0..40 {
            b.tick(&w, Input::default());
        }
        assert!(b.on_ground);
        assert!((b.pos[1] - 64.0).abs() < 1e-9, "{:?}", b.pos);
        // walking toward +X reaches the 1-high step at x = 8 and cannot step up (0.6 limit) ...
        for _ in 0..60 {
            b.tick(&w, Input { forward: 1.0, ..Default::default() });
        }
        assert!(b.horizontal_collision);
        assert!((b.pos[0] - 7.7).abs() < 1e-6, "{:?}", b.pos);
        // ... but jumps onto it (jumping only while blocked, like the personas)
        for _ in 0..16 {
            let jump = b.horizontal_collision && b.on_ground;
            b.tick(&w, Input { forward: 1.0, jump, ..Default::default() });
        }
        assert!((b.pos[1] - 65.0).abs() < 1e-9 && b.on_ground, "{:?}", b.pos);
        assert!(b.pos[0] > 8.0);
        // the wall (6 high) stops it
        for _ in 0..80 {
            let jump = b.horizontal_collision && b.on_ground;
            b.tick(&w, Input { forward: 1.0, jump, sprint: true, ..Default::default() });
        }
        assert!((b.pos[0] - 11.7).abs() < 1e-6, "{:?}", b.pos);
        assert!(free_at(&w, b.pos));
    }

    #[test]
    fn walking_speed_matches_vanilla() {
        let w = world(false);
        let mut b = Body::new([0.5, 64.0, 0.5]);
        b.on_ground = true;
        b.yaw = 0.0; // +Z
        for _ in 0..20 {
            b.tick(&w, Input { forward: 1.0, ..Default::default() });
        }
        let z0 = b.pos[2];
        for _ in 0..20 {
            b.tick(&w, Input { forward: 1.0, ..Default::default() });
        }
        // vanilla walking ≈ 4.317 blocks/s on stone
        let v = b.pos[2] - z0;
        assert!((v - 4.317).abs() < 0.05, "{v}");
    }

    #[test]
    fn yaw_convention() {
        assert!((yaw_to([0.0; 3], [0.0, 0.0, 1.0]) - 0.0).abs() < 1e-4);
        assert!((yaw_to([0.0; 3], [-1.0, 0.0, 0.0]) - 90.0).abs() < 1e-4);
    }
}
