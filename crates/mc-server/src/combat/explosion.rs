//! vanilla `ServerExplosion` / `ServerLevel.explode`: affected blocks (16³ surface rays,
//! `ExplosionDamageCalculator` resistance), entity damage (`getSeenPercent` raycasts) and
//! knockback, block destruction (default `BlockBehaviour.onExplosionHit`: agent C's loot with the
//! explosion radius for decay, drops merged like `StackCollector`), optional fire and the
//! `ClientboundExplodePacket`.
//!
//! Order-exactness: the exploded positions are collected like vanilla's `HashSet<BlockPos>`
//! (emulated `java.util.HashMap` bucket order) before `Util.shuffle(level.random)`.
//!
//! TNT blocks in the blast are not dropped and become primed TNT with a short fuse (vanilla
//! `TntBlock.dropFromExplosion` / `wasExploded`).
//!
//! Not modelled (explicit): the other per-block `onExplosionHit` overrides (bells/doors/levers
//! only react to wind charges; beehives anger bees; creaking hearts), `spawnAfterBreak` (ore
//! experience, infested blocks' silverfish), scoreboard teams
//! (`doTeamsAllowDamage`), the loot `this_entity` parameter. Victims are visited stored entities
//! first, then players (vanilla: one section-ordered list).
//!
//! OWNERSHIP: agent A (combat).

use mc_data::BlockState;
use mc_protocol::codec::WriteExt;
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::damage::{Actor, DamageSource};
use crate::entity::types::kind;
use crate::entity::{EntityBase, Handle};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::physics::raycast::{ClipBlock, clip};
use crate::physics::{Aabb, floor, vec};

/// vanilla Explosion.BlockInteraction
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockInteraction {
    Keep,
    Destroy,
    DestroyWithDecay,
    TriggerBlock,
}

impl BlockInteraction {
    fn affects_blocklike_entities(self) -> bool {
        matches!(self, BlockInteraction::Destroy | BlockInteraction::DestroyWithDecay)
    }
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

/// The exploding entity as the explosion sees it (it is usually taken out of the store while it
/// explodes).
#[derive(Clone, Debug)]
pub struct Source {
    pub id: i32,
    pub kind: mc_data::EntityKind,
    pub actor: Actor,
    /// vanilla Explosion.getIndirectSourceEntity (a living source itself, a TNT's owner, a
    /// projectile's living owner)
    pub indirect: Option<Actor>,
    pub silent: bool,
    pub in_water: bool,
}

/// vanilla Vec3i.hashCode for BlockPos
fn block_hash(p: BlockPos) -> i32 {
    p.y.wrapping_add(p.z.wrapping_mul(31)).wrapping_mul(31).wrapping_add(p.x)
}

/// `new ArrayList<>(hashSet)` order of a `java.util.HashSet` built by inserting `items` (unique,
/// in insertion order): buckets of the final table in index order, insertion order inside a
/// bucket (no treeification: a bucket needs 8 colliding entries and a table of 64+ before it
/// becomes a tree, which BlockPos sets of explosions never reach in practice).
pub fn java_hashset_order(items: Vec<BlockPos>) -> Vec<BlockPos> {
    let n = items.len();
    // HashMap: capacity 16, load factor 0.75, doubling once the size exceeds the threshold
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

/// vanilla ExplosionDamageCalculator.getBlockExplosionResistance (liquids resist 100)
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
                // Mth.lerp(t, a, b) = a + t * (b - a)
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

/// vanilla Level.isInWorldBounds (build height + the ±30 000 000 horizontal limit)
fn in_world_bounds(ctx: &Ctx, p: BlockPos) -> bool {
    let min_y = ctx.level.dim.min_y;
    let max_y = min_y + ctx.level.dim.height as i32;
    p.y >= min_y && p.y < max_y && p.x >= -30_000_000 && p.z >= -30_000_000 && p.x < 30_000_000 && p.z < 30_000_000
}

/// vanilla calculateExplodedPositions (level random: one float per surface ray)
fn exploded_positions(ctx: &mut Ctx, center: Vec3, radius: f32) -> Vec<BlockPos> {
    let mut ordered: Vec<BlockPos> = Vec::new();
    let mut seen = std::collections::HashSet::new();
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
                    if !in_world_bounds(ctx, pos) {
                        break;
                    }
                    if let Some(r) = resistance(ctx.block_state(pos)) {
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

/// The explosion parameters entity hooks look at.
struct Ex<'a> {
    src: Option<&'a Source>,
    center: Vec3,
    radius: f32,
    bi: BlockInteraction,
    mob_griefing: bool,
}

impl Ex<'_> {
    /// vanilla ServerExplosion.shouldAffectBlocklikeEntities
    fn affects_blocklike(&self) -> bool {
        let not_wind = self.src.is_none_or(|s| s.kind != kind("minecraft:breeze_wind_charge") && s.kind != kind("minecraft:wind_charge"));
        if self.mob_griefing { not_wind } else { self.bi.affects_blocklike_entities() && not_wind }
    }
}

/// vanilla Entity.ignoreExplosion overrides of the simulated / stored types
fn ignores_explosion(e: &EntityBase, ex: &Ex) -> bool {
    let name = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32).unwrap_or("");
    if name == "minecraft:item" {
        return !ex.affects_blocklike();
    }
    if name == "minecraft:armor_stand" {
        let invisible = e.data.byte(crate::entity::data::base::SHARED_FLAGS) & 0x20 != 0;
        return !ex.affects_blocklike() || invisible;
    }
    if matches!(name, "minecraft:painting" | "minecraft:item_frame" | "minecraft:glow_item_frame" | "minecraft:leash_knot") {
        let direct_in_water = ex.src.is_some_and(|s| s.in_water);
        return direct_in_water || !ex.affects_blocklike();
    }
    // VehicleEntity (boats, rafts, minecarts): mob explosions without mob griefing
    if name.ends_with("boat") || name.ends_with("raft") || name.contains("minecart") {
        let by_mob = ex.src.and_then(|s| s.indirect.as_ref()).is_some_and(super::actor_is_mob);
        return by_mob && !ex.mob_griefing;
    }
    false
}

enum Victim {
    Player(usize),
    Entity(Handle),
}

/// vanilla ServerExplosion.hurtEntities; returns the knockback of every hit player (the packet's
/// `playerKnockback`).
fn hurt_entities(ctx: &mut Ctx, ex: &Ex, dmg: &DamageSource) -> Vec<(usize, Vec3)> {
    let mut hit_players = Vec::new();
    let (center, radius) = (ex.center, ex.radius);
    if radius < 1.0E-5 {
        return hit_players;
    }
    let double_radius = radius * 2.0;
    let dr = double_radius as f64;
    let area = Aabb {
        min: [floor(center.x - dr - 1.0) as f64, floor(center.y - dr - 1.0) as f64, floor(center.z - dr - 1.0) as f64],
        max: [floor(center.x + dr + 1.0) as f64, floor(center.y + dr + 1.0) as f64, floor(center.z + dr + 1.0) as f64],
    };
    let except = ex.src.map(|s| s.id);
    let mut victims = Vec::new();
    ctx.level.entities.query(&area, |h, e| {
        if Some(e.base.id) != except && e.base.removed.is_none() && e.base.bb().intersects(&area) && !ignores_explosion(&e.base, ex) {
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
                (
                    p.pos,
                    p.eye_pos(),
                    p.bounding_box(),
                    p.combat.living.attributes.value(crate::entity::attributes::attr::EXPLOSION_KNOCKBACK_RESISTANCE),
                    false,
                )
            }
            Victim::Entity(h) => {
                let Some(e) = ctx.level.entities.get(*h) else { continue };
                let b = &e.base;
                let kr = b
                    .living
                    .as_deref()
                    .map(|l| l.attributes.value(crate::entity::attributes::attr::EXPLOSION_KNOCKBACK_RESISTANCE))
                    .unwrap_or(0.0);
                (b.pos, b.eye_pos(), b.bb(), kr, b.kind == kind("minecraft:tnt"))
            }
        };
        let (dx, dy, dz) = (pos.x - center.x, pos.y - center.y, pos.z - center.z);
        let dist = (dx * dx + dy * dy + dz * dz).sqrt() / dr;
        if dist > 1.0 {
            continue;
        }
        let origin = if is_tnt { pos } else { eye };
        let direction = vec::normalize(Vec3::new(origin.x - center.x, origin.y - center.y, origin.z - center.z));
        let cctx = crate::physics::collide::CollisionContext {
            entity_bottom: Some(pos.y),
            descending: false,
            is_player: matches!(v, Victim::Player(_)),
        };
        let exposure = seen_percent(ctx, center, &bb, &cctx);
        let amount = entity_damage(radius, center, pos, exposure);
        let target = match v {
            Victim::Player(i) => super::Target::Player(i),
            Victim::Entity(h) => super::Target::Entity(h),
        };
        super::hurt(ctx, target, dmg, amount);
        // knockbackMultiplier 1 (default calculator)
        let power = (1.0 - dist) * exposure as f64 * 1.0 * (1.0 - kb_res);
        let knockback = vec::scale(direction, power);
        let finite = knockback.x.is_finite() && knockback.y.is_finite() && knockback.z.is_finite();
        match v {
            Victim::Player(i) => {
                if i < ctx.players.len() {
                    let p = &mut ctx.players[i];
                    if finite {
                        p.combat.delta = vec::add(p.combat.delta, knockback);
                    }
                    if !p.is_spectator() && !(p.is_creative() && p.abilities.flying) {
                        hit_players.push((i, knockback));
                    }
                    // vanilla ServerPlayer.onExplosionHit → setIgnoreFallDamageFromCurrentImpulse(
                    // wind charge?, pos): only wind charges grant the fall-damage grace
                    let wind = ex.src.is_some_and(|s| s.kind == kind("minecraft:wind_charge"));
                    let pos = p.pos;
                    let st = &mut p.combat.living;
                    if wind {
                        st.impulse_grace = st.impulse_grace.max(40);
                        st.impulse_impact_pos = Some(pos);
                    } else {
                        st.impulse_grace = 0;
                    }
                }
            }
            Victim::Entity(h) => {
                if finite && let Some(e) = ctx.level.entities.get_mut(h) {
                    e.base.delta = vec::add(e.base.delta, knockback);
                    e.base.needs_sync = true;
                }
            }
        }
    }
    hit_players
}

/// vanilla `Level.explode(source, x, y, z, r, interaction)` (no fire) and the full
/// `ServerLevel.explode` with the default damage source (`explosion`, or `player_explosion`
/// whenever there is both an exploding entity and an indirect source — vanilla's naming), the
/// default particles and the generic explosion sound. The exploding entity, if any, is skipped
/// like vanilla's `getEntities(source, …)`. Returns the number of affected positions.
pub fn explode(ctx: &mut Ctx, src: Option<Source>, center: Vec3, radius: f32, fire: bool, interaction: Interaction) -> usize {
    let mob_griefing = ctx.rule_bool("minecraft:mob_griefing");
    let bi = match interaction {
        Interaction::None => BlockInteraction::Keep,
        Interaction::Block => decay(ctx, "minecraft:block_explosion_drop_decay"),
        Interaction::Mob => {
            if mob_griefing {
                decay(ctx, "minecraft:mob_explosion_drop_decay")
            } else {
                BlockInteraction::Keep
            }
        }
        Interaction::Tnt => decay(ctx, "minecraft:tnt_explosion_drop_decay"),
        Interaction::Trigger => BlockInteraction::TriggerBlock,
    };
    // vanilla DamageSources.explosion(direct, indirect)
    let dmg = match &src {
        Some(s) if s.indirect.is_some() => DamageSource::indirect("minecraft:player_explosion", s.actor.clone(), s.indirect.clone()),
        Some(s) => DamageSource::indirect("minecraft:explosion", s.actor.clone(), None),
        None => DamageSource::of("minecraft:explosion"),
    };
    let ex = Ex { src: src.as_ref(), center, radius, bi, mob_griefing };
    let mut to_blow = exploded_positions(ctx, center, radius);
    let hit_players = hurt_entities(ctx, &ex, &dmg);
    if bi != BlockInteraction::Keep {
        interact_with_blocks(ctx, &mut to_blow, radius, bi, src.as_ref());
    }
    if fire {
        for &p in &to_blow {
            if ctx.level.random.next_int_bound(3) == 0
                && ctx.block_state(p).is_air()
                && ctx.block_state(BlockPos::new(p.x, p.y - 1, p.z)).physical().solid_render
            {
                let state = crate::block::behaviours::fire::base_fire_state(ctx, p);
                ctx.set_block(p, state, 3);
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
            p.out.send_payload(explode_packet(center, radius, count as i32, kb, small, play_sound));
        }
    }
    count
}

fn decay(ctx: &Ctx, rule: &str) -> BlockInteraction {
    if ctx.rule_bool(rule) { BlockInteraction::DestroyWithDecay } else { BlockInteraction::Destroy }
}

/// vanilla interactWithBlocks: shuffle with the level random, default onExplosionHit per block,
/// then pop the merged drops
fn interact_with_blocks(ctx: &mut Ctx, to_blow: &mut [BlockPos], radius: f32, bi: BlockInteraction, src: Option<&Source>) {
    shuffle(to_blow, &mut ctx.level.random);
    let mut stacks: Vec<(BlockPos, ItemStack)> = Vec::new();
    let tnt = crate::block::ids::TNT;
    for &pos in to_blow.iter() {
        let state = ctx.block_state(pos);
        if state.is_air() || bi == BlockInteraction::TriggerBlock {
            continue;
        }
        // vanilla Block.dropFromExplosion (false only for TNT)
        if state.block() != tnt {
            let r = if bi == BlockInteraction::DestroyWithDecay { Some(radius) } else { None };
            let breaker = src
                .and_then(|s| s.indirect.as_ref())
                .filter(|a| a.is_player)
                .and_then(|a| ctx.players.iter().position(|p| p.entity_id == a.id));
            for d in crate::loot::world::block_drops(ctx, pos, state, &ItemStack::EMPTY, breaker, r) {
                add_or_append(&mut stacks, d, pos);
            }
        }
        ctx.set_block(pos, BlockState::AIR, 3);
        // vanilla TntBlock.wasExploded: a primed TNT with a short random fuse, owned by the
        // explosion's indirect source
        if state.block() == tnt && ctx.rule_bool("minecraft:tnt_explodes") {
            let owner = src.and_then(|s| s.indirect.as_ref()).map(|a| a.uuid);
            let p = mc_protocol::types::Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5);
            let logic = crate::entity::types::primed_tnt::PrimedTnt { owner, explosion_power: 4.0 };
            let id = ctx.ids.allocate();
            let mut e = crate::entity::Entity::new(kind("minecraft:tnt"), id, p, Box::new(logic));
            let rot = ctx.level.random.next_double() * 6.2831854820251465;
            e.base.delta = Vec3::new(-rot.sin() * 0.02, 0.20000000298023224, -rot.cos() * 0.02);
            e.base.old_pos = p;
            let fuse = crate::entity::types::primed_tnt::PrimedTnt::random_short_fuse(
                crate::entity::types::primed_tnt::DEFAULT_FUSE,
                &mut ctx.level.random,
            );
            crate::entity::types::primed_tnt::PrimedTnt::set_fuse(&mut e.base, fuse);
            ctx.add_fresh_entity(e);
        }
    }
    for (pos, stack) in stacks {
        crate::entity::types::item::pop_resource(ctx, pos, stack);
    }
}

/// vanilla addOrAppendStack + StackCollector.tryMerge (`ItemEntity.areMergable` /
/// `merge(to, from, 16)`)
fn add_or_append(stacks: &mut Vec<(BlockPos, ItemStack)>, mut stack: ItemStack, pos: BlockPos) {
    for (_, s) in stacks.iter_mut() {
        if stack.count + s.count <= stack.max_stack_size() && crate::item::same_item_same_components(s, &stack) {
            let delta = (s.max_stack_size().min(16) - s.count).min(stack.count);
            s.count += delta;
            stack.count -= delta;
        }
        if stack.is_empty() {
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
    for v in [center.x, center.y, center.z] {
        w.extend_from_slice(&v.to_be_bytes());
    }
    w.extend_from_slice(&radius.to_be_bytes());
    w.extend_from_slice(&count.to_be_bytes());
    match kb {
        Some(v) => {
            w.push(1);
            for c in [v.x, v.y, v.z] {
                w.extend_from_slice(&c.to_be_bytes());
            }
        }
        None => w.push(0),
    }
    w.extend_from_slice(&super::packets::simple_particle(if small { "minecraft:explosion" } else { "minecraft:explosion_emitter" }));
    // Holder<SoundEvent>: registry id + 1
    let sid = mc_data::registries::SOUND_EVENT.id_of("minecraft:entity.generic.explode").unwrap_or(0) as i32;
    w.put_varint(sid + 1);
    // WeightedList<ExplosionParticleInfo>: size, then (particle, scaling, speed, weight)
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
    Source {
        id: e.id,
        kind: e.kind,
        indirect: Some(actor.clone()),
        actor,
        silent: e.data.bool(crate::entity::data::base::SILENT),
        in_water: e.in_water(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashset_order_matches_java_for_small_sets() {
        // Java: a HashSet of BlockPos (0,1,0), (1,0,0), (0,0,0) iterates by bucket =
        // spread(hash) & 15: hashes 31, 1, 0 → buckets 15, 1, 0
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

    #[test]
    fn stack_collector_merges_up_to_16() {
        let Some(a) = ItemStack::of("minecraft:dirt", 10) else { return };
        let mut stacks = Vec::new();
        add_or_append(&mut stacks, a.clone(), BlockPos::new(0, 0, 0));
        add_or_append(&mut stacks, a.clone(), BlockPos::new(1, 0, 0));
        // 10 + 10 ≤ 64 → merge 6 into the first (cap 16), the remaining 4 start a new collector
        assert_eq!(stacks.len(), 2);
        assert_eq!(stacks[0].1.count, 16);
        assert_eq!(stacks[1].1.count, 4);
        assert_eq!(stacks[1].0, BlockPos::new(1, 0, 0));
    }
}
