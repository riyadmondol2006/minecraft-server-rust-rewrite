//! vanilla `MoveControl`, `LookControl`, `JumpControl`, `BodyRotationControl`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::EntityBase;
use crate::entity::attributes::attr;
use crate::game::ctx::Ctx;
use crate::physics::{floor, mth_atan2, mth_cos, mth_sin, wrap_degrees};

/// vanilla Control.rotateTowards
pub fn rotate_towards(from: f32, to: f32, max: f32) -> f32 {
    let diff = wrap_degrees(to - from);
    from + diff.clamp(-max, max)
}

/// vanilla Mth.rotateIfNecessary
pub fn rotate_if_necessary(base: f32, target: f32, max: f32) -> f32 {
    let d = wrap_degrees(target - base);
    target - d.clamp(-max, max)
}

/// vanilla MoveControl.rotlerp
pub fn rotlerp(a: f32, b: f32, max: f32) -> f32 {
    let diff = wrap_degrees(b - a).clamp(-max, max);
    let mut r = a + diff;
    if r < 0.0 {
        r += 360.0;
    } else if r > 360.0 {
        r -= 360.0;
    }
    r
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Operation {
    #[default]
    Wait,
    MoveTo,
    Strafe,
    Jumping,
}

/// vanilla MoveControl state.
#[derive(Clone, Debug, Default)]
pub struct MoveControl {
    pub wanted: Vec3,
    pub speed_modifier: f64,
    pub strafe_forwards: f32,
    pub strafe_right: f32,
    pub operation: Operation,
}

impl MoveControl {
    pub fn has_wanted(&self) -> bool {
        self.operation == Operation::MoveTo
    }
    pub fn set_wanted_position(&mut self, x: f64, y: f64, z: f64, speed: f64) {
        self.wanted = Vec3::new(x, y, z);
        self.speed_modifier = speed;
        if self.operation != Operation::Jumping {
            self.operation = Operation::MoveTo;
        }
    }
    pub fn strafe(&mut self, forwards: f32, right: f32) {
        self.operation = Operation::Strafe;
        self.strafe_forwards = forwards;
        self.strafe_right = right;
        self.speed_modifier = 0.25;
    }
    /// vanilla MoveControl.tick. Returns `true` when the jump control should jump.
    pub fn tick(&mut self, e: &mut EntityBase, ctx: &Ctx, walkable: impl Fn(&EntityBase, f32, f32) -> bool) -> bool {
        let speed_attr = e.living.as_deref().map(|l| l.attributes.value(attr::MOVEMENT_SPEED)).unwrap_or(0.0);
        match self.operation {
            Operation::Strafe => {
                let speed = speed_attr as f32;
                let sm = self.speed_modifier as f32 * speed;
                let (xa, za) = (self.strafe_forwards, self.strafe_right);
                let mut dist = (xa * xa + za * za).sqrt();
                if dist < 1.0 {
                    dist = 1.0;
                }
                let d2 = sm / dist;
                let (xa2, za2) = (xa * d2, za * d2);
                let s = mth_sin((e.y_rot * 0.017453292f32) as f64);
                let c = mth_cos((e.y_rot * 0.017453292f32) as f64);
                let dx = xa2 * c - za2 * s;
                let dz = za2 * c + xa2 * s;
                if !walkable(e, dx, dz) {
                    self.strafe_forwards = 1.0;
                    self.strafe_right = 0.0;
                }
                let st = e.liv();
                st.speed = sm;
                st.zza = self.strafe_forwards;
                st.xxa = self.strafe_right;
                self.operation = Operation::Wait;
                false
            }
            Operation::Jumping => {
                let s = (self.speed_modifier * speed_attr) as f32;
                // vanilla Mob.setSpeed also sets zza
                let st = e.liv();
                st.speed = s;
                st.zza = s;
                if e.on_ground || (crate::entity::living::travel::in_liquid(e)) {
                    self.operation = Operation::Wait;
                }
                false
            }
            Operation::Wait => {
                e.liv().zza = 0.0;
                false
            }
            Operation::MoveTo => {
                self.operation = Operation::Wait;
                let xd = self.wanted.x - e.pos.x;
                let zd = self.wanted.z - e.pos.z;
                let yd = self.wanted.y - e.pos.y;
                let dd = xd * xd + yd * yd + zd * zd;
                if dd < 2.500000277905201E-7 {
                    e.liv().zza = 0.0;
                    return false;
                }
                let yrd = (mth_atan2(zd, xd) * 57.2957763671875) as f32 - 90.0;
                e.y_rot = rotlerp(e.y_rot, yrd, 90.0);
                let s = (self.speed_modifier * speed_attr) as f32;
                let st = e.liv();
                st.speed = s;
                st.zza = s;
                let step = st.attributes.value(attr::STEP_HEIGHT) as f32;
                let pos = e.block_position();
                let bs = ctx.block_state(pos);
                let shape = crate::block::collision_shape(bs, pos, &Default::default());
                let shape_top = shape.bounds().map(|b| b.max[1]);
                let w = e.dims()[0];
                let doors_or_fences =
                    crate::block::tags::state_has(bs, "minecraft:doors") || crate::block::tags::state_has(bs, "minecraft:fences");
                let jump = (yd > step as f64 && xd * xd + zd * zd < (1.0f32.max(w)) as f64)
                    || (!shape.is_empty() && shape_top.is_some_and(|top| e.pos.y < top) && !doors_or_fences);
                if jump {
                    self.operation = Operation::Jumping;
                }
                jump
            }
        }
    }
}

/// vanilla LookControl state.
#[derive(Clone, Debug, Default)]
pub struct LookControl {
    pub wanted: Vec3,
    pub y_max_rot_speed: f32,
    pub x_max_rot_angle: f32,
    pub look_at_cooldown: i32,
}

impl LookControl {
    /// vanilla setLookAt(x, y, z, yMax, xMax)
    pub fn set_look_at(&mut self, at: Vec3, y_max: f32, x_max: f32) {
        self.wanted = at;
        self.y_max_rot_speed = y_max;
        self.x_max_rot_angle = x_max;
        self.look_at_cooldown = 2;
    }
    pub fn is_looking_at_target(&self) -> bool {
        self.look_at_cooldown > 0
    }
    fn x_rot_d(&self, e: &EntityBase) -> Option<f32> {
        let xd = self.wanted.x - e.pos.x;
        let yd = self.wanted.y - e.eye_y();
        let zd = self.wanted.z - e.pos.z;
        let sd = (xd * xd + zd * zd).sqrt();
        if yd.abs() > 9.999999747378752E-6 || sd.abs() > 9.999999747378752E-6 {
            Some((-(mth_atan2(yd, sd) * 57.2957763671875)) as f32)
        } else {
            None
        }
    }
    fn y_rot_d(&self, e: &EntityBase) -> Option<f32> {
        let xd = self.wanted.x - e.pos.x;
        let zd = self.wanted.z - e.pos.z;
        if zd.abs() > 9.999999747378752E-6 || xd.abs() > 9.999999747378752E-6 {
            Some((mth_atan2(zd, xd) * 57.2957763671875) as f32 - 90.0)
        } else {
            None
        }
    }
    /// vanilla LookControl.tick (`nav_done` for clampHeadRotationToBody, `max_head_y_rot`)
    pub fn tick(&mut self, e: &mut EntityBase, nav_done: bool, max_head_y_rot: f32, reset_x_rot: bool) {
        if reset_x_rot {
            e.x_rot = 0.0;
        }
        let body = e.living.as_deref().map(|l| l.y_body_rot).unwrap_or(e.y_rot);
        if self.look_at_cooldown > 0 {
            self.look_at_cooldown -= 1;
            if let Some(y) = self.y_rot_d(e) {
                e.y_head_rot = rotate_towards(e.y_head_rot, y, self.y_max_rot_speed);
            }
            if let Some(x) = self.x_rot_d(e) {
                e.x_rot = rotate_towards(e.x_rot, x, self.x_max_rot_angle);
            }
        } else {
            e.y_head_rot = rotate_towards(e.y_head_rot, body, 10.0);
        }
        if !nav_done {
            e.y_head_rot = rotate_if_necessary(e.y_head_rot, body, max_head_y_rot);
        }
    }
}

/// vanilla BodyRotationControl state.
#[derive(Clone, Debug, Default)]
pub struct BodyRotationControl {
    head_stable_time: i32,
    last_stable_y_head_rot: f32,
}

impl BodyRotationControl {
    /// vanilla clientTick (run on the server through Mob.tickHeadTurn)
    pub fn client_tick(&mut self, e: &mut EntityBase, max_head_y_rot: f32, carrying_mob_passengers: bool) {
        let xd = e.pos.x - e.old_pos.x;
        let zd = e.pos.z - e.old_pos.z;
        let moving = xd * xd + zd * zd > 2.500000277905201E-7;
        let head = e.y_head_rot;
        let yrot = e.y_rot;
        let st = e.liv();
        if moving {
            st.y_body_rot = yrot;
            let body = st.y_body_rot;
            e.y_head_rot = rotate_if_necessary(head, body, max_head_y_rot);
            self.last_stable_y_head_rot = e.y_head_rot;
            self.head_stable_time = 0;
            return;
        }
        if carrying_mob_passengers {
            return;
        }
        if (head - self.last_stable_y_head_rot).abs() > 15.0 {
            self.head_stable_time = 0;
            self.last_stable_y_head_rot = head;
            st.y_body_rot = rotate_if_necessary(st.y_body_rot, head, max_head_y_rot);
        } else {
            self.head_stable_time += 1;
            if self.head_stable_time > 10 {
                let t = self.head_stable_time - 10;
                let frac = (t as f32 / 10.0).clamp(0.0, 1.0);
                let remaining = max_head_y_rot * (1.0 - frac);
                st.y_body_rot = rotate_if_necessary(st.y_body_rot, head, remaining);
            }
        }
    }
}

/// vanilla Mob.lookAt(entity, yMax, xMax) (instant rotation toward a target eye position).
pub fn mob_look_at(e: &mut EntityBase, target: Vec3, target_eye_y: f64, y_max: f32, x_max: f32) {
    let xd = target.x - e.pos.x;
    let zd = target.z - e.pos.z;
    let yd = target_eye_y - e.eye_y();
    let sd = (xd * xd + zd * zd).sqrt();
    let y_rot_d = (mth_atan2(zd, xd) * 57.2957763671875) as f32 - 90.0;
    let x_rot_d = (-(mth_atan2(yd, sd) * 57.2957763671875)) as f32;
    // vanilla Mob.rotlerp: clamp only (no 0..360 wrap, unlike MoveControl.rotlerp)
    let lerp = |a: f32, b: f32, max: f32| a + wrap_degrees(b - a).clamp(-max, max);
    e.x_rot = lerp(e.x_rot, x_rot_d, x_max);
    e.y_rot = lerp(e.y_rot, y_rot_d, y_max);
}

/// vanilla MoveControl.isWalkable helper: the walk evaluator's path type at (x+dx, blockY, z+dz).
pub fn is_walkable(e: &EntityBase, ctx: &Ctx, dx: f32, dz: f32) -> bool {
    let p = BlockPos::new(floor(e.pos.x + dx as f64), floor(e.pos.y), floor(e.pos.z + dz as f64));
    crate::entity::ai::nav::walk::path_type_static(&*ctx.level, ctx.level.dim.min_y, p.x, p.y, p.z)
        == crate::entity::ai::nav::PathType::Walkable
}
