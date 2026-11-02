//! vanilla passengers and vehicles (`Entity.startRiding` / `stopRiding` / `removePassenger`,
//! `ClientboundSetPassengersPacket`).
//!
//! OWNERSHIP: agent A2.

use mc_data::EntityKind;
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::entity::{EntityBase, Handle};
use crate::game::ctx::Ctx;

/// vanilla `Entity.stopRiding()` for an entity that is currently outside the store (being
/// ticked): detach it from its vehicle (vanilla `removeVehicle` → `vehicle.removePassenger`)
/// and tell the vehicle's trackers (`ClientboundSetPassengersPacket`).
pub fn stop_riding_entity(e: &mut EntityBase, ctx: &mut Ctx) {
    let Some(vid) = e.vehicle.take() else { return };
    e.boarding_cooldown = 60;
    if let Some(h) = ctx.level.entities.handle_of_id(vid)
        && let Some(v) = ctx.level.entities.get_mut(h)
    {
        v.base.passengers.retain(|p| *p != e.id);
        let pkt = mc_protocol::packets::play::SetPassengers { vehicle: vid, passengers: v.base.passengers.clone() };
        v.base.tracked.broadcast(&pkt);
    }
}

/// vanilla `Entity.hasIndirectPassenger(entity)`: `id` rides `e` directly or through other
/// passengers.
pub fn has_indirect_passenger(ctx: &Ctx, e: &EntityBase, id: i32) -> bool {
    let mut stack: Vec<i32> = e.passengers.clone();
    let mut seen = 0usize;
    while let Some(p) = stack.pop() {
        if p == id {
            return true;
        }
        seen += 1;
        if seen > 1024 {
            break;
        }
        if let Some(h) = ctx.level.entities.handle_of_id(p)
            && let Some(x) = ctx.level.entities.get(h)
        {
            stack.extend(x.base.passengers.iter().copied());
        }
    }
    false
}

// ---- attachment points -----------------------------------------------------------------------

/// vanilla EntityAttachment.VEHICLE of the passenger type (EntityType builders' `ridingOffset`
/// / `vehicleAttachment`; others at the feet)
pub fn vehicle_attachment_y(kind: EntityKind) -> f64 {
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
    match name.trim_start_matches("minecraft:") {
        "player" => 0.6,
        "allay" | "vex" => -0.04,
        "bogged" | "drowned" | "husk" | "parched" | "piglin" | "piglin_brute" | "skeleton" | "stray" | "zombie" | "zombie_villager"
        | "zombified_piglin" => 0.7,
        "evoker" | "illusioner" | "pillager" | "vindicator" => 0.6,
        "ghast" | "happy_ghast" => -0.5,
        "giant" => 3.75,
        "phantom" => 0.125,
        "wither_skeleton" => 0.875,
        _ => 0.0,
    }
}

fn is_minecart(kind: EntityKind) -> bool {
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
    name.ends_with("minecart")
}

/// vanilla getPassengerAttachmentPoint(passenger) relative to the vehicle position
pub fn passenger_attachment(vehicle: &EntityBase, passenger_kind: EntityKind) -> Vec3 {
    if is_minecart(vehicle.kind) {
        // AbstractMinecart: villagers / wandering traders sit lowered
        let pn = mc_data::registries::ENTITY_TYPE.name_of(passenger_kind.0 as u32).unwrap_or("");
        if pn == "minecraft:villager" || pn == "minecraft:wandering_trader" {
            return Vec3::ZERO;
        }
        return Vec3::new(0.0, 0.1875, 0.0);
    }
    // EntityAttachments default: PASSENGER at the height
    Vec3::new(0.0, vehicle.dims()[1] as f64, 0.0)
}

/// vanilla positionRider: the passenger's position on `vehicle`
pub fn riding_position(vehicle: &EntityBase, passenger_kind: EntityKind) -> Vec3 {
    let a = passenger_attachment(vehicle, passenger_kind);
    let off = vehicle_attachment_y(passenger_kind);
    Vec3::new(vehicle.pos.x + a.x, vehicle.pos.y + a.y - off, vehicle.pos.z + a.z)
}

// ---- players ----------------------------------------------------------------------------------

/// The vehicle (network id) a player rides.
pub fn player_vehicle(ctx: &Ctx, i: usize) -> Option<i32> {
    ctx.players.get(i).and_then(|p| p.combat.vehicle)
}

fn player_index(ctx: &Ctx, id: i32) -> Option<usize> {
    ctx.players.iter().position(|p| p.entity_id == id && !p.removed)
}

/// vanilla ServerPlayer.getLastClientMoveIntent of the vehicle's first passenger (a player)
pub fn player_move_intent(ctx: &Ctx, vehicle: &EntityBase) -> Option<Vec3> {
    let first = *vehicle.passengers.first()?;
    let i = player_index(ctx, first)?;
    let p = &ctx.players[i];
    let f = p.combat.last_input;
    let (fw, bw, l, r) = (f & 1 != 0, f & 2 != 0, f & 4 != 0, f & 8 != 0);
    let lateral = if l == r {
        0.0f64
    } else if l {
        1.0
    } else {
        -1.0
    };
    let forward = if fw == bw {
        0.0f64
    } else if fw {
        1.0
    } else {
        -1.0
    };
    // vanilla Entity.getInputVector(input, 1, yRot)
    let len = lateral * lateral + forward * forward;
    if len < 1.0E-7 {
        return Some(Vec3::ZERO);
    }
    let (mx, mz) = if len > 1.0 { (lateral / len.sqrt(), forward / len.sqrt()) } else { (lateral, forward) };
    let yr = p.y_rot * 0.017453292;
    let (sn, cs) = (crate::physics::mth_sin(yr as f64) as f64, crate::physics::mth_cos(yr as f64) as f64);
    Some(Vec3::new(mx * cs - mz * sn, 0.0, mz * cs + mx * sn))
}

/// SetPassengers to the vehicle's trackers and its riding players.
fn sync_passengers(ctx: &Ctx, vehicle: &EntityBase) {
    let pkt = mc_protocol::packets::play::SetPassengers { vehicle: vehicle.id, passengers: vehicle.passengers.clone() };
    vehicle.tracked.broadcast(&pkt);
    for &pid in &vehicle.passengers {
        if let Some(i) = player_index(ctx, pid)
            && !ctx.players[i].tracking.contains(&vehicle.id)
        {
            ctx.players[i].send(&pkt);
        }
    }
}

/// vanilla Player.startRiding(vehicle) for a player (not sneaking, no boarding cooldown, the
/// vehicle accepts one more passenger).
pub fn player_start_riding(ctx: &mut Ctx, i: usize, vehicle: &mut EntityBase) -> bool {
    let p = &ctx.players[i];
    if p.combat.vehicle == Some(vehicle.id) || p.sneaking || p.combat.boarding_cooldown > 0 || !vehicle.passengers.is_empty() {
        return false;
    }
    if p.combat.vehicle.is_some() {
        player_stop_riding(ctx, i);
    }
    let pid = ctx.players[i].entity_id;
    ctx.players[i].combat.vehicle = Some(vehicle.id);
    vehicle.passengers.push(pid);
    let pos = riding_position(vehicle, crate::entity::types::kind("minecraft:player"));
    ctx.players[i].pos = pos;
    sync_passengers(ctx, vehicle);
    true
}

/// vanilla Player.stopRiding (+ LivingEntity.dismountVehicle → ServerPlayer.dismountTo).
pub fn player_stop_riding(ctx: &mut Ctx, i: usize) {
    let Some(vid) = ctx.players[i].combat.vehicle.take() else { return };
    ctx.players[i].combat.boarding_cooldown = 60;
    let pid = ctx.players[i].entity_id;
    let pk = crate::entity::types::kind("minecraft:player");
    let target = match ctx.level.entities.handle_of_id(vid) {
        Some(h) => {
            let target = ctx.level.entities.get(h).map(|v| dismount_location(ctx, &v.base, pk));
            if let Some(v) = ctx.level.entities.get_mut(h) {
                v.base.passengers.retain(|p| *p != pid);
            }
            if let Some(v) = ctx.level.entities.get(h) {
                sync_passengers(ctx, &v.base);
            }
            target
        }
        None => None,
    };
    let p = &ctx.players[i];
    let to = target.unwrap_or(p.pos);
    let (yr, xr) = (p.y_rot, p.x_rot);
    let tick = ctx.tick;
    ctx.players[i].teleport(tick, to, yr, xr);
    // the client also needs the empty passenger list when the vehicle was not found
    if target.is_none() {
        ctx.players[i].send(&mc_protocol::packets::play::SetPassengers { vehicle: vid, passengers: Vec::new() });
    }
}

/// vanilla Entity.getDismountLocationForPassenger (minecarts: DismountHelper offsets around the
/// motion direction; others: on top of the vehicle)
pub fn dismount_location(ctx: &Ctx, vehicle: &EntityBase, passenger: EntityKind) -> Vec3 {
    let top = Vec3::new(vehicle.pos.x, vehicle.bb().max[1], vehicle.pos.z);
    if !is_minecart(vehicle.kind) {
        return top;
    }
    let flipped = ctx
        .level
        .entities
        .handle_of_id(vehicle.id)
        .and_then(|h| ctx.level.entities.get(h))
        .and_then(|x| x.logic_as::<crate::entity::types::minecart::Minecart>())
        .is_some_and(|m| m.flipped);
    let dir = direction_from_y_rot(vehicle.y_rot);
    let forward = if flipped { crate::entity::dismount::clockwise(opposite(dir)) } else { crate::entity::dismount::clockwise(dir) };
    let [w, h, _] = passenger.dimensions();
    let reach = (w.min(1.0) / 2.0) as f64;
    let bp = vehicle.block_position();
    // vanilla POSE_DISMOUNT_HEIGHTS[STANDING] = 0, 1, -1
    for dy in [0, 1, -1] {
        for (ox, oz) in crate::entity::dismount::offsets_for_direction(forward) {
            let t = BlockPos::new(bp.x + ox, bp.y + dy, bp.z + oz);
            let floor = crate::entity::dismount::block_floor_height(ctx, t);
            if crate::entity::dismount::is_block_floor_valid(floor) {
                let loc = Vec3::new(t.x as f64 + 0.5, t.y as f64 + floor, t.z as f64 + 0.5);
                let bb = crate::physics::Aabb::new(loc.x - reach, loc.y, loc.z - reach, loc.x + reach, loc.y + h as f64, loc.z + reach);
                if crate::entity::dismount::box_free(ctx, &bb) && crate::entity::dismount::border_contains(ctx, &bb) {
                    return loc;
                }
            }
        }
    }
    top
}

fn opposite(d: Direction) -> Direction {
    match d {
        Direction::North => Direction::South,
        Direction::South => Direction::North,
        Direction::East => Direction::West,
        Direction::West => Direction::East,
        Direction::Up => Direction::Down,
        Direction::Down => Direction::Up,
    }
}

/// vanilla Direction.fromYRot
fn direction_from_y_rot(y_rot: f32) -> Direction {
    let i = crate::physics::floor((y_rot / 90.0) as f64 + 0.5) & 3;
    match i {
        0 => Direction::South,
        1 => Direction::West,
        2 => Direction::North,
        _ => Direction::East,
    }
}

/// The player input packet (vanilla handlePlayerInput: lastClientInput + shift key).
pub fn on_player_input(ctx_players: &mut crate::game::player::Player, flags: u8) {
    ctx_players.combat.last_input = flags;
}

// ---- entities ---------------------------------------------------------------------------------

/// vanilla Entity.startRiding(vehicle) for an entity rider (both outside the store or the
/// vehicle mid-tick): not sneaking, no cooldown, one passenger for minecarts.
pub fn start_riding(ctx: &mut Ctx, rider: &mut EntityBase, vehicle: &mut EntityBase) -> bool {
    if rider.vehicle == Some(vehicle.id)
        || rider.boarding_cooldown > 0
        || !vehicle.passengers.is_empty()
        || rider.passengers.contains(&vehicle.id)
    {
        return false;
    }
    if rider.vehicle.is_some() {
        stop_riding_entity(rider, ctx);
    }
    rider.vehicle = Some(vehicle.id);
    vehicle.passengers.push(rider.id);
    rider.pos = riding_position(vehicle, rider.kind);
    sync_passengers(ctx, vehicle);
    true
}

/// vanilla Entity.ejectPassengers (the vehicle is outside the store)
pub fn eject_passengers(ctx: &mut Ctx, vehicle: &mut EntityBase) {
    let list = std::mem::take(&mut vehicle.passengers);
    if list.is_empty() {
        return;
    }
    for pid in list {
        if let Some(i) = player_index(ctx, pid) {
            ctx.players[i].combat.vehicle = None;
            ctx.players[i].combat.boarding_cooldown = 60;
            let to = dismount_location(ctx, vehicle, crate::entity::types::kind("minecraft:player"));
            let (yr, xr) = (ctx.players[i].y_rot, ctx.players[i].x_rot);
            let tick = ctx.tick;
            ctx.players[i].teleport(tick, to, yr, xr);
        } else if let Some(h) = ctx.level.entities.handle_of_id(pid) {
            let to = ctx.level.entities.get(h).map(|x| dismount_location(ctx, vehicle, x.base.kind));
            if let Some(x) = ctx.level.entities.get_mut(h) {
                x.base.vehicle = None;
                x.base.boarding_cooldown = 60;
                if let Some(to) = to
                    && x.base.living.is_some()
                {
                    x.base.pos = to;
                    x.base.old_pos = to;
                    x.base.needs_sync = true;
                }
            }
        }
    }
    sync_passengers(ctx, vehicle);
}

/// Whether the main tick loop skips this entity (vanilla: a passenger of a live vehicle that
/// still lists it ticks through `tickPassenger`).
pub fn ticks_as_passenger(ctx: &Ctx, e: &EntityBase) -> bool {
    let Some(vid) = e.vehicle else { return false };
    ctx.level
        .entities
        .handle_of_id(vid)
        .and_then(|h| ctx.level.entities.get(h))
        .is_some_and(|v| v.base.removed.is_none() && v.base.passengers.contains(&e.id))
}

/// vanilla ServerLevel.tickPassenger for the passengers of `vehicle` (after its tick):
/// entities `rideTick` (delta = 0, tick, positionRider), players are positioned and dismount
/// when sneaking (Player.rideTick → wantsToStopRiding).
pub fn tick_passengers(ctx: &mut Ctx, vehicle: Handle) {
    let Some(v) = ctx.level.entities.get(vehicle) else { return };
    let vid = v.base.id;
    let list = v.base.passengers.clone();
    for pid in list {
        if let Some(i) = player_index(ctx, pid) {
            if ctx.players[i].combat.vehicle != Some(vid) {
                if let Some(v) = ctx.level.entities.get_mut(vehicle) {
                    v.base.passengers.retain(|p| *p != pid);
                }
                continue;
            }
            if ctx.players[i].sneaking {
                player_stop_riding(ctx, i);
                ctx.players[i].sneaking = false;
                ctx.players[i].entity_data_dirty = true;
                continue;
            }
            if let Some(v) = ctx.level.entities.get(vehicle) {
                let pos = riding_position(&v.base, crate::entity::types::kind("minecraft:player"));
                ctx.players[i].pos = pos;
            }
            continue;
        }
        let Some(ph) = ctx.level.entities.handle_of_id(pid) else {
            if let Some(v) = ctx.level.entities.get_mut(vehicle) {
                v.base.passengers.retain(|p| *p != pid);
            }
            continue;
        };
        let Some(mut p) = ctx.level.entities.take(ph) else { continue };
        if p.base.removed.is_some() || p.base.vehicle != Some(vid) {
            p.base.vehicle = None;
            ctx.level.entities.put_back(ph, p);
            if let Some(v) = ctx.level.entities.get_mut(vehicle) {
                v.base.passengers.retain(|x| *x != pid);
            }
            continue;
        }
        // vanilla rideTick: setDeltaMovement(ZERO); tick(); positionRider
        p.base.delta = Vec3::ZERO;
        p.tick(ctx);
        if p.base.vehicle == Some(vid)
            && let Some(v) = ctx.level.entities.get(vehicle)
        {
            p.base.pos = riding_position(&v.base, p.base.kind);
        }
        let removed = p.base.removed.is_some();
        ctx.level.entities.put_back(ph, p);
        if removed {
            ctx.remove_entity(ph);
        }
    }
}
