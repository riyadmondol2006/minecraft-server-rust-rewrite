//! vanilla `ServerGamePacketListenerImpl.handleMovePlayer` / `handlePlayerPositionChange`:
//! speed check, server-side collision of the reported move (`Entity.move(MoverType.PLAYER)`),
//! "moved wrongly" and new-collision rollback, floating (flying) kick.
//!
//! Server-side consequences of the move: jump and movement exhaustion, fall damage
//! (`doCheckFallDamage` → `checkFallDamage` → `Block.fallOn`), known movement, fall distance
//! reset when moving up (agent A's `combat::player`).
//!
//! Not modelled: block step/inside effects for players, stuck-speed blocks (cobweb), edge
//! back-off while sneaking (the client already stays on the edge, so the server's move result
//! is the same), impulse grace time, elytra / riptide speed allowances.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_protocol::Component;
use mc_protocol::types::Vec3;

use super::Game;
use super::player::{floor, wrap_degrees};
use crate::config::properties::GameMode;
use crate::physics::collide::{Collider, CollisionContext, block_collisions, collide, no_collision};
use crate::physics::{Aabb, vec};

/// vanilla player `step_height` attribute default
const STEP_HEIGHT: f32 = 0.6;

fn collider(g: &Game, i: usize) -> Collider {
    let p = &g.players[i];
    Collider {
        pos: p.pos,
        ctx: CollisionContext { entity_bottom: Some(p.pos.y), descending: p.sneaking, is_player: true },
        border: Some(g.levels[p.level].border),
    }
}

/// vanilla `isEntityCollidingWithAnythingNew`: block shapes the new box hits that the old box
/// did not already touch.
fn colliding_with_anything_new(g: &Game, i: usize, old: &Aabb, target: Vec3) -> bool {
    let p = &g.players[i];
    let shift = vec::sub(target, p.pos);
    let new_box = p.bounding_box().moved(shift).deflate(9.999999747378752E-6);
    let old_box = old.deflate(9.999999747378752E-6);
    let who = collider(g, i);
    let mut hit = false;
    block_collisions(&g.levels[p.level], &new_box, &who.ctx, |_, s| {
        if !s.intersects(&old_box) {
            hit = true;
            return false;
        }
        true
    });
    hit
}

/// vanilla `noBlocksAround(player)`: every block in bb.inflate(0.0625).expandTowards(0,-0.55,0) is air.
fn no_blocks_around(g: &Game, i: usize) -> bool {
    let p = &g.players[i];
    let b = p.bounding_box().inflate(0.0625, 0.0625, 0.0625).expand_towards(Vec3::new(0.0, -0.55, 0.0));
    let l = &g.levels[p.level];
    for x in floor(b.min[0])..=floor(b.max[0]) {
        for y in floor(b.min[1])..=floor(b.max[1]) {
            for z in floor(b.min[2])..=floor(b.max[2]) {
                if !l.get_block(x, y, z).unwrap_or(mc_data::BlockState::AIR).is_air() {
                    return false;
                }
            }
        }
    }
    true
}

/// vanilla `Entity.move(MoverType.PLAYER, delta)` for the player's position and collision flags.
fn player_move(g: &mut Game, i: usize, delta: Vec3) {
    let li = g.players[i].level;
    if g.players[i].game_mode == GameMode::Spectator {
        // noPhysics
        let p = &mut g.players[i];
        p.pos = vec::add(p.pos, delta);
        p.horizontal_collision = false;
        p.vertical_collision_below = false;
        return;
    }
    let who = collider(g, i);
    let bb = g.players[i].bounding_box();
    let on_ground = g.players[i].on_ground;
    let movement = collide(&g.levels[li], &who, &bb, delta, STEP_HEIGHT, on_ground, &[]);
    let p = &mut g.players[i];
    let len = vec::length_sqr(movement);
    if len > 1.0E-7 || vec::length_sqr(delta) - len < 1.0E-7 {
        p.pos = vec::add(p.pos, movement);
    }
    let xc = !crate::physics::mth_equal(delta.x, movement.x);
    let zc = !crate::physics::mth_equal(delta.z, movement.z);
    p.horizontal_collision = xc || zc;
    if delta.y.abs() > 0.0 {
        let vertical = delta.y != movement.y;
        p.vertical_collision_below = vertical && delta.y < 0.0;
        p.on_ground = p.vertical_collision_below;
    }
}

/// vanilla `handleMovePlayer`; `pos`/`rot` are `None` when the packet does not carry them.
pub fn handle_move_player(g: &mut Game, i: usize, pos: Option<(f64, f64, f64)>, rot: Option<(f32, f32)>, flags: u8) {
    let p = &g.players[i];
    let (x, y, z) = pos.unwrap_or((p.pos.x, p.pos.y, p.pos.z));
    let (yr, xr) = rot.unwrap_or((p.y_rot, p.x_rot));
    // vanilla containsInvalidValues
    if !x.is_finite() || !y.is_finite() || !z.is_finite() || !yr.is_finite() || !xr.is_finite() {
        super::handlers::kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
        return;
    }
    if pos.is_some() {
        if g.players[i].received_position_this_tick {
            super::handlers::kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
            return;
        }
        g.players[i].received_position_this_tick = true;
    }
    if g.players[i].connection_ticks == 0 {
        let p = &mut g.players[i];
        p.first_good = p.pos;
        p.last_good = p.pos;
    }
    if !g.players[i].client_loaded {
        return;
    }
    // vanilla updateAwaitingTeleport
    let tick = g.tick;
    if let Some(target) = g.players[i].awaiting_teleport {
        if tick - g.players[i].awaiting_teleport_tick > 20 {
            let p = &mut g.players[i];
            let (a, b) = (p.y_rot, p.x_rot);
            p.teleport(tick, target, a, b);
        }
        let p = &mut g.players[i];
        p.y_rot = wrap_degrees(yr);
        p.x_rot = wrap_degrees(xr);
        return;
    }
    g.players[i].awaiting_teleport_tick = tick;
    // vanilla: a passenger only turns (its position follows the vehicle; agent A2 riding)
    if g.players[i].combat.vehicle.is_some() {
        let p = &mut g.players[i];
        p.y_rot = wrap_degrees(yr);
        p.x_rot = wrap_degrees(xr);
        return;
    }
    position_change(g, i, x, y, z, yr, xr, flags & 1 != 0, flags & 2 != 0);
}

/// vanilla `handlePlayerPositionChange`
#[allow(clippy::too_many_arguments)]
fn position_change(g: &mut Game, i: usize, rx: f64, ry: f64, rz: f64, ryr: f32, rxr: f32, on_ground: bool, horizontal_collision: bool) {
    let (tx, ty, tz) = (rx.clamp(-3.0E7, 3.0E7), ry.clamp(-2.0E7, 2.0E7), rz.clamp(-3.0E7, 3.0E7));
    let (tyr, txr) = (wrap_degrees(ryr), wrap_degrees(rxr));
    let start = g.players[i].pos;
    let p = &g.players[i];
    let (xd, yd, zd) = (tx - p.first_good.x, ty - p.first_good.y, tz - p.first_good.z);
    // vanilla getDeltaMovement().lengthSqr(): the server-side impulses (knockback, explosions)
    let expected = vec::length_sqr(p.combat.delta);
    let moved = xd * xd + yd * yd + zd * zd;
    let check = g.world.rules.bool("minecraft:player_movement_check");
    let p = &mut g.players[i];
    p.move_packets += 1;
    let mut delta_packets = p.move_packets - p.known_move_packets;
    if delta_packets > 5 {
        tracing::debug!("{} is sending move packets too frequently ({delta_packets} packets since last tick)", p.profile.name);
        delta_packets = 1;
    }
    // vanilla shouldCheckPlayerMovement (elytra flight is not modelled)
    if check && moved - expected > 100.0 * delta_packets as f64 {
        tracing::warn!("{} moved too quickly! {xd},{yd},{zd}", p.profile.name);
        let (a, b, pp) = (p.y_rot, p.x_rot, p.pos);
        let tick = g.tick;
        g.players[i].teleport(tick, pp, a, b);
        return;
    }
    let old_box = g.players[i].bounding_box();
    let p = &g.players[i];
    let (xd2, yd2, zd2) = (tx - p.last_good.x, ty - p.last_good.y, tz - p.last_good.z);
    let moved_upwards = yd2 > 0.0;
    if p.on_ground && !on_ground && moved_upwards {
        let li = p.level;
        let mut ctx = g.ctx(li);
        crate::combat::player::jump_from_ground(&mut ctx, i);
    }
    let p = &g.players[i];
    let stands_on_something = p.vertical_collision_below;
    player_move(g, i, Vec3::new(xd2, yd2, zd2));
    let p = &g.players[i];
    let xd3 = tx - p.pos.x;
    // vanilla quirk: `yDist3 > -0.5 || yDist3 < 0.5` is always true, so y never counts
    let yd3 = 0.0;
    let zd3 = tz - p.pos.z;
    let moved2 = xd3 * xd3 + yd3 * yd3 + zd3 * zd3;
    let fail = moved2 > 0.0625 && !p.is_creative() && !p.is_spectator();
    if fail {
        tracing::warn!("{} moved wrongly!", p.profile.name);
    }
    let target = Vec3::new(tx, ty, tz);
    let no_physics = p.is_spectator();
    if !no_physics {
        let who = collider(g, i);
        let li = g.players[i].level;
        let rollback = (fail && no_collision(&g.levels[li], &who, &old_box, &[])) || colliding_with_anything_new(g, i, &old_box, target);
        if rollback {
            let tick = g.tick;
            g.players[i].teleport(tick, start, tyr, txr);
            let d = vec::sub(g.players[i].pos, start);
            {
                let mut ctx = g.ctx(li);
                crate::combat::player::do_check_fall_damage(&mut ctx, i, d, on_ground);
            }
            g.apply_deferred();
            return;
        }
    }
    let old_chunk = g.players[i].chunk_pos();
    {
        let p = &mut g.players[i];
        p.pos = target;
        p.y_rot = tyr;
        p.x_rot = txr;
    }
    let floating = !(yd2 < -0.03125
        || stands_on_something
        || g.players[i].is_spectator()
        || g.shared.props.read().allow_flight
        || g.players[i].abilities.may_fly
        || !no_blocks_around(g, i));
    let p = &mut g.players[i];
    p.client_is_floating = floating;
    // vanilla chunkSource.move(player)
    p.tracking_dirty = true;
    // vanilla setOnGroundWithMovement(isOnGround, horizontalCollision, clientDelta)
    p.on_ground = on_ground;
    p.horizontal_collision = horizontal_collision;
    let client_delta = vec::sub(p.pos, start);
    let li = p.level;
    {
        let mut ctx = g.ctx(li);
        crate::combat::player::check_supporting_block(&mut ctx, i, on_ground, Some(client_delta));
        crate::combat::player::do_check_fall_damage(&mut ctx, i, client_delta, on_ground);
        if i < ctx.players.len() {
            // vanilla handlePlayerKnownMovement
            let p = &mut ctx.players[i];
            if vec::length_sqr(client_delta) > 9.999999747378752E-6 {
                p.last_action = std::time::Instant::now();
            }
            p.combat.known_movement = client_delta;
            if moved_upwards {
                // vanilla resetFallDistance
                p.combat.fall_distance = 0.0;
            }
            crate::combat::player::check_movement_statistics(&mut ctx, i, client_delta.x, client_delta.y, client_delta.z);
        }
    }
    g.apply_deferred();
    if i >= g.players.len() {
        return;
    }
    let p = &mut g.players[i];
    p.last_good = p.pos;
    if p.chunk_pos() != old_chunk {
        g.update_view(i);
    }
}

/// The floating check of vanilla `tickPlayer` (kick after `getMaximumFlyingTicks` = 80).
pub fn tick_floating(g: &mut Game, i: usize) -> bool {
    let p = &mut g.players[i];
    if p.client_is_floating && p.health > 0.0 {
        p.above_ground_ticks += 1;
        if p.above_ground_ticks > 80 {
            tracing::warn!("{} was kicked for floating too long!", p.profile.name);
            super::handlers::kick(g, i, Component::translatable("multiplayer.disconnect.flying", vec![]));
            return true;
        }
    } else {
        p.client_is_floating = false;
        p.above_ground_ticks = 0;
    }
    false
}
