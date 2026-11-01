//! vanilla `ServerExplosion` / `ServerLevel.explode`: affected blocks (16³ surface rays,
//! `ExplosionDamageCalculator` resistance), entity damage (`getSeenPercent` raycasts) and
//! knockback, block destruction (default `BlockBehaviour.onExplosionHit`: agent C's loot with
//! the explosion radius for decay, drops merged per 16 like `StackCollector`), optional fire and
//! the `ClientboundExplodePacket`.
//!
//! Order-exactness: the exploded positions are collected like vanilla's `HashSet<BlockPos>`
//! (emulated `java.util.HashMap` bucket order) before `Util.shuffle(level.random)`.
//! Not modelled: per-block `onExplosionHit` overrides (TNT priming, …: agent B), `spawnAfterBreak`
//! experience, `wasExploded` hooks, item entities that ignore explosions.
//!
//! OWNERSHIP: agent A (combat).

use mc_data::BlockState;
use mc_protocol::codec::WriteExt;
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::damage::{Actor, DamageSource};
use crate::entity::{EntityBase, Handle};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::physics::raycast::{ClipBlock, clip};
use crate::physics::{Aabb, floor};

/// vanilla Explosion.BlockInteraction
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockInteraction {
    Keep,
    Destroy,
    DestroyWithDecay,
    TriggerBlock,
}

/// vanilla Level.ExplosionInteraction
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interaction {
    None,
    Block,
    Mob,
    Tnt,
    Trigger,
}

/// The exploding entity as the explosion sees it (it may be taken out of the store).
#[derive(Clone, Debug)]
pub struct Source {
    pub id: i32,
    pub actor: Actor,
    /// vanilla getIndirectSourceEntity (living source itself, TNT owner, projectile owner)
    pub indirect: Option<Actor>,
    pub silent: bool,
}

/// vanilla Vec3i.hashCode for BlockPos
fn block_hash(p: BlockPos) -> i32 {
    p.y.wrapping_add(p.z.wrapping_mul(31)).wrapping_mul(31).wrapping_add(p.x)
}

/// `new ArrayList<>(hashSet)` order of a `java.util.HashSet` built by inserting `items` (unique,
/// in insertion order): buckets of the final table in index order, insertion order inside.
pub fn java_hashset_order(items: Vec<BlockPos>) -> Vec<BlockPos> {
    let n = items.len();
    // HashMap default: capacity 16, load factor 0.75, doubling when size exceeds the threshold
    let mut cap: usize = 16;
    while n > cap * 3 / 4 {
        cap *= 2;
    }
    let mut keyed: Vec<(usize, usize, BlockPos)> = items
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let h = block_hash(p);
            let spread = h ^ ((h as u32) >> 16) as i32;
            ((spread as u32 as usize) & (cap - 1), i, p)
        })
        .collect();
    keyed.sort_by_key(|k| (k.0, k.1));
    keyed.into_iter().map(|k| k.2).collect()
}

/// vanilla Util.shuffle(list, random)
fn shuffle<T>(v: &mut [T], r: &mut mc_worldgen::random::LegacyRandom) {
    let mut i = v.len();
    while i > 1 {
        let j = r.next_int_bound(i as i32) as usize;
        v.swap(i - 1, j);
        i -= 1;
    }
}

/// vanilla Block.getExplosionResistance / FluidState.getExplosionResistance (100 for liquids)
fn resistance(state: BlockState) -> Option<f32> {
    let fluid = crate::fluid::fluid_state(state);
    if state.is_air() && fluid.is_empty() {
        return None;
    }
    let fr = if fluid.is_empty() { 0.0 } else { 100.0 };
    Some(state.physical().resistance.max(fr))
}

/// vanilla ServerExplosion.getSeenPercent
pub fn seen_percent(ctx: &Ctx, center: Vec3, bb: &Aabb, cctx: &crate::physics::collide::CollisionContext) -> f32 {
    let xs = 1.0 / ((bb.max[0] - bb.min[0]) * 2.0 + 1.0);
    let ys = 1.0 / ((bb.max[1] - bb.min[1]) * 2.0 + 1.0);
    let zs = 1.0 / ((bb.max[2] - bb.min[2]) * 2.0 + 1.0);
    let x_off = (1.0 - (1.0 / xs).floor() * xs) / 2.0;
    let z_off = (1.0 - (1.0 / zs).floor() * zs) / 2.0;
    if xs < 0.0 || ys < 0.0 || zs < 0.0 {
        return 0.0;
    }
    let (mut hits, mut count) = (0i32, 0i32);
    let mut xx = 0.0;
    while xx <= 1.0 {
        let mut yy = 0.0;
        while yy <= 1.0 {
            let mut zz = 0.0;
            while zz <= 1.0 {
                let x = bb.min[0] + xx * (bb.max[0] - bb.min[0]);
                let y = bb.min[1] + yy * (bb.max[1] - bb.min[1]);
                let z = bb.min[2] + zz * (bb.max[2] - bb.min[2]);
                let from = Vec3::new(x + x_off, y, z + z_off);
                if clip(&*ctx.level, from, center, ClipBlock::Collider, cctx).miss {
                    hits += 1;
                }
                count += 1;
                zz += zs;
            }
            yy += ys;
        }
        xx += xs;
    }
    hits as f32 / count as f32
}

/// vanilla ExplosionDamageCalculator.getEntityDamageAmount
fn entity_damage(radius: f32, center: Vec3, pos: Vec3, exposure: f32) -> f32 {
    let double_radius = radius * 2.0;
    let (dx, dy, dz) = (pos.x - center.x, pos.y - center.y, pos.z - center.z);
    let dist = (dx * dx + dy * dy + dz * dz).sqrt() / double_radius as f64;
    let pow = (1.0 - dist) * exposure as f64;
    ((pow * pow + pow) / 2.0 * 7.0 * double_radius as f64 + 1.0) as f32
}

/// vanilla calculateExplodedPositions (level random: one float per surface ray)
fn exploded_positions(ctx: &mut Ctx, center: Vec3, radius: f32) -> Vec<BlockPos> {
    let mut ordered: Vec<BlockPos> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let min_y = ctx.level.dim.min_y;
    let max_y = min_y + ctx.level.dim.height as i32;
    for xx in 0..16 {
        for yy in 0..16 {
            for zz in 0..16 {
                if !(xx == 0 || xx == 15 || yy == 0 || yy == 15 || zz == 0 || zz == 15) {
                    continue;
                }
                // ((xx / 15.0f) * 2.0f) - 1.0f in float, widened
                let xd = ((xx as f32 / 15.0) * 2.0 - 1.0) as f64;
                let yd = ((yy as f32 / 15.0) * 2.0 - 1.0) as f64;
                let zd = ((zz as f32 / 15.0) * 2.0 - 1.0) as f64;
                let d = (xd * xd + yd * yd + zd * zd).sqrt();
                let (xd, yd, zd) = (xd / d, yd / d, zd / d);
                let mut power = radius * (0.7 + ctx.level.random.next_float() * 0.6);
                let (mut xp, mut yp, mut zp) = (center.x, center.y, center.z);
                while power > 0.0 {
                    let pos = BlockPos::new(floor(xp), floor(yp), floor(zp));
                    // vanilla isInWorldBounds: build height + |x|,|z| < 30_000_000
                    if pos.y < min_y || pos.y >= max_y || pos.x.abs() >= 30_000_000 || pos.z.abs() >= 30_000_000 {
                        break;
                    }
                    let state = ctx.block_state(pos);
                    if let Some(r) = resistance(state) {
                        power -= (r + 0.3) * 0.3;
                    }
                    if power > 0.0 && seen.insert(pos) {
                        ordered.push(pos);
                    }
                    xp += xd * 0.30000001192092896;
                    yp += yd * 0.30000001192092896;
                    zp += zd * 0.30000001192092896;
                    power -= 0.22500001;
                }
            }
        }
    }
    java_hashset_order(ordered)
}

enum Victim {
    Player(usize),
    Entity(Handle),
}

/// vanilla ServerExplosion.hurtEntities; returns the knockback per hit player (for the packet).
fn hurt_entities(ctx: &mut Ctx, src: Option<&Source>, center: Vec3, radius: f32, dmg: &DamageSource) -> Vec<(usize, Vec3)> {
    let mut hit_players = Vec::new();
    if radius < 1.0E-5 {
        return hit_players;
    }
    let dr = (radius * 2.0) as f64;
    let area = Aabb::new(floor(center.x - dr - 1.0) as f64, floor(center.y - dr - 1.0) as f64, floor(center.z - dr - 1.0) as f64, floor(center.x + dr + 1.0) as f64, floor(center.y + dr + 1.0) as f64, floor(center.z + dr + 1.0) as f64);
    let except = src.map(|s| s.id);
    let mut victims = Vec::new();
    ctx.level.entities.query(&area, |h, e| {
        if Some(e.base.id) != except && e.base.removed.is_none() && e.base.bb().intersects(&area) {
            victims.push(Victim::Entity(h));
        }
        victims.len() < 4096
    });
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        if Some(p.entity_id) != except && !p.is_spectator() && p.bounding_box().intersects(&area) {
            victims.push(Victim::Player(i));
        }
    }
    for v in victims {
        let (pos, eye, bb, kb_res, is_tnt) = match &v {
            Victim::Player(i) => {
                let p = &ctx.players[*i];
                (p.pos, p.eye_pos(), p.bounding_box(), p.combat.living.attributes.value(crate::entity::attributes::attr::EXPLOSION_KNOCKBACK_RESISTANCE), false)
            }
            Victim::Entity(h) => {
                let Some(e) = ctx.level.entities.get(*h) else { continue };
                let b = &e.base;
                let kr = b.living.as_deref().map(|l| l.attributes.value(crate::entity::attributes::attr::EXPLOSION_KNOCKBACK_RESISTANCE)).unwrap_or(0.0);
                (b.pos, b.eye_pos(), b.bb(), kr, b.kind == crate::entity::types::kind("minecraft:tnt"))
            }
        };
        let (dx, dy, dz) = (pos.x - center.x, pos.y - center.y, pos.z - center.z);
        let dist = (dx * dx + dy * dy + dz * dz).sqrt() / dr;
        if dist > 1.0 {
            continue;
        }
        let origin = if is_tnt { pos } else { eye };
        let dir = crate::physics::vec::normalize(Vec3::new(origin.x - center.x, origin.y - center.y, origin.z - center.z));
        let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(pos.y), descending: false, is_player: matches!(v, Victim::Player(_)) };
        let exposure = seen_percent(ctx, center, &bb, &cctx);
        let amount = entity_damage(radius, center, pos, exposure);
        let target = match v {
            Victim::Player(i) => super::Target::Player(i),
            Victim::Entity(h) => super::Target::Entity(h),
        };
        super::hurt(ctx, target, dmg, amount);
        let power = (1.0 - dist) * exposure as f64 * 1.0 * (1.0 - kb_res);
        let knock = crate::physics::vec::scale(dir, power);
        match v {
            Victim::Player(i) => {
                if i < ctx.players.len() {
                    let p = &ctx.players[i];
                    if !p.is_spectator() && !(p.is_creative() && p.abilities.flying) {
                        hit_players.push((i, knock));
                    }
                    // vanilla pushFromExplosion: the impulse (server-side delta + impact
                    // position for the fall-damage grace)
                    let c = &mut ctx.players[i].combat;
                    c.delta = crate::physics::vec::add(c.delta, knock);
                }
            }
            Victim::Entity(h) => {
                if let Some(e) = ctx.level.entities.get_mut(h) {
                    e.base.delta = crate::physics::vec::add(e.base.delta, knock);
                    e.base.needs_sync = true;
                }
            }
        }
    }
    hit_players
}

/// vanilla ServerLevel.explode(source, x, y, z, r, fire, interaction) with the default damage
/// source (`explosion` / `player_explosion`), particles and sound. `exploding` = the source
/// entity when it is currently taken out of the store (its hurt is skipped like vanilla's
/// `getEntities(source, …)`).
pub fn explode(ctx: &mut Ctx, src: Option<Source>, center: Vec3, radius: f32, fire: bool, interaction: Interaction) -> usize {
    let bi = match interaction {
        Interaction::None => BlockInteraction::Keep,
        Interaction::Block => decay(ctx, "minecraft:block_explosion_drop_decay"),
        Interaction::Mob => {
            if ctx.rule_bool("minecraft:mob_griefing") {
                decay(ctx, "minecraft:mob_explosion_drop_decay")
            } else {
                BlockInteraction::Keep
            }
        }
        Interaction::Tnt => decay(ctx, "minecraft:tnt_explosion_drop_decay"),
        Interaction::Trigger => BlockInteraction::TriggerBlock,
    };
    // vanilla Explosion.getDefaultDamageSource: explosion(source, indirect); a player as the
    // indirect source → player_explosion
    let dmg = match &src {
        Some(s) => match &s.indirect {
            Some(ind) if ind.is_player => DamageSource::indirect("minecraft:player_explosion", s.actor.clone(), Some(ind.clone())),
            ind => DamageSource::indirect("minecraft:explosion", s.actor.clone(), ind.clone()),
        },
        None => DamageSource::of("minecraft:explosion"),
    };
    let mut dmg = dmg;
    dmg.position = Some(center);
    let to_blow = exploded_positions(ctx, center, radius);
    let hit_players = hurt_entities(ctx, src.as_ref(), center, radius, &dmg);
    let mut to_blow = to_blow;
    if bi != BlockInteraction::Keep {
        interact_with_blocks(ctx, &mut to_blow, radius, bi);
    }
    if fire {
        for &p in &to_blow {
            if ctx.level.random.next_int_bound(3) == 0 && ctx.block_state(p).is_air() && ctx.block_state(BlockPos::new(p.x, p.y - 1, p.z)).physical().solid_render {
                let fire_state = crate::block::ids::FIRE.default_state();
                ctx.set_block_and_update(p, fire_state);
            }
        }
    }
    let count = to_blow.len();
    let small = radius < 2.0 || bi == BlockInteraction::Keep;
    let play_sound = src.as_ref().is_none_or(|s| !s.silent);
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        let (dx, dy, dz) = (p.pos.x - center.x, p.pos.y - center.y, p.pos.z - center.z);
        if dx * dx + dy * dy + dz * dz < 4096.0 {
            let kb = hit_players.iter().find(|(j, _)| *j == i).map(|(_, v)| *v);
            let payload = explode_packet(center, radius, count as i32, kb, small, play_sound);
            p.out.send_payload(payload);
        }
    }
    count
}

fn decay(ctx: &Ctx, rule: &str) -> BlockInteraction {
    if ctx.rule_bool(rule) { BlockInteraction::DestroyWithDecay } else { BlockInteraction::Destroy }
}

/// vanilla interactWithBlocks: shuffle, default onExplosionHit per block, merged drops
fn interact_with_blocks(ctx: &mut Ctx, to_blow: &mut [BlockPos], radius: f32, bi: BlockInteraction) {
    let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    shuffle(to_blow, &mut rng);
    ctx.level.random = rng;
    let mut stacks: Vec<(BlockPos, ItemStack)> = Vec::new();
    for &pos in to_blow.iter() {
        let state = ctx.block_state(pos);
        if state.is_air() || bi == BlockInteraction::TriggerBlock {
            continue;
        }
        // vanilla Block.dropFromExplosion: true (overrides are block classes: agent B)
        let r = if bi == BlockInteraction::DestroyWithDecay { Some(radius) } else { None };
        let drops = crate::loot::world::block_drops(ctx, pos, state, &ItemStack::EMPTY, None, r);
        for d in drops {
            add_or_append(&mut stacks, d, pos);
        }
        ctx.set_block(pos, BlockState::AIR, 3);
    }
    for (pos, stack) in stacks {
        crate::entity::types::item::pop_resource(ctx, pos, stack);
    }
}

/// vanilla addOrAppendStack / StackCollector.tryMerge (max 16 per combined stack)
fn add_or_append(stacks: &mut Vec<(BlockPos, ItemStack)>, mut stack: ItemStack, pos: BlockPos) {
    for (_, s) in stacks.iter_mut() {
        if crate::item::same_item_same_components(s, &stack) && s.count < 16 && s.count < s.max_stack_size() {
            let room = (16.min(s.max_stack_size()) - s.count).max(0);
            let moved = room.min(stack.count);
            s.count += moved;
            stack.count -= moved;
        }
        if stack.count <= 0 {
            return;
        }
    }
    stacks.push((pos, stack));
}

/// `ClientboundExplodePacket` (center, radius, block count, player knockback, particle, sound,
/// block particles (poof 0.5/1, smoke 1/1, weight 1 each), play sound).
fn explode_packet(center: Vec3, radius: f32, count: i32, kb: Option<Vec3>, small: bool, play_sound: bool) -> Vec<u8> {
    let mut w = Vec::new();
    w.put_varint(mc_data::packets::play::clientbound::EXPLODE);
    w.extend_from_slice(&center.x.to_be_bytes());
    w.extend_from_slice(&center.y.to_be_bytes());
    w.extend_from_slice(&center.z.to_be_bytes());
    w.extend_from_slice(&radius.to_be_bytes());
    w.extend_from_slice(&count.to_be_bytes());
    match kb {
        Some(v) => {
            w.push(1);
            w.extend_from_slice(&v.x.to_be_bytes());
            w.extend_from_slice(&v.y.to_be_bytes());
            w.extend_from_slice(&v.z.to_be_bytes());
        }
        None => w.push(0),
    }
    w.extend_from_slice(&super::packets::simple_particle(if small { "minecraft:explosion" } else { "minecraft:explosion_emitter" }));
    // Holder<SoundEvent>: registry id + 1
    let sid = mc_data::registries::SOUND_EVENT.id_of("minecraft:entity.generic.explode").unwrap_or(0) as i32;
    w.put_varint(sid + 1);
    // WeightedList<ExplosionParticleInfo>: size, (particle, scaling, speed, weight)
    w.put_varint(2);
    for (p, scale) in [("minecraft:poof", 0.5f32), ("minecraft:smoke", 1.0f32)] {
        w.extend_from_slice(&super::packets::simple_particle(p));
        w.extend_from_slice(&scale.to_be_bytes());
        w.extend_from_slice(&1.0f32.to_be_bytes());
        w.put_varint(1);
    }
    w.push(play_sound as u8);
    w
}

/// The `Source` of an exploding living entity (creepers: the indirect source is itself).
pub fn living_source(e: &EntityBase) -> Source {
    let actor = super::actor_of_entity(e);
    Source { id: e.id, indirect: Some(actor.clone()), actor, silent: e.data.bool(crate::entity::data::base::SILENT) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashset_order_matches_java_for_small_sets() {
        // Java: new HashSet<>(List.of(BlockPos(0,0,0), BlockPos(1,0,0), BlockPos(0,1,0))) iterates
        // by bucket = spread(hash) & 15: hashes 0, 1, 31 → buckets 0, 1, 15
        let v = java_hashset_order(vec![BlockPos::new(0, 1, 0), BlockPos::new(1, 0, 0), BlockPos::new(0, 0, 0)]);
        assert_eq!(v, vec![BlockPos::new(0, 0, 0), BlockPos::new(1, 0, 0), BlockPos::new(0, 1, 0)]);
        assert_eq!(block_hash(BlockPos::new(1, 2, 3)), (2 + 3 * 31) * 31 + 1);
    }

    #[test]
    fn explosion_damage_formula() {
        // point blank, full exposure, radius 3: ((1 + 1) / 2 * 7 * 6) + 1 = 43
        assert_eq!(entity_damage(3.0, Vec3::ZERO, Vec3::ZERO, 1.0), 43.0);
        // at the edge (distance = 2r): 1
        assert_eq!(entity_damage(3.0, Vec3::ZERO, Vec3::new(6.0, 0.0, 0.0), 1.0), 1.0);
    }
}
