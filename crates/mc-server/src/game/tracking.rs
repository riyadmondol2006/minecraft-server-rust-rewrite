//! Entity tracking (vanilla `ChunkMap.TrackedEntity` + `ServerEntity`), shared by entities and
//! players.
//!
//! OWNERSHIP: architect (core). Agent A adds per-type pairing data (equipment, attributes,
//! passengers) through `EntityLogic` hooks, not here.
//!
//! * visibility: within `min(type range × entity-broadcast-range-percentage, view × 16)`
//!   horizontally, in a chunk the viewer has received, re-checked when the entity changes
//!   section or the viewer moves (vanilla `ChunkMap.tick` / `ChunkMap.move`);
//! * `send_changes`: rotation/position deltas (`VecDeltaCodec` 1/4096 units, full sync after
//!   400 updates, on-ground changes or overflow), velocity (`trackDeltas`), dirty synched data,
//!   head rotation, and `syncVelocity` motion to trackers and self — ported from 26.3
//!   `ServerEntity.sendChanges`.

use mc_data::EntityKind;
use mc_protocol::Packet;
use mc_protocol::codec::pack_degrees;
use mc_protocol::packets::play::{self, PositionPath, VecDelta};
use mc_protocol::types::Vec3;

use super::ctx::Ctx;
use crate::entity::{Entity, Handle};
use crate::net::conn::Outbound;
use crate::physics::vec;

/// vanilla UpdateInterval: periodic(n) or NEVER (`Integer.MAX_VALUE` interval)
#[derive(Clone, Copy, Debug)]
pub struct UpdateInterval(pub u32);

impl UpdateInterval {
    pub fn test(self, tick: i32) -> bool {
        self.0 != u32::MAX && self.0 != 0 && tick.rem_euclid(self.0 as i32) == 0
    }
    pub fn next_interval(self, tick: i32) -> i32 {
        if self.0 == u32::MAX || self.0 == 0 {
            return 0;
        }
        let p = self.0 as i32;
        (tick / p) * p + p
    }
}

/// vanilla `EntityTypes` built with `dontTrackDeltas()`.
fn tracks_deltas(kind: EntityKind) -> bool {
    !matches!(
        mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or(""),
        "minecraft:bat"
            | "minecraft:cushion"
            | "minecraft:end_crystal"
            | "minecraft:evoker_fangs"
            | "minecraft:glow_item_frame"
            | "minecraft:item_frame"
            | "minecraft:leash_knot"
            | "minecraft:llama_spit"
            | "minecraft:painting"
            | "minecraft:wither"
            | "minecraft:player"
    )
}

/// vanilla ServerEntity sync state.
#[derive(Clone, Debug)]
pub struct ServerEntity {
    /// VecDeltaCodec base (1/4096 blocks)
    pub base: (i64, i64, i64),
    pub base_pos: Vec3,
    pub last_y_rot: i8,
    pub last_x_rot: i8,
    pub last_head: i8,
    pub last_movement: Vec3,
    pub tick_count: i32,
    pub teleport_delay: i32,
    pub was_on_ground: bool,
    pub initialized: bool,
}

impl Default for ServerEntity {
    fn default() -> Self {
        ServerEntity {
            base: (0, 0, 0),
            base_pos: Vec3::ZERO,
            last_y_rot: 0,
            last_x_rot: 0,
            last_head: 0,
            last_movement: Vec3::ZERO,
            tick_count: 0,
            teleport_delay: 0,
            was_on_ground: false,
            initialized: false,
        }
    }
}

/// vanilla VecDeltaCodec.encode
fn encode(v: f64) -> i64 {
    mc_protocol::types::java_round(v * 4096.0)
}

/// Tracking of one entity: who sees it and what they were last sent.
#[derive(Clone)]
pub struct TrackedState {
    /// (viewer entity id, connection) — vanilla `seenBy`
    pub seen_by: Vec<(i32, Outbound)>,
    pub sync: ServerEntity,
    /// tracking range in blocks (vanilla clientTrackingRange * 16), before range scaling
    pub range: i32,
    pub interval: UpdateInterval,
    pub track_delta: bool,
    /// vanilla `lastSectionPos` (section key); `None` = never tracked
    pub last_section: Option<i64>,
}

impl std::fmt::Debug for TrackedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let viewers: Vec<i32> = self.seen_by.iter().map(|(id, _)| *id).collect();
        f.debug_struct("TrackedState").field("seen_by", &viewers).field("sync", &self.sync).field("range", &self.range).finish()
    }
}

impl TrackedState {
    pub fn for_kind(kind: EntityKind) -> TrackedState {
        let p = kind.properties();
        let interval = if p.update_interval >= i32::MAX as u32 { u32::MAX } else { p.update_interval };
        TrackedState {
            seen_by: Vec::new(),
            sync: ServerEntity::default(),
            range: p.tracking_range as i32 * 16,
            interval: UpdateInterval(interval),
            track_delta: tracks_deltas(kind),
            last_section: None,
        }
    }
    /// vanilla sendToTrackingPlayers
    pub fn broadcast<P: Packet>(&self, p: &P) {
        if self.seen_by.is_empty() {
            return;
        }
        let payload = mc_protocol::encode_packet(p);
        for (_, o) in &self.seen_by {
            o.send_payload(payload.clone());
        }
    }
    pub fn broadcast_payload(&self, payload: &[u8]) {
        for (_, o) in &self.seen_by {
            o.send_payload(payload.to_vec());
        }
    }
    pub fn is_seen_by(&self, viewer_eid: i32) -> bool {
        self.seen_by.iter().any(|(e, _)| *e == viewer_eid)
    }
    /// Initialize the sync state from the current entity state (vanilla ServerEntity ctor).
    pub fn init_sync(&mut self, pos: Vec3, delta: Vec3, y_rot: f32, x_rot: f32, head: f32, on_ground: bool) {
        let s = &mut self.sync;
        s.base = (encode(pos.x), encode(pos.y), encode(pos.z));
        s.base_pos = pos;
        s.last_movement = delta;
        s.last_y_rot = pack_degrees(y_rot);
        s.last_x_rot = pack_degrees(x_rot);
        s.last_head = pack_degrees(head);
        s.was_on_ground = on_ground;
        s.initialized = true;
    }
}

/// What `send_changes` needs from the tracked thing (entity or player).
pub struct SyncView {
    pub id: i32,
    pub pos: Vec3,
    pub delta: Vec3,
    pub y_rot: f32,
    pub x_rot: f32,
    pub head: f32,
    pub on_ground: bool,
    pub needs_sync: bool,
    pub sync_position: bool,
    pub requires_precise_position: bool,
    pub data_dirty: bool,
    pub is_item: bool,
    pub vertical_collision: bool,
    pub horizontal_collision: bool,
    pub is_passenger: bool,
}

/// Output of [`send_changes`]: packets for trackers, data to flush, and motion for self.
#[derive(Default)]
pub struct Changes {
    pub to_trackers: Vec<Vec<u8>>,
    pub send_dirty_data: bool,
    pub clear_needs_sync: bool,
    pub clear_sync_position: bool,
}

/// vanilla `VecDeltaCodec.encodingPrecisionLoss`
fn precision_loss(v: f64) -> f64 {
    v - encode(v) as f64 / 4096.0
}

/// vanilla ServerEntity.sendChanges (positional/rotational part; data is flushed by the caller
/// where vanilla calls sendDirtyEntityData).
pub fn send_changes(t: &mut TrackedState, v: &SyncView) -> Changes {
    let mut out = Changes::default();
    let s = &mut t.sync;
    if !s.initialized {
        let (p, d) = (v.pos, v.delta);
        t.init_sync(p, d, v.y_rot, v.x_rot, v.head, v.on_ground);
    }
    let s = &mut t.sync;
    if v.sync_position {
        s.tick_count = t.interval.next_interval(s.tick_count);
        out.clear_sync_position = true;
    }
    if v.needs_sync || t.interval.test(s.tick_count) || v.data_dirty {
        let yr = pack_degrees(v.y_rot);
        let xr = pack_degrees(v.x_rot);
        let send_rot = (yr as i32 - s.last_y_rot as i32).abs() >= 1 || (xr as i32 - s.last_x_rot as i32).abs() >= 1;
        if v.is_passenger {
            if send_rot {
                out.to_trackers.push(mc_protocol::encode_packet(&play::MoveEntityRot {
                    id: v.id,
                    on_ground: v.on_ground,
                    y_rot: yr,
                    x_rot: xr,
                }));
                s.last_y_rot = yr;
                s.last_x_rot = xr;
            }
            s.base = (encode(v.pos.x), encode(v.pos.y), encode(v.pos.z));
            s.base_pos = v.pos;
            out.send_dirty_data = true;
        } else {
            s.teleport_delay += 1;
            let cur = (encode(v.pos.x), encode(v.pos.y), encode(v.pos.z));
            let (dx, dy, dz) = (cur.0 - s.base.0, cur.1 - s.base.1, cur.2 - s.base.2);
            // vanilla: positionCodec.delta(currentPosition).lengthSqr() >= 7.62939453125E-6
            // (VecDeltaCodec keeps the exact base Vec3; only the encoded delta is quantized)
            let fdx = v.pos.x - s.base_pos.x;
            let fdy = v.pos.y - s.base_pos.y;
            let fdz = v.pos.z - s.base_pos.z;
            let changed = fdx * fdx + fdy * fdy + fdz * fdz >= 7.62939453125E-6;
            let send_pos = changed || s.tick_count % 60 == 0;
            let fits = [dx, dy, dz].iter().all(|d| (i16::MIN as i64..=i16::MAX as i64).contains(d));
            let mut pkt: Option<(Vec<u8>, bool, bool)> = None; // (bytes, has_pos, has_rot)
            if v.requires_precise_position || s.teleport_delay > 400 || s.was_on_ground != v.on_ground {
                s.was_on_ground = v.on_ground;
                s.teleport_delay = 0;
                pkt = Some((sync_packet(v), true, true));
            } else if send_pos {
                let full = !fits
                    || (v.is_item
                        && ((v.vertical_collision
                            && ((dx != 0 && precision_loss(v.pos.x) != 0.0) || (dz != 0 && precision_loss(v.pos.z) != 0.0)))
                            || (v.horizontal_collision
                                && ((dx != 0 && precision_loss(v.pos.z) != 0.0) || (dz != 0 && precision_loss(v.pos.x) != 0.0)))));
                pkt = Some(if full {
                    (sync_packet(v), true, true)
                } else {
                    let delta = VecDelta::Linear { xa: dx as i16, ya: dy as i16, za: dz as i16 };
                    if send_rot {
                        (
                            mc_protocol::encode_packet(&play::MoveEntityPosRot {
                                id: v.id,
                                delta,
                                y_rot: yr,
                                x_rot: xr,
                                on_ground: v.on_ground,
                            }),
                            true,
                            true,
                        )
                    } else {
                        (mc_protocol::encode_packet(&play::MoveEntityPos { id: v.id, delta, on_ground: v.on_ground }), true, false)
                    }
                });
            } else if send_rot {
                pkt = Some((
                    mc_protocol::encode_packet(&play::MoveEntityRot { id: v.id, on_ground: v.on_ground, y_rot: yr, x_rot: xr }),
                    false,
                    true,
                ));
            }
            if t.track_delta || v.needs_sync {
                let m = v.delta;
                let diff = vec::distance_to_sqr(m, s.last_movement);
                if diff > 1.0E-7 || (diff > 0.0 && vec::length_sqr(m) == 0.0) {
                    s.last_movement = m;
                    out.to_trackers.push(mc_protocol::encode_packet(&play::SetEntityMotion { id: v.id, movement: m }));
                }
            }
            out.send_dirty_data = true;
            if let Some((bytes, has_pos, has_rot)) = pkt {
                out.to_trackers.push(bytes);
                if has_pos {
                    s.base = cur;
                    s.base_pos = v.pos;
                }
                if has_rot {
                    s.last_y_rot = yr;
                    s.last_x_rot = xr;
                }
            }
        }
        let head = pack_degrees(v.head);
        if (head as i32 - s.last_head as i32).abs() >= 1 {
            out.to_trackers.push(mc_protocol::encode_packet(&play::RotateHead { id: v.id, head_y_rot: head }));
            s.last_head = head;
        }
        out.clear_needs_sync = true;
    }
    s.tick_count += 1;
    out
}

fn sync_packet(v: &SyncView) -> Vec<u8> {
    mc_protocol::encode_packet(&play::EntityPositionSync {
        id: v.id,
        path: PositionPath::Linear(v.pos),
        y_rot: v.y_rot,
        x_rot: v.x_rot,
        on_ground: v.on_ground,
    })
}

/// vanilla getScaledTrackingDistance: range × entity-broadcast-range-percentage / 100
pub fn scaled_range(ctx_pct: i32, range: i32) -> f64 {
    (range as f64 * ctx_pct as f64 / 100.0).floor()
}

/// vanilla TrackedEntity.updatePlayer visibility test.
pub fn visible_to(
    entity_pos: Vec3,
    entity_chunk: mc_world::ChunkPos,
    range_blocks: f64,
    viewer: &crate::game::player::Player,
    server_view: i32,
) -> bool {
    let vd = viewer.view_distance(server_view);
    let visible_range = range_blocks.min((vd * 16) as f64);
    let dx = viewer.pos.x - entity_pos.x;
    let dz = viewer.pos.z - entity_pos.z;
    dx * dx + dz * dz <= visible_range * visible_range && viewer.sees_chunk(entity_chunk)
}

/// Pairing packets for an entity (vanilla ServerEntity.sendPairingData → bundle).
pub fn pairing_packets(e: &Entity, reg: &dyn crate::item::components::Registries) -> Vec<Vec<u8>> {
    let b = &e.base;
    let s = &b.tracked.sync;
    let (pos, mv, yr, xr, hr) = if s.initialized {
        (s.base_pos, s.last_movement, s.last_y_rot, s.last_x_rot, s.last_head)
    } else {
        (b.pos, b.delta, pack_degrees(b.y_rot), pack_degrees(b.x_rot), pack_degrees(b.y_head_rot))
    };
    let mut v = vec![
        mc_protocol::encode_packet(&play::BundleDelimiter {}),
        mc_protocol::encode_packet(&play::AddEntity {
            id: b.id,
            uuid: b.uuid,
            entity_type: b.kind.0 as i32,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            movement: mv,
            x_rot: xr,
            y_rot: yr,
            y_head_rot: hr,
            data: e.logic.spawn_data(b),
        }),
    ];
    let values = b.data.non_default();
    if !values.is_empty() {
        v.push(mc_protocol::encode_packet(&play::SetEntityData { id: b.id, values: crate::entity::data::to_network(&values, reg) }));
    }
    if let Some(st) = b.living.as_deref() {
        // vanilla sendPairingData: syncable attributes, then non-empty equipment
        let attrs: Vec<_> = st.attributes.syncable().collect();
        if !attrs.is_empty() {
            v.push(mc_protocol::encode_packet(&crate::combat::packets::attributes_packet(b.id, attrs.into_iter())));
        }
        let slots: Vec<(u8, mc_protocol::types::ItemStack)> = crate::combat::items::Slot::ALL
            .iter()
            .filter(|s| !st.equipment[**s as usize].is_empty())
            .map(|s| (*s as u8, st.equipment[*s as usize].to_network(reg)))
            .collect();
        if !slots.is_empty() {
            v.push(mc_protocol::encode_packet(&play::SetEquipment { id: b.id, slots }));
        }
    }
    // vanilla sendPairingData: the passengers of a vehicle (agent A2 riding)
    if !b.passengers.is_empty() {
        v.push(mc_protocol::encode_packet(&play::SetPassengers { vehicle: b.id, passengers: b.passengers.clone() }));
    }
    v.push(mc_protocol::encode_packet(&play::BundleDelimiter {}));
    v
}

impl Ctx<'_> {
    /// vanilla `ServerLevel.addFreshEntity` → entity manager + `ChunkMap.addEntity` (tracked
    /// and paired with nearby players immediately).
    pub fn add_fresh_entity(&mut self, mut e: Entity) -> Option<Handle> {
        e.base.tracked.init_sync(e.base.pos, e.base.delta, e.base.y_rot, e.base.x_rot, e.base.y_head_rot, e.base.on_ground);
        let h = self.level.entities.add(e)?;
        self.update_entity_viewers(h);
        Some(h)
    }

    /// vanilla TrackedEntity.updatePlayers(level.players()) for one stored entity.
    pub fn update_entity_viewers(&mut self, h: Handle) {
        let pct = self.shared.props.read().entity_broadcast_range_percentage;
        let server_view = self.level.view_distance;
        let reg: &crate::data::GameData = &self.shared.data;
        let li = self.li;
        let Some(e) = self.level.entities.get_mut(h) else { return };
        if e.base.tracked.range == 0 {
            return;
        }
        let range = scaled_range(pct, e.base.tracked.range);
        let (pos, chunk, eid) = (e.base.pos, e.base.chunk_pos(), e.base.id);
        for p in self.players.iter_mut().filter(|p| p.level == li && !p.removed) {
            let vis = visible_to(pos, chunk, range, p, server_view);
            let seen = e.base.tracked.is_seen_by(p.entity_id);
            if vis && !seen {
                for pkt in pairing_packets(e, reg) {
                    p.out.send_payload(pkt);
                }
                e.base.tracked.seen_by.push((p.entity_id, p.out.clone()));
                p.tracking.insert(eid);
            } else if !vis && seen {
                e.base.tracked.seen_by.retain(|(id, _)| *id != p.entity_id);
                p.tracking.remove(&eid);
                p.send(&play::RemoveEntities { ids: vec![eid] });
            }
        }
    }

    /// vanilla entity removal: untrack (RemoveEntities to every viewer) and drop from storage.
    pub fn remove_entity(&mut self, h: Handle) -> Option<Box<Entity>> {
        let e = self.level.entities.remove(h)?;
        self.untrack(&e);
        Some(e)
    }

    /// Send RemoveEntities for an entity that left the store (removed or taken and dropped).
    pub fn untrack(&mut self, e: &Entity) {
        let eid = e.base.id;
        for (viewer, out) in &e.base.tracked.seen_by {
            out.send(&play::RemoveEntities { ids: vec![eid] });
            if let Some(p) = self.players.iter_mut().find(|p| p.entity_id == *viewer) {
                p.tracking.remove(&eid);
            }
        }
    }

    /// vanilla ChunkMap.tick for this level's entities: visibility on section change or viewer
    /// movement, then `sendChanges` (section changed, needs sync, or in an entity-ticking chunk).
    pub fn track_entities(&mut self) {
        let pct = self.shared.props.read().entity_broadcast_range_percentage;
        let server_view = self.level.view_distance;
        let li = self.li;
        let moved: Vec<usize> =
            self.players.iter().enumerate().filter(|(_, p)| p.level == li && p.tracking_dirty).map(|(i, _)| i).collect();
        let reg: &crate::data::GameData = &self.shared.data;
        for h in self.level.entities.handles() {
            let Some(chunk) = self.level.entities.get(h).map(|e| e.base.chunk_pos()) else { continue };
            let ticking = self.level.is_entity_ticking(chunk);
            let Some(e) = self.level.entities.get_mut(h) else { continue };
            if e.base.tracked.range == 0 {
                continue;
            }
            let range = scaled_range(pct, e.base.tracked.range);
            let p = e.base.pos;
            let section = crate::entity::store::section_key(
                crate::physics::floor(p.x) >> 4,
                crate::physics::floor(p.y) >> 4,
                crate::physics::floor(p.z) >> 4,
            );
            let section_changed = e.base.tracked.last_section != Some(section);
            let chunk = e.base.chunk_pos();
            let eid = e.base.id;
            // viewers to re-check: everyone on section change, else the players that moved
            let check: Vec<usize> = if section_changed {
                self.players.iter().enumerate().filter(|(_, pl)| pl.level == li && !pl.removed).map(|(i, _)| i).collect()
            } else {
                moved.clone()
            };
            for i in check {
                let pl = &mut self.players[i];
                let vis = visible_to(p, chunk, range, pl, server_view);
                let seen = e.base.tracked.is_seen_by(pl.entity_id);
                if vis && !seen {
                    for pkt in pairing_packets(e, reg) {
                        pl.out.send_payload(pkt);
                    }
                    e.base.tracked.seen_by.push((pl.entity_id, pl.out.clone()));
                    pl.tracking.insert(eid);
                } else if !vis && seen {
                    e.base.tracked.seen_by.retain(|(id, _)| *id != pl.entity_id);
                    pl.tracking.remove(&eid);
                    pl.send(&play::RemoveEntities { ids: vec![eid] });
                }
            }
            e.base.tracked.last_section = Some(section);
            if section_changed || e.base.needs_sync || ticking {
                let b = &e.base;
                let view = SyncView {
                    id: b.id,
                    pos: b.pos,
                    delta: b.delta,
                    y_rot: b.y_rot,
                    x_rot: b.x_rot,
                    head: b.y_head_rot,
                    on_ground: b.on_ground,
                    needs_sync: b.needs_sync,
                    sync_position: b.sync_position,
                    requires_precise_position: b.requires_precise_position,
                    data_dirty: b.data.is_dirty(),
                    is_item: e.logic.is_item_entity(),
                    vertical_collision: b.vertical_collision,
                    horizontal_collision: b.horizontal_collision,
                    is_passenger: false,
                };
                let ch = send_changes(&mut e.base.tracked, &view);
                for pkt in &ch.to_trackers {
                    e.base.tracked.broadcast_payload(pkt);
                }
                if ch.send_dirty_data {
                    let dirty = e.base.data.pack_dirty();
                    if !dirty.is_empty() {
                        e.base.tracked.broadcast(&play::SetEntityData { id: eid, values: crate::entity::data::to_network(&dirty, reg) });
                    }
                    // vanilla sendDirtyEntityData: dirty syncable attributes of living entities
                    if let Some(st) = e.base.living.as_deref_mut()
                        && st.attributes.to_sync != 0
                    {
                        let pkt = crate::combat::packets::attributes_packet(eid, st.attributes.take_to_sync().into_iter());
                        e.base.tracked.broadcast(&pkt);
                    }
                }
                if ch.clear_needs_sync {
                    e.base.needs_sync = false;
                }
                if ch.clear_sync_position {
                    e.base.sync_position = false;
                }
                if e.base.sync_velocity {
                    e.base.sync_velocity = false;
                    e.base.tracked.broadcast(&play::SetEntityMotion { id: eid, movement: e.base.delta });
                }
            }
        }
    }
}

/// Pairing packets for a player target (vanilla `ServerEntity.sendPairingData` for players).
pub fn player_pairing_packets(t: &crate::game::player::Player, reg: &dyn crate::item::components::Registries) -> Vec<Vec<u8>> {
    let player_type = crate::entity::types::kind("minecraft:player").0 as i32;
    let mut v = vec![
        mc_protocol::encode_packet(&play::BundleDelimiter {}),
        mc_protocol::encode_packet(&play::AddEntity {
            id: t.entity_id,
            uuid: t.profile.id,
            entity_type: player_type,
            x: t.pos.x,
            y: t.pos.y,
            z: t.pos.z,
            movement: Vec3::ZERO,
            x_rot: pack_degrees(t.x_rot),
            y_rot: pack_degrees(t.y_rot),
            y_head_rot: pack_degrees(t.y_rot),
            data: 0,
        }),
        mc_protocol::encode_packet(&play::SetEntityData { id: t.entity_id, values: crate::combat::player::player_entity_data(t) }),
    ];
    // vanilla sendPairingData: syncable attributes (agent A)
    let attrs: Vec<_> = t.combat.living.attributes.syncable().collect();
    if !attrs.is_empty() {
        v.push(mc_protocol::encode_packet(&crate::combat::packets::attributes_packet(t.entity_id, attrs.into_iter())));
    }
    // vanilla: equipment of living entities (non-empty slots)
    let eq = [
        (0u8, t.held_item()),
        (1, &t.inventory[crate::game::player::OFFHAND_SLOT]),
        (2, &t.inventory[8]),
        (3, &t.inventory[7]),
        (4, &t.inventory[6]),
        (5, &t.inventory[5]),
    ];
    let slots: Vec<(u8, mc_protocol::types::ItemStack)> =
        eq.iter().filter(|(_, s)| !s.is_empty()).map(|(k, s)| (*k, s.to_network(reg))).collect();
    if !slots.is_empty() {
        v.push(mc_protocol::encode_packet(&play::SetEquipment { id: t.entity_id, slots }));
    }
    v.push(mc_protocol::encode_packet(&play::BundleDelimiter {}));
    v
}

impl Ctx<'_> {
    /// vanilla ChunkMap.tick for the player entities of this level: visibility (spectators see
    /// everyone, are seen by spectators only), then `sendChanges` with the player's sync state.
    pub fn track_players(&mut self) {
        let pct = self.shared.props.read().entity_broadcast_range_percentage;
        let server_view = self.level.view_distance;
        let li = self.li;
        let reg: &crate::data::GameData = &self.shared.data;
        let range = scaled_range(pct, crate::entity::types::kind("minecraft:player").properties().tracking_range as i32 * 16);
        let n = self.players.len();
        for t in 0..n {
            if self.players[t].level != li || self.players[t].removed {
                continue;
            }
            for v in 0..n {
                if v == t {
                    continue;
                }
                let (viewer, target) = (&self.players[v], &self.players[t]);
                // vanilla ServerPlayer.broadcastToPlayer
                let broadcast = if viewer.is_spectator() { true } else { !target.is_spectator() };
                // a dead player is removed from the level after tickDeath (agent A)
                let visible = viewer.level == li
                    && !viewer.removed
                    && broadcast
                    && !target.combat.removed_after_death
                    && visible_to(target.pos, target.chunk_pos(), range, viewer, server_view);
                let tid = target.entity_id;
                let tracked = viewer.tracking.contains(&tid);
                if visible && !tracked {
                    let pkts = player_pairing_packets(target, reg);
                    let viewer = &mut self.players[v];
                    for pkt in pkts {
                        viewer.out.send_payload(pkt);
                    }
                    viewer.tracking.insert(tid);
                } else if !visible && tracked {
                    let viewer = &mut self.players[v];
                    viewer.tracking.remove(&tid);
                    viewer.send(&play::RemoveEntities { ids: vec![tid] });
                }
            }
        }
        for t in 0..n {
            if self.players[t].level != li || self.players[t].removed {
                continue;
            }
            let p = &self.players[t];
            let view = SyncView {
                id: p.entity_id,
                pos: p.pos,
                delta: Vec3::ZERO,
                y_rot: p.y_rot,
                x_rot: p.x_rot,
                head: p.y_rot,
                on_ground: p.on_ground,
                needs_sync: false,
                sync_position: false,
                requires_precise_position: false,
                data_dirty: p.entity_data_dirty,
                is_item: false,
                vertical_collision: false,
                horizontal_collision: p.horizontal_collision,
                is_passenger: false,
            };
            let ch = send_changes(&mut self.players[t].tracked, &view);
            let eid = self.players[t].entity_id;
            let mut out = ch.to_trackers;
            let mut to_self = Vec::new();
            if ch.send_dirty_data && self.players[t].entity_data_dirty {
                self.players[t].entity_data_dirty = false;
                let cur = crate::combat::player::player_entity_data(&self.players[t]);
                let last = std::mem::take(&mut self.players[t].last_sent_data);
                let dirty: Vec<_> = cur.iter().filter(|(k, v)| !last.iter().any(|(lk, lv)| lk == k && lv == v)).cloned().collect();
                self.players[t].last_sent_data = cur;
                if !dirty.is_empty() {
                    // vanilla broadcastAndSend: trackers and the player itself
                    let pkt = mc_protocol::encode_packet(&play::SetEntityData { id: eid, values: dirty });
                    out.push(pkt.clone());
                    to_self.push(pkt);
                }
            }
            if ch.send_dirty_data && self.players[t].combat.living.attributes.to_sync != 0 {
                // vanilla sendDirtyEntityData: attributes to trackers and self (agent A)
                let p = &mut self.players[t];
                let pkt = mc_protocol::encode_packet(&crate::combat::packets::attributes_packet(
                    eid,
                    p.combat.living.attributes.take_to_sync().into_iter(),
                ));
                out.push(pkt.clone());
                to_self.push(pkt);
            }
            if self.players[t].combat.sync_velocity {
                // vanilla sendChanges: syncVelocity → SetEntityMotion to trackers and self
                let p = &mut self.players[t];
                p.combat.sync_velocity = false;
                let pkt = mc_protocol::encode_packet(&play::SetEntityMotion { id: eid, movement: p.combat.delta });
                out.push(pkt.clone());
                to_self.push(pkt);
            }
            if out.is_empty() && to_self.is_empty() {
                continue;
            }
            for (v, o) in self.players.iter().enumerate() {
                if v != t && o.tracking.contains(&eid) {
                    for pkt in &out {
                        o.out.send_payload(pkt.clone());
                    }
                }
            }
            for pkt in to_self {
                self.players[t].out.send_payload(pkt);
            }
        }
        for p in self.players.iter_mut().filter(|p| p.level == li) {
            p.tracking_dirty = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(pos: Vec3) -> SyncView {
        SyncView {
            id: 5,
            pos,
            delta: Vec3::ZERO,
            y_rot: 0.0,
            x_rot: 0.0,
            head: 0.0,
            on_ground: true,
            needs_sync: false,
            sync_position: false,
            requires_precise_position: false,
            data_dirty: false,
            is_item: false,
            vertical_collision: false,
            horizontal_collision: false,
            is_passenger: false,
        }
    }

    #[test]
    fn interval_and_deltas() {
        let kind = mc_data::EntityKind::from_name("minecraft:item").unwrap();
        let mut t = TrackedState::for_kind(kind);
        assert_eq!(t.range, 6 * 16);
        assert_eq!(t.interval.0, 20);
        t.init_sync(Vec3::new(0.0, 64.0, 0.0), Vec3::ZERO, 0.0, 0.0, 0.0, true);
        // tick 0 is an update tick (0 % 20 == 0) and position unchanged → nothing but tick 60 rule
        let c = send_changes(&mut t, &view(Vec3::new(0.0, 64.0, 0.0)));
        assert_eq!(c.to_trackers.len(), 1, "tick 0 % 60 == 0 forces a position packet");
        // next update tick 20: moved by 0.5 → relative move
        for _ in 1..20 {
            assert!(send_changes(&mut t, &view(Vec3::new(0.5, 64.0, 0.0))).to_trackers.is_empty());
        }
        let c = send_changes(&mut t, &view(Vec3::new(0.5, 64.0, 0.0)));
        assert_eq!(c.to_trackers.len(), 1);
        let (id, body) = mc_protocol::packets::split_id(&c.to_trackers[0]).unwrap();
        assert_eq!(id, mc_data::packets::play::clientbound::MOVE_ENTITY_POS);
        let m: play::MoveEntityPos = mc_protocol::packets::decode_body(body).unwrap();
        assert_eq!(m.delta, VecDelta::Linear { xa: 2048, ya: 0, za: 0 });
    }
}
