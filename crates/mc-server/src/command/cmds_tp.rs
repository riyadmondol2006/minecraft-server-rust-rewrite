//! vanilla `TeleportCommand` (`/teleport`, `/tp`) on the parsed command tree: every form
//! (`<location>`, `<destination>`, `<targets> <location> [<rotation> | facing <pos> | facing
//! entity <entity> [<anchor>]]`, `<targets> <destination>`), relative coordinates and rotation
//! (`Relative` flags in `ClientboundPlayerPositionPacket` like vanilla), the source level
//! (`execute in … run tp` changes the dimension of players and entities), `ClientboundPlayerLookAt`
//! for `facing`, the `%f` feedback of `CommandResponseTracker`.
//!
//! OWNERSHIP: gameplay (commands).

use mc_data::packets::play::clientbound as cb;
use mc_protocol::Component;
use mc_protocol::codec::{Decode, Encode, Reader, Result as PResult, WriteExt};
use mc_protocol::packets::play;
use mc_protocol::types::Vec3;

use super::args::{Arg, Coordinates};
use super::exec::{self, Res, success, t, tr};
use super::reader::{CResult, CmdError};
use super::source::{CmdSource, Target};
use super::tree::ParsedContext;
use crate::game::Game;

/// vanilla `Relative` bits (`ClientboundPlayerPositionPacket` / `TeleportTransition`)
pub mod rel {
    pub const X: i32 = 1;
    pub const Y: i32 = 1 << 1;
    pub const Z: i32 = 1 << 2;
    pub const Y_ROT: i32 = 1 << 3;
    pub const X_ROT: i32 = 1 << 4;
    pub const DELTA_X: i32 = 1 << 5;
    pub const DELTA_Y: i32 = 1 << 6;
    pub const DELTA_Z: i32 = 1 << 7;
}

/// vanilla `ClientboundPlayerLookAtPacket`
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerLookAt {
    /// `EntityAnchorArgument.Anchor` ordinal (0 feet, 1 eyes)
    pub from_anchor: i32,
    pub pos: Vec3,
    /// (entity id, its anchor) when looking at an entity
    pub at_entity: Option<(i32, i32)>,
}

impl Encode for PlayerLookAt {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.from_anchor);
        w.put_f64(self.pos.x);
        w.put_f64(self.pos.y);
        w.put_f64(self.pos.z);
        match self.at_entity {
            Some((id, anchor)) => {
                w.put_u8(1);
                w.put_varint(id);
                w.put_varint(anchor);
            }
            None => w.put_u8(0),
        }
    }
}
impl Decode for PlayerLookAt {
    fn decode(r: &mut Reader<'_>) -> PResult<Self> {
        let from_anchor = r.varint()?;
        let pos = Vec3::new(r.f64()?, r.f64()?, r.f64()?);
        let at_entity = if r.u8()? != 0 { Some((r.varint()?, r.varint()?)) } else { None };
        Ok(PlayerLookAt { from_anchor, pos, at_entity })
    }
}
mc_protocol::impl_packet!(PlayerLookAt = cb::PLAYER_LOOK_AT, "player_look_at");

/// vanilla `String.format(Locale.ROOT, "%f", v)`: Java's `Formatter` rounds the shortest
/// decimal representation (`Double.toString` digits) HALF_UP to six decimals.
pub fn format_double(v: f64) -> String {
    if !v.is_finite() {
        return if v.is_nan() {
            "NaN".into()
        } else if v > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let neg = v.is_sign_negative();
    // Rust's Display is the shortest round-trip representation, never in exponent form
    let s = format!("{}", v.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let mut digits: Vec<u8> = int.bytes().chain(frac.bytes().chain(std::iter::repeat(b'0')).take(6)).collect();
    if frac.as_bytes().get(6).is_some_and(|d| *d >= b'5') {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let split = digits.len() - 6;
    let out = format!("{}.{}", String::from_utf8_lossy(&digits[..split]), String::from_utf8_lossy(&digits[split..]));
    if neg { format!("-{out}") } else { out }
}

/// Where a `facing` clause makes the targets look.
enum LookAt {
    Pos(Vec3),
    /// (entity, its anchor: 0 feet / 1 eyes)
    Entity(Target, i32),
}

/// `/teleport` / `/tp`
pub fn teleport(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets: Vec<Target> = if c.has("targets") { exec::entities(g, c, s, "targets")? } else { vec![exec::source_entity(s)?] };
    if c.has("destination") {
        let dest = exec::entity(g, c, s, "destination")?;
        let (dl, dpos, dyr, dxr) = exec::target_pos(g, dest).ok_or_else(|| tr("argument.entity.notfound.entity", vec![]))?;
        for &tg in &targets {
            perform(g, s, tg, dl, dpos, 0, dyr, dxr, None)?;
        }
        let dn = exec::display_name(g, dest);
        let msg = if targets.len() == 1 {
            Component::translatable("commands.teleport.success.entity.single", vec![exec::display_name(g, targets[0]), dn])
        } else {
            Component::translatable("commands.teleport.success.entity.multiple", vec![t(targets.len().to_string()), dn])
        };
        success(g, s, msg, true);
        return Ok(targets.len() as i32);
    }
    let co = match exec::arg(c, "location")? {
        Arg::Coords(co) => *co,
        _ => return Err(CmdError::new(t("argument location is not a position"))),
    };
    let pos = exec::position(g, &co, s);
    let (rx, ry, rz) = match co {
        Coordinates::World(x, y, z) => (x.relative, y.relative, z.relative),
        // LocalCoordinates.isXRelative() etc. are true
        Coordinates::Local(..) => (true, true, true),
    };
    // RotationArgument: (yaw, _, pitch) coordinates; relative yaw / pitch flags
    let rotation = if c.has("rotation") {
        let (xr, yr) = exec::rotation(c, s, "rotation")?;
        let (yaw_rel, pitch_rel) = match exec::arg(c, "rotation")? {
            Arg::Coords(Coordinates::World(yaw, _, pitch)) => (yaw.relative, pitch.relative),
            _ => (false, false),
        };
        Some((yr, xr, yaw_rel, pitch_rel))
    } else {
        None
    };
    let look = if c.has("facingLocation") {
        Some(LookAt::Pos(exec::vec3(g, c, s, "facingLocation")?))
    } else if c.has("facingEntity") {
        let e = exec::entity(g, c, s, "facingEntity")?;
        let anchor = if c.has("facingAnchor") { anchor_arg(c, "facingAnchor")? } else { 0 };
        Some(LookAt::Entity(e, anchor))
    } else {
        None
    };
    for &tg in &targets {
        let (tl, _, cur_y, cur_x) = exec::target_pos(g, tg).ok_or_else(|| tr("argument.entity.notfound.entity", vec![]))?;
        let same_dim = tl == s.level;
        // vanilla getRelatives(destination, rotation, sameDimension)
        let mut flags = 0;
        if rx {
            flags |= rel::DELTA_X;
        }
        if ry {
            flags |= rel::DELTA_Y;
        }
        if rz {
            flags |= rel::DELTA_Z;
        }
        if same_dim {
            if rx {
                flags |= rel::X;
            }
            if ry {
                flags |= rel::Y;
            }
            if rz {
                flags |= rel::Z;
            }
        }
        let (yr, xr) = match rotation {
            None => {
                flags |= rel::Y_ROT | rel::X_ROT;
                (cur_y, cur_x)
            }
            Some((yr, xr, yrel, xrel)) => {
                if yrel {
                    flags |= rel::Y_ROT;
                }
                if xrel {
                    flags |= rel::X_ROT;
                }
                (yr, xr)
            }
        };
        perform(g, s, tg, s.level, pos, flags, yr, xr, look.as_ref())?;
    }
    let msg = if targets.len() == 1 {
        Component::translatable(
            "commands.teleport.success.location.single",
            vec![exec::display_name(g, targets[0]), t(format_double(pos.x)), t(format_double(pos.y)), t(format_double(pos.z))],
        )
    } else {
        Component::translatable(
            "commands.teleport.success.location.multiple",
            vec![t(targets.len().to_string()), t(format_double(pos.x)), t(format_double(pos.y)), t(format_double(pos.z))],
        )
    };
    success(g, s, msg, true);
    Ok(targets.len() as i32)
}

/// `EntityAnchorArgument` value (0 feet, 1 eyes)
fn anchor_arg(c: &ParsedContext, name: &str) -> CResult<i32> {
    match exec::arg(c, name)? {
        Arg::Anchor(eyes) => Ok(*eyes as i32),
        _ => Ok(0),
    }
}

/// vanilla `TeleportCommand.performTeleport` (`flags` = the `Relative` set; `x`/`y`/`z`,
/// `y_rot`/`x_rot` absolute values like the command computed them)
#[allow(clippy::too_many_arguments)]
fn perform(
    g: &mut Game,
    s: &CmdSource,
    tg: Target,
    level: usize,
    p: Vec3,
    flags: i32,
    y_rot: f32,
    x_rot: f32,
    look: Option<&LookAt>,
) -> CResult<()> {
    // vanilla Level.isInSpawnableBounds(BlockPos.containing(x, y, z))
    let bp = crate::predicate::block::block_pos_containing(p.x, p.y, p.z);
    if !(bp.x.abs() < 30_000_000 && bp.z.abs() < 30_000_000 && bp.y > -20_000_000 && bp.y < 20_000_000) {
        return Err(tr("commands.teleport.invalidPosition", vec![]));
    }
    let Some((cur_level, cur, cur_y, cur_x)) = exec::target_pos(g, tg) else { return Ok(()) };
    let rel_x = if flags & rel::X != 0 { p.x - cur.x } else { p.x };
    let rel_y = if flags & rel::Y != 0 { p.y - cur.y } else { p.y };
    let rel_z = if flags & rel::Z != 0 { p.z - cur.z } else { p.z };
    let rot_y = crate::physics::wrap_degrees(if flags & rel::Y_ROT != 0 { y_rot - cur_y } else { y_rot });
    let rot_x = crate::physics::wrap_degrees(if flags & rel::X_ROT != 0 { x_rot - cur_x } else { x_rot });
    // PositionMoveRotation.calculateAbsolute
    let abs = Vec3::new(
        if flags & rel::X != 0 { cur.x + rel_x } else { rel_x },
        if flags & rel::Y != 0 { cur.y + rel_y } else { rel_y },
        if flags & rel::Z != 0 { cur.z + rel_z } else { rel_z },
    );
    let abs_y = if flags & rel::Y_ROT != 0 { cur_y + rot_y } else { rot_y };
    let abs_x = (if flags & rel::X_ROT != 0 { cur_x + rot_x } else { rot_x }).clamp(-90.0, 90.0);
    match tg {
        Target::Player(i) => {
            if crate::entity::riding::player_vehicle(&g.ctx(cur_level), i).is_some() {
                let mut ctx = g.ctx(cur_level);
                crate::entity::riding::player_stop_riding(&mut ctx, i);
            }
            if level != cur_level {
                g.change_dimension(i, level, abs, abs_y, abs_x);
            } else {
                let tick = g.tick;
                let pl = &mut g.players[i];
                pl.awaiting_teleport_tick = tick;
                pl.teleport_id = if pl.teleport_id + 1 == i32::MAX { 0 } else { pl.teleport_id + 1 };
                pl.pos = abs;
                pl.y_rot = abs_y;
                pl.x_rot = abs_x;
                pl.awaiting_teleport = Some(abs);
                pl.send(&play::PlayerPosition {
                    teleport_id: pl.teleport_id,
                    change: play::PosMoveRot { pos: Vec3::new(rel_x, rel_y, rel_z), delta: Vec3::ZERO, y_rot: rot_y, x_rot: rot_x },
                    relatives: flags,
                });
                pl.tracking_dirty = true;
                g.update_view(i);
            }
            if let Some(l) = look {
                look_at_player(g, s, i, l);
            }
            // LivingEntity, not fall flying: no vertical motion, on ground
            g.players[i].on_ground = true;
        }
        Target::Entity { level: el, id } => {
            if level != el {
                let Some(h) = g.levels[el].entities.handle_of_id(id) else { return Ok(()) };
                crate::entity::portal::move_entity_to_level(g, el, h, level, abs, abs_y, abs_x);
                return Ok(());
            }
            let li = el;
            let Some(h) = g.levels[li].entities.handle_of_id(id) else { return Ok(()) };
            {
                let mut ctx = g.ctx(li);
                if let Some(e) = ctx.level.entities.get_mut(h) {
                    let b = &mut e.base;
                    b.pos = abs;
                    b.old_pos = abs;
                    b.y_rot = abs_y;
                    b.x_rot = abs_x;
                    b.delta = Vec3::new(
                        if flags & rel::DELTA_X != 0 { b.delta.x } else { 0.0 },
                        if flags & rel::DELTA_Y != 0 { b.delta.y } else { 0.0 },
                        if flags & rel::DELTA_Z != 0 { b.delta.z } else { 0.0 },
                    );
                    b.y_head_rot = abs_y;
                    // performTeleport: no vertical motion, on ground (living: unless fall flying)
                    b.delta = Vec3::new(b.delta.x, 0.0, b.delta.z);
                    b.on_ground = true;
                    b.needs_sync = true;
                    b.sync_position = true;
                    if let Some(m) = e.logic.mob_mut() {
                        // PathfinderMob: navigation.stop()
                        m.nav.stop();
                    }
                }
                ctx.level.entities.update_section(h);
                ctx.update_entity_viewers(h);
            }
            if let Some(l) = look {
                look_at_entity(g, s, li, h, l);
            }
        }
    }
    Ok(())
}

/// vanilla `EntityAnchorArgument.Anchor.apply(entity)`
fn anchor_pos(g: &Game, tg: Target, anchor: i32) -> Option<Vec3> {
    let (_, p, _, _) = exec::target_pos(g, tg)?;
    if anchor == 1 {
        let eye = super::source::target_eye_height(g, tg);
        return Some(Vec3::new(p.x, p.y + eye as f64, p.z));
    }
    Some(p)
}

/// vanilla `Entity.lookAt(anchor, pos)`: the rotation from `from` towards `pos`
fn look_rotation(from: Vec3, pos: Vec3) -> (f32, f32) {
    let (xd, yd, zd) = (pos.x - from.x, pos.y - from.y, pos.z - from.z);
    let sd = (xd * xd + zd * zd).sqrt();
    let x_rot = crate::physics::wrap_degrees((-(crate::physics::mth_atan2(yd, sd) * 57.2957763671875)) as f32);
    let y_rot = crate::physics::wrap_degrees((crate::physics::mth_atan2(zd, xd) * 57.2957763671875) as f32 - 90.0);
    (y_rot, x_rot)
}

/// vanilla `LookAt.perform` for a player target (`ServerPlayer.lookAt` + the look-at packet)
fn look_at_player(g: &mut Game, s: &CmdSource, i: usize, l: &LookAt) {
    let from_anchor = if s.anchor_eyes { 1 } else { 0 };
    let Some(from) = anchor_pos(g, Target::Player(i), from_anchor) else { return };
    let (pos, at_entity) = match *l {
        LookAt::Pos(p) => (p, None),
        LookAt::Entity(e, anchor) => {
            let Some(p) = anchor_pos(g, e, anchor) else { return };
            let id = match e {
                Target::Player(j) => g.players[j].entity_id,
                Target::Entity { id, .. } => id,
            };
            (p, Some((id, anchor)))
        }
    };
    let (yr, xr) = look_rotation(from, pos);
    let p = &mut g.players[i];
    p.y_rot = yr;
    p.x_rot = xr;
    p.tracking_dirty = true;
    p.send(&PlayerLookAt { from_anchor, pos, at_entity });
}

/// vanilla `LookAt.perform` for an entity target (`Entity.lookAt`)
fn look_at_entity(g: &mut Game, s: &CmdSource, li: usize, h: crate::entity::Handle, l: &LookAt) {
    let target = match *l {
        LookAt::Pos(p) => Some(p),
        LookAt::Entity(e, anchor) => anchor_pos(g, e, anchor),
    };
    let Some(pos) = target else { return };
    let from_anchor = if s.anchor_eyes { 1 } else { 0 };
    let Some(e) = g.levels[li].entities.get_mut(h) else { return };
    let b = &mut e.base;
    let from = if from_anchor == 1 { b.eye_pos() } else { b.pos };
    let (yr, xr) = look_rotation(from, pos);
    b.y_rot = yr;
    b.x_rot = xr;
    b.y_head_rot = yr;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_percent_f() {
        assert_eq!(format_double(0.5), "0.500000");
        assert_eq!(format_double(151.0), "151.000000");
        assert_eq!(format_double(-3.25), "-3.250000");
        assert_eq!(format_double(1.0000005), "1.000001");
        assert_eq!(format_double(0.1), "0.100000");
        assert_eq!(format_double(2.9999996), "3.000000");
        assert_eq!(format_double(1.0e7), "10000000.000000");
    }

    #[test]
    fn look_rotation_matches_vanilla_formula() {
        // looking +z (south) is yaw 0, looking +x (east) is yaw -90, straight down pitch 90
        // (Mth.atan2 is vanilla's approximation: tiny offsets like -7.6e-6 are expected)
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let (y, x) = look_rotation(Vec3::ZERO, Vec3::new(0.0, 0.0, 5.0));
        assert!(near(y, 0.0) && near(x, 0.0), "{y} {x}");
        assert!(near(look_rotation(Vec3::ZERO, Vec3::new(5.0, 0.0, 0.0)).0, -90.0));
        assert!(near(look_rotation(Vec3::ZERO, Vec3::new(0.0, -5.0, 0.0)).1, 90.0));
    }
}
