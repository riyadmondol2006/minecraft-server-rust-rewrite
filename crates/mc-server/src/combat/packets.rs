//! Clientbound play packets combat/entities need that mc-protocol does not define yet (wire
//! formats ported from the 26.3 `STREAM_CODEC`s), and the broadcast helpers gameplay code uses.
//!
//! OWNERSHIP: agent A (combat). Candidates to move into mc-protocol (see STATUS.md requests).

use mc_data::packets::play::clientbound as cb;
use mc_protocol::codec::{Decode, Encode, Reader, Result, WriteExt};
use mc_protocol::packets::play;
use mc_protocol::types::Vec3;
use mc_protocol::{Component, impl_packet, packet};

use crate::entity::EntityBase;
use crate::entity::damage::DamageSource;
use crate::entity::effects::EffectInstance;
use crate::game::ctx::Ctx;

/// vanilla ClientboundDamageEventPacket
#[derive(Clone, Debug, PartialEq)]
pub struct DamageEvent {
    pub entity_id: i32,
    pub source_type: i32,
    /// -1 = none (wire: id + 1)
    pub cause_id: i32,
    pub direct_id: i32,
    pub position: Option<Vec3>,
}
impl Encode for DamageEvent {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.entity_id);
        w.put_varint(self.source_type);
        w.put_varint(self.cause_id.wrapping_add(1));
        w.put_varint(self.direct_id.wrapping_add(1));
        match self.position {
            Some(p) => {
                w.put_bool(true);
                w.put_f64(p.x);
                w.put_f64(p.y);
                w.put_f64(p.z);
            }
            None => w.put_bool(false),
        }
    }
}
impl Decode for DamageEvent {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let entity_id = r.varint()?;
        let source_type = r.varint()?;
        let cause_id = r.varint()?.wrapping_sub(1);
        let direct_id = r.varint()?.wrapping_sub(1);
        let position = if r.bool()? { Some(Vec3::new(r.f64()?, r.f64()?, r.f64()?)) } else { None };
        Ok(DamageEvent { entity_id, source_type, cause_id, direct_id, position })
    }
}
impl_packet!(DamageEvent = cb::DAMAGE_EVENT, "damage_event");

packet! {
    /// vanilla ClientboundHurtAnimationPacket
    HurtAnimation = cb::HURT_ANIMATION, "hurt_animation" { id: i32 as mc_protocol::codec::VarInt, yaw: f32 }
}
packet! {
    /// vanilla ClientboundUpdateMobEffectPacket
    UpdateMobEffect = cb::UPDATE_MOB_EFFECT, "update_mob_effect" {
        entity_id: i32 as mc_protocol::codec::VarInt,
        effect: i32 as mc_protocol::codec::VarInt,
        amplifier: i32 as mc_protocol::codec::VarInt,
        duration: i32 as mc_protocol::codec::VarInt,
        flags: i8,
    }
}
packet! {
    /// vanilla ClientboundRemoveMobEffectPacket
    RemoveMobEffect = cb::REMOVE_MOB_EFFECT, "remove_mob_effect" { entity_id: i32 as mc_protocol::codec::VarInt, effect: i32 as mc_protocol::codec::VarInt }
}
packet! {
    /// vanilla ClientboundPlayerCombatKillPacket
    PlayerCombatKill = cb::PLAYER_COMBAT_KILL, "player_combat_kill" { player_id: i32 as mc_protocol::codec::VarInt, message: Component }
}
packet! {
    /// vanilla ClientboundPlayerCombatEnterPacket
    PlayerCombatEnter = cb::PLAYER_COMBAT_ENTER, "player_combat_enter" {}
}
packet! {
    /// vanilla ClientboundPlayerCombatEndPacket
    PlayerCombatEnd = cb::PLAYER_COMBAT_END, "player_combat_end" { duration: i32 as mc_protocol::codec::VarInt }
}

/// One `AttributeSnapshot` of ClientboundUpdateAttributesPacket.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeSnapshot {
    pub attribute: i32,
    pub base: f64,
    /// (identifier, amount, operation id)
    pub modifiers: Vec<(String, f64, i32)>,
}

/// vanilla ClientboundUpdateAttributesPacket
#[derive(Clone, Debug, PartialEq)]
pub struct UpdateAttributes {
    pub entity_id: i32,
    pub attributes: Vec<AttributeSnapshot>,
}
impl Encode for UpdateAttributes {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.entity_id);
        w.put_varint(self.attributes.len() as i32);
        for a in &self.attributes {
            w.put_varint(a.attribute);
            w.put_f64(a.base);
            w.put_varint(a.modifiers.len() as i32);
            for (id, amount, op) in &a.modifiers {
                w.put_str(id);
                w.put_f64(*amount);
                w.put_varint(*op);
            }
        }
    }
}
impl Decode for UpdateAttributes {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let entity_id = r.varint()?;
        let n = r.count("attributes", 128, 10)?;
        let mut attributes = Vec::with_capacity(n);
        for _ in 0..n {
            let attribute = r.varint()?;
            let base = r.f64()?;
            let m = r.count("modifiers", 4096, 10)?;
            let mut modifiers = Vec::with_capacity(m);
            for _ in 0..m {
                modifiers.push((r.string(32767)?, r.f64()?, r.varint()?));
            }
            attributes.push(AttributeSnapshot { attribute, base, modifiers });
        }
        Ok(UpdateAttributes { entity_id, attributes })
    }
}
impl_packet!(UpdateAttributes = cb::UPDATE_ATTRIBUTES, "update_attributes");

/// vanilla ClientboundLevelParticlesPacket (26.3: per-axis max speed + randomization type).
/// `particle` = the encoded `ParticleOptions` (type id + data).
#[derive(Clone, Debug, PartialEq)]
pub struct LevelParticles {
    pub particle: Vec<u8>,
    pub override_limiter: bool,
    pub always_show: bool,
    pub pos: Vec3,
    pub dist: [f32; 3],
    pub max_speed: [f32; 3],
    pub count: i32,
    pub randomization: i32,
}
impl Encode for LevelParticles {
    fn encode(&self, w: &mut Vec<u8>) {
        w.extend_from_slice(&self.particle);
        w.put_bool(self.override_limiter);
        w.put_bool(self.always_show);
        w.put_f64(self.pos.x);
        w.put_f64(self.pos.y);
        w.put_f64(self.pos.z);
        for v in self.dist {
            w.put_f32(v);
        }
        for v in self.max_speed {
            w.put_f32(v);
        }
        w.put_varint(self.count);
        w.put_varint(self.randomization);
    }
}
impl Decode for LevelParticles {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        // test-side decoding only: the particle data length is not self-describing; keep the
        // rest as opaque bytes
        let rest = r.rest().to_vec();
        Ok(LevelParticles {
            particle: rest,
            override_limiter: false,
            always_show: false,
            pos: Vec3::ZERO,
            dist: [0.0; 3],
            max_speed: [0.0; 3],
            count: 0,
            randomization: 0,
        })
    }
}
impl_packet!(LevelParticles = cb::LEVEL_PARTICLES, "level_particles");

/// vanilla ClientboundSoundEntityPacket
#[derive(Clone, Debug, PartialEq)]
pub struct SoundEntity {
    /// registry id + 1 (holder encoding)
    pub sound: i32,
    pub source: i32,
    pub id: i32,
    pub volume: f32,
    pub pitch: f32,
    pub seed: i64,
}
impl Encode for SoundEntity {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.sound);
        w.put_varint(self.source);
        w.put_varint(self.id);
        w.put_f32(self.volume);
        w.put_f32(self.pitch);
        w.put_i64(self.seed);
    }
}
impl Decode for SoundEntity {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(SoundEntity { sound: r.varint()?, source: r.varint()?, id: r.varint()?, volume: r.f32()?, pitch: r.f32()?, seed: r.i64()? })
    }
}
impl_packet!(SoundEntity = cb::SOUND_ENTITY, "sound_entity");

// ---- encoders for particle options ------------------------------------------------------

fn particle_id(name: &str) -> i32 {
    mc_data::registries::PARTICLE_TYPE.id_of(name).unwrap_or(0) as i32
}

/// A particle without options (e.g. `minecraft:crit`, `minecraft:sweep_attack`).
pub fn simple_particle(name: &str) -> Vec<u8> {
    let mut w = Vec::new();
    w.put_varint(particle_id(name));
    w
}

/// `BlockParticleOption` (`minecraft:block`): the block state id.
pub fn block_particle(state: mc_data::BlockState) -> Vec<u8> {
    let mut w = Vec::new();
    w.put_varint(particle_id("minecraft:block"));
    w.put_varint(state.0 as i32);
    w
}

/// `ItemParticleOption` (`minecraft:item`) of a plain item: ItemStackTemplate = item id, count 1,
/// an empty component patch.
pub fn item_particle(item: &str) -> Vec<u8> {
    let mut w = Vec::new();
    w.put_varint(particle_id("minecraft:item"));
    w.put_varint(mc_data::registries::ITEM.id_of(item).unwrap_or(0) as i32);
    w.put_varint(1);
    w.put_varint(0);
    w.put_varint(0);
    w
}

/// vanilla ServerLevel.sendParticles(particle, x, y, z, count, xd, yd, zd, speed): to every
/// player of the level within 32 blocks of the position.
#[allow(clippy::too_many_arguments)]
pub fn send_particles(ctx: &Ctx, particle: Vec<u8>, pos: Vec3, count: i32, dist: [f64; 3], speed: f64) {
    let pkt = LevelParticles {
        particle,
        override_limiter: false,
        always_show: false,
        pos,
        dist: [dist[0] as f32, dist[1] as f32, dist[2] as f32],
        max_speed: [speed as f32; 3],
        count,
        randomization: 0,
    };
    let payload = mc_protocol::encode_packet(&pkt);
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        // vanilla blockPosition().closerToCenterThan(pos, 32)
        let bp = p.pos;
        let (bx, by, bz) =
            (crate::physics::floor(bp.x) as f64 + 0.5, crate::physics::floor(bp.y) as f64 + 0.5, crate::physics::floor(bp.z) as f64 + 0.5);
        let d = (bx - pos.x).powi(2) + (by - pos.y).powi(2) + (bz - pos.z).powi(2);
        if d < 32.0 * 32.0 {
            p.out.send_payload(payload.clone());
        }
    }
}

/// The landing particles of LivingEntity.checkFallDamage.
pub fn send_block_particles(ctx: &Ctx, state: mc_data::BlockState, pos: Vec3, count: i32, speed: f64) {
    send_particles(ctx, block_particle(state), pos, count, [0.0; 3], speed);
}

// ---- broadcast helpers ----------------------------------------------------------------------

/// vanilla level.broadcastEntityEvent(entity, id): to everyone tracking the entity.
pub fn broadcast_entity_event(e: &EntityBase, event: i8) {
    e.tracked.broadcast(&play::EntityEvent { entity_id: e.id, event });
}

/// vanilla ServerLevel.broadcastDamageEvent(entity, source): trackers (+ the player itself).
pub fn broadcast_damage_event(_ctx: &Ctx, e: &EntityBase, src: &DamageSource) {
    if src.ty.id < 0 {
        return;
    }
    e.tracked.broadcast(&damage_event(e.id, src));
}

pub fn damage_event(id: i32, src: &DamageSource) -> DamageEvent {
    DamageEvent {
        entity_id: id,
        source_type: src.ty.id,
        cause_id: src.causing_id().unwrap_or(-1),
        direct_id: src.direct_id().unwrap_or(-1),
        position: src.position,
    }
}

pub fn update_mob_effect(entity_id: i32, e: &EffectInstance, blend: bool) -> UpdateMobEffect {
    UpdateMobEffect { entity_id, effect: e.effect as i32, amplifier: e.amplifier, duration: e.duration, flags: e.packet_flags(blend) }
}

/// vanilla sendEffectToPassengers (players riding the entity see its effects).
pub fn effect_updated_for_passengers(ctx: &Ctx, e: &EntityBase, effect: u8) {
    let Some(inst) = e.living.as_deref().and_then(|l| l.effects.get(effect)) else { return };
    let pkt = update_mob_effect(e.id, inst, false);
    for p in ctx.players.iter().filter(|p| e.passengers.contains(&p.entity_id)) {
        p.send(&pkt);
    }
}

pub fn effect_removed_for_passengers(ctx: &Ctx, e: &EntityBase, effect: u8) {
    let pkt = RemoveMobEffect { entity_id: e.id, effect: effect as i32 };
    for p in ctx.players.iter().filter(|p| e.passengers.contains(&p.entity_id)) {
        p.send(&pkt);
    }
}

/// vanilla ClientboundUpdateAttributesPacket from instances.
pub fn attributes_packet<'a>(id: i32, it: impl Iterator<Item = &'a crate::entity::attributes::Instance>) -> UpdateAttributes {
    UpdateAttributes {
        entity_id: id,
        attributes: it
            .map(|i| AttributeSnapshot {
                attribute: i.attr as i32,
                base: i.base(),
                modifiers: i.modifiers().iter().map(|m| (m.id.clone(), m.amount, m.op as i32)).collect(),
            })
            .collect(),
    }
}

/// vanilla Entity.playSound for an entity-bound sound (ClientboundSoundEntityPacket is used by
/// `playSeededSound(except, entity, …)`; most entity sounds are positional `Sound` packets).
pub fn sound_entity(ctx: &mut Ctx, except: Option<usize>, e: &EntityBase, sound: &str, source: i32, volume: f32, pitch: f32) {
    let Some(id) = mc_data::registries::SOUND_EVENT.id_of(sound) else { return };
    let seed = ctx.level.thread_safe_random.next_long();
    let pkt = SoundEntity { sound: id as i32 + 1, source, id: e.id, volume, pitch, seed };
    let range = if volume > 1.0 { 16.0 * volume as f64 } else { 16.0 };
    ctx.broadcast_near(except, e.pos, range, &pkt);
}
