//! Implemented mob types (vanilla `net.minecraft.world.entity.monster/animal/npc...`) and what
//! they share: the `EntityLogic` implementation for every [`MobLike`] type
//! ([`impl_mob_logic!`]), spawn reasons, fresh-mob construction and `finalizeSpawn`, default
//! equipment population.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

pub mod animal;
pub mod creeper;
pub mod cube;
pub mod enderman;
pub mod golem;
pub mod killed;
pub mod neutral;
pub mod pickup;
pub mod skeleton;
pub mod spider;
pub mod villager;
pub mod zombie;
pub mod zombie_villager;

use mc_data::EntityKind;
use mc_protocol::types::Vec3;

use crate::entity::ai::{Mob, MobLike};
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::{Entity, EntityBase, EntityLogic, Handle};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla AgeableMob subclasses (26.3 class hierarchy: animals, villagers, squids, dolphins,
/// cube mobs).
pub const AGEABLE: &[&str] = &[
    "minecraft:armadillo",
    "minecraft:axolotl",
    "minecraft:bee",
    "minecraft:camel",
    "minecraft:camel_husk",
    "minecraft:cat",
    "minecraft:chicken",
    "minecraft:cow",
    "minecraft:mooshroom",
    "minecraft:dolphin",
    "minecraft:donkey",
    "minecraft:fox",
    "minecraft:frog",
    "minecraft:goat",
    "minecraft:happy_ghast",
    "minecraft:hoglin",
    "minecraft:horse",
    "minecraft:llama",
    "minecraft:trader_llama",
    "minecraft:mule",
    "minecraft:nautilus",
    "minecraft:zombie_nautilus",
    "minecraft:ocelot",
    "minecraft:panda",
    "minecraft:parrot",
    "minecraft:pig",
    "minecraft:polar_bear",
    "minecraft:rabbit",
    "minecraft:sheep",
    "minecraft:skeleton_horse",
    "minecraft:sniffer",
    "minecraft:squid",
    "minecraft:glow_squid",
    "minecraft:strider",
    "minecraft:turtle",
    "minecraft:villager",
    "minecraft:wandering_trader",
    "minecraft:wolf",
    "minecraft:zombie_horse",
    "minecraft:slime",
    "minecraft:magma_cube",
    "minecraft:sulfur_cube",
];

/// vanilla Zombie subclasses (Zombie.DATA_BABY_ID)
pub const ZOMBIES: &[&str] =
    &["minecraft:zombie", "minecraft:husk", "minecraft:drowned", "minecraft:zombie_villager", "minecraft:zombified_piglin"];

/// The synched-data slot of the type's baby flag (vanilla AgeableMob / Zombie / Zoglin /
/// Piglin DATA_BABY_ID), if it has one.
pub fn baby_slot(kind: EntityKind) -> Option<u8> {
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32)?;
    if AGEABLE.contains(&name) || ZOMBIES.contains(&name) || name == "minecraft:zoglin" {
        Some(16)
    } else if name == "minecraft:piglin" {
        Some(17)
    } else {
        None
    }
}

/// vanilla isBaby() read from the synched data.
pub fn is_baby_data(e: &EntityBase) -> bool {
    let Some(slot) = baby_slot(e.kind) else { return false };
    matches!(e.data.get(slot), Some(crate::entity::DataValue::Bool(true)))
}

/// vanilla EntitySpawnReason
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnReason {
    Natural,
    ChunkGeneration,
    Spawner,
    Structure,
    Breeding,
    MobSummoned,
    Jockey,
    Event,
    Conversion,
    Reinforcement,
    Triggered,
    Bucket,
    SpawnItemUse,
    Command,
    Dispenser,
    Patrol,
    TrialSpawner,
    Load,
    DimensionTravel,
}

impl SpawnReason {
    /// vanilla EntitySpawnReason.isSpawner
    pub fn is_spawner(self) -> bool {
        matches!(self, SpawnReason::Spawner | SpawnReason::TrialSpawner)
    }
    /// vanilla EntitySpawnReason.ignoresLightRequirements
    pub fn ignores_light_requirements(self) -> bool {
        self == SpawnReason::TrialSpawner
    }
}

/// vanilla SpawnGroupData shared by the mobs of one spawn group (NaturalSpawner passes the
/// previous mob's result to the next `finalizeSpawn`).
#[derive(Clone, Debug, Default)]
pub struct GroupData {
    /// ZombieGroupData (isBaby, canSpawnJockey)
    pub zombie: Option<(bool, bool)>,
    /// AgeableMobGroupData (groupSize, shouldSpawnBaby, babySpawnChance)
    pub ageable: Option<(i32, bool, f32)>,
    /// Spider.SpiderEffectsGroupData (the effect id, if any)
    pub spider: Option<Option<u8>>,
}

/// vanilla Mth.nextInt(random, min, max)
pub fn next_int_between(r: &mut mc_worldgen::random::LegacyRandom, min: i32, max: i32) -> i32 {
    if min >= max { min } else { r.next_int_bound(max - min + 1) + min }
}

/// The shared `EntityLogic` implementation of a [`MobLike`] type (vanilla Mob/LivingEntity
/// overrides of Entity).
#[macro_export]
macro_rules! impl_mob_logic {
    ($t:ty) => {
        impl $crate::entity::EntityLogic for $t {
            fn define_data(&self, d: &mut $crate::entity::SynchedData) {
                $crate::entity::living::define_mob_data(d);
                <$t as $crate::entity::ai::MobLike>::define_type_data(self, d);
            }
            fn tick(&mut self, e: &mut $crate::entity::EntityBase, ctx: &mut $crate::game::ctx::Ctx) {
                $crate::entity::ai::mob_tick(self, e, ctx);
            }
            fn save(&self, e: &$crate::entity::EntityBase, out: &mut mc_nbt::Compound) {
                $crate::entity::ai::save_mob_common(<$t as $crate::entity::ai::MobLike>::ai(self), e, out);
                <$t as $crate::entity::ai::MobLike>::save_mob(self, e, out);
            }
            fn after_construct(&mut self, e: &mut $crate::entity::EntityBase) {
                <$t as $crate::entity::ai::MobLike>::after_construct(self, e);
            }
            fn load(&mut self, e: &mut $crate::entity::EntityBase, nbt: &mc_nbt::Compound) {
                let fresh = e.living.is_none();
                $crate::entity::ai::ensure_living_for_load_with(e, &mut |b, r| {
                    <$t as $crate::entity::ai::MobLike>::construct_random(self, b, r)
                });
                if fresh {
                    <$t as $crate::entity::ai::MobLike>::after_construct(self, e);
                }
                $crate::entity::ai::load_mob_common(<$t as $crate::entity::ai::MobLike>::ai_mut(self), e, nbt);
                <$t as $crate::entity::ai::MobLike>::load_mob(self, e, nbt);
            }
            fn owned_keys(&self) -> &'static [&'static str] {
                <$t as $crate::entity::ai::MobLike>::type_keys(self)
            }
            fn hurt(
                &mut self,
                e: &mut $crate::entity::EntityBase,
                ctx: &mut $crate::game::ctx::Ctx,
                source: &$crate::entity::damage::DamageSource,
                amount: f32,
            ) -> bool {
                if let Some(r) = <$t as $crate::entity::ai::MobLike>::hurt_override(self, e, ctx, source, amount) {
                    return r;
                }
                $crate::entity::living::hurt::hurt_server(ctx, e, self, source, amount)
            }
            fn is_sensitive_to_water(&self) -> bool {
                <$t as $crate::entity::ai::MobLike>::is_sensitive_to_water(self)
            }
            fn is_pickable(&self, e: &$crate::entity::EntityBase) -> bool {
                // vanilla LivingEntity.isPickable: !isRemoved()
                e.removed.is_none()
            }
            fn is_pushable(&self, e: &$crate::entity::EntityBase) -> bool {
                // vanilla LivingEntity.isPushable: isAlive() && !isSpectator() && !onClimbable()
                e.is_alive_living() && !e.living.as_deref().is_some_and(|l| l.on_climbable)
            }
            fn is_pushed_by_fluid(&self, e: &$crate::entity::EntityBase) -> bool {
                <$t as $crate::entity::ai::MobLike>::pushed_by_fluid(self, e)
            }
            fn interact(
                &mut self,
                e: &mut $crate::entity::EntityBase,
                ctx: &mut $crate::game::ctx::Ctx,
                player: usize,
                main_hand: bool,
            ) -> $crate::block::InteractionResult {
                // vanilla Mob.interact: alive, checkAndHandleImportantInteractions, Entity.interact
                // (leashes), mobInteract
                if !e.is_alive() {
                    return $crate::block::InteractionResult::Pass;
                }
                let r = $crate::item::entity_interact::important_interactions(ctx, player, main_hand, e, self);
                if r.consumes_action() {
                    return r;
                }
                let r = $crate::item::entity_interact::entity_interact(ctx, player, main_hand, e);
                if r != $crate::block::InteractionResult::Pass {
                    return r;
                }
                <$t as $crate::entity::ai::MobLike>::mob_interact(self, e, ctx, player, main_hand)
            }
            fn finalize_spawn(
                &mut self,
                e: &mut $crate::entity::EntityBase,
                ctx: &mut $crate::game::ctx::Ctx,
                reason: $crate::entity::mobs::SpawnReason,
                group: &mut $crate::entity::mobs::GroupData,
            ) {
                let d = $crate::entity::difficulty::at(ctx, e.block_position());
                <$t as $crate::entity::ai::MobLike>::finalize(self, e, ctx, &d, reason, group);
            }
            fn check_despawn(&mut self, e: &mut $crate::entity::EntityBase, ctx: &mut $crate::game::ctx::Ctx) {
                $crate::entity::ai::check_despawn(self, e, ctx);
            }
            fn remove_when_far_away(&self, e: &$crate::entity::EntityBase, dist_sqr: f64) -> bool {
                <$t as $crate::entity::ai::MobLike>::remove_when_far_away(self, e, dist_sqr)
            }
            fn check_spawn_rules(
                &self,
                _e: &$crate::entity::EntityBase,
                ctx: &$crate::game::ctx::Ctx,
                pos: mc_protocol::types::BlockPos,
            ) -> bool {
                // vanilla PathfinderMob.checkSpawnRules: getWalkTargetValue(pos) >= 0
                (<$t as $crate::entity::ai::MobLike>::walk_weight(self))(ctx, pos) >= 0.0
            }
            fn after_cause_fall_damage(&mut self, e: &mut $crate::entity::EntityBase, fall_distance: f64) {
                <$t as $crate::entity::ai::MobLike>::after_fall_damage(self, e, fall_distance);
            }
            fn set_baby(&mut self, e: &mut $crate::entity::EntityBase, baby: bool) {
                <$t as $crate::entity::ai::MobLike>::set_baby_flag(self, e, baby);
            }
            fn check_spawn_obstruction(
                &self,
                e: &$crate::entity::EntityBase,
                ctx: &$crate::game::ctx::Ctx,
                bb: &$crate::physics::Aabb,
            ) -> bool {
                <$t as $crate::entity::ai::MobLike>::spawn_obstruction(self, e, ctx, bb)
            }
            fn custom_jump_from_ground(&self, e: &mut $crate::entity::EntityBase, ctx: &$crate::game::ctx::Ctx) -> bool {
                <$t as $crate::entity::ai::MobLike>::custom_jump_from_ground(self, e, ctx)
            }
            fn custom_jump_in_lava(&self, e: &mut $crate::entity::EntityBase) -> bool {
                <$t as $crate::entity::ai::MobLike>::custom_jump_in_lava(self, e)
            }
            fn player_touch(&mut self, e: &mut $crate::entity::EntityBase, ctx: &mut $crate::game::ctx::Ctx, player: usize) {
                <$t as $crate::entity::ai::MobLike>::player_touch(self, e, ctx, player);
            }
            fn pushed_by(
                &mut self,
                e: &mut $crate::entity::EntityBase,
                ctx: &mut $crate::game::ctx::Ctx,
                pusher: &mut $crate::entity::EntityBase,
                pusher_logic: &mut dyn $crate::entity::EntityLogic,
            ) {
                <$t as $crate::entity::ai::MobLike>::pushed_by(self, e, ctx, pusher, pusher_logic);
            }
            fn construct_random(&mut self, e: &mut $crate::entity::EntityBase, r: &mut mc_worldgen::random::LegacyRandom) {
                <$t as $crate::entity::ai::MobLike>::construct_random(self, e, r);
            }
            fn on_push(
                &mut self,
                e: &mut $crate::entity::EntityBase,
                ctx: &mut $crate::game::ctx::Ctx,
                other: i32,
                other_kind: mc_data::EntityKind,
            ) {
                <$t as $crate::entity::ai::MobLike>::on_push(self, e, ctx, other, other_kind);
            }
            fn brain_path_serial(&self) -> Option<u32> {
                <$t as $crate::entity::ai::MobLike>::path_memory_serial(self)
            }
            fn ambient_sound_params(&self, e: &mut $crate::entity::EntityBase) -> Option<(String, f32, f32)> {
                let s = <$t as $crate::entity::ai::MobLike>::ambient_sound(self, e)?;
                let vol = <$t as $crate::entity::living::hurt::HurtHooks>::sound_volume(self, e);
                let baby = <$t as $crate::entity::living::hurt::HurtHooks>::is_baby(self, e);
                let base = if baby { <$t as $crate::entity::living::hurt::HurtHooks>::baby_voice_base(self) } else { 1.0 };
                let pitch = $crate::entity::living::hurt::voice_pitch_base(e.liv(), base);
                Some((s, vol, pitch))
            }
            fn mob(&self) -> Option<&$crate::entity::ai::Mob> {
                Some(<$t as $crate::entity::ai::MobLike>::ai(self))
            }
            fn mob_mut(&mut self) -> Option<&mut $crate::entity::ai::Mob> {
                Some(<$t as $crate::entity::ai::MobLike>::ai_mut(self))
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
        }
    };
}

/// vanilla `instanceof Enemy`: the monster category minus the non-Enemy classes in it.
pub fn is_enemy(kind: EntityKind) -> bool {
    kind.properties().category == "monster"
        && !["minecraft:camel_husk", "minecraft:zombie_horse", "minecraft:zombie_nautilus", "minecraft:sulfur_cube"]
            .iter()
            .any(|n| crate::entity::types::kind(n) == kind)
}

/// vanilla `Mob.playAmbientSound()` for the entity behind `h` (SpawnUtil, golem summoning).
pub fn play_ambient_sound(ctx: &mut Ctx, h: Handle) {
    let Some(x) = ctx.level.entities.get_mut(h) else { return };
    let Entity { base, logic } = x;
    let Some((sound, vol, pitch)) = logic.ambient_sound_params(base) else { return };
    let (pos, kind, silent) = (base.pos, base.kind, base.data.bool(crate::entity::data::base::SILENT));
    if !silent {
        let src = crate::entity::living::hurt::sound_source(kind);
        ctx.play_sound(None, pos, &sound, src, vol, pitch);
    }
}

/// A fresh logic object for an implemented mob type.
pub fn create(name: &str, seed: i64) -> Option<Box<dyn EntityLogic>> {
    let _ = seed;
    Some(match name {
        "minecraft:zombie" => Box::new(zombie::Zombie::new(zombie::Variant::Zombie)),
        "minecraft:husk" => Box::new(zombie::Zombie::new(zombie::Variant::Husk)),
        "minecraft:zombie_villager" => Box::new(zombie::Zombie::new(zombie::Variant::ZombieVillager)),
        "minecraft:cow" => Box::new(animal::Animal::new(animal::Species::Cow)),
        "minecraft:pig" => Box::new(animal::Animal::new(animal::Species::Pig)),
        "minecraft:sheep" => Box::new(animal::Animal::new(animal::Species::Sheep)),
        "minecraft:chicken" => Box::new(animal::Animal::new(animal::Species::Chicken)),
        "minecraft:creeper" => Box::new(creeper::Creeper::new()),
        "minecraft:skeleton" => Box::new(skeleton::Skeleton::new(skeleton::Variant::Skeleton)),
        "minecraft:stray" => Box::new(skeleton::Skeleton::new(skeleton::Variant::Stray)),
        "minecraft:bogged" => Box::new(skeleton::Skeleton::new(skeleton::Variant::Bogged)),
        "minecraft:wither_skeleton" => Box::new(skeleton::Skeleton::new(skeleton::Variant::Wither)),
        "minecraft:spider" => Box::new(spider::Spider::new(false)),
        "minecraft:cave_spider" => Box::new(spider::Spider::new(true)),
        "minecraft:villager" => Box::new(villager::Villager::new()),
        "minecraft:iron_golem" => Box::new(golem::IronGolem::new()),
        "minecraft:enderman" => Box::new(enderman::Enderman::new()),
        "minecraft:slime" => Box::new(cube::CubeMob::new(cube::CubeKind::Slime)),
        "minecraft:magma_cube" => Box::new(cube::CubeMob::new(cube::CubeKind::MagmaCube)),
        _ => return None,
    })
}

/// vanilla `EntityType.create(level, reason)` for a mob: the constructed entity (living state,
/// random yaw from the entity random) at `pos`.
pub fn new_mob(ctx: &mut Ctx, kind: EntityKind, pos: Vec3) -> Option<Entity> {
    // vanilla Entity.random = RandomSource.create() (a fresh unique seed, not the level random)
    let seed: i64 = rand::random();
    let logic = crate::entity::types::create(kind, seed)?;
    logic.mob()?;
    let id = ctx.ids.allocate();
    let mut e = Entity::new(kind, id, pos, logic);
    let Entity { base, logic } = &mut e;
    crate::entity::ai::init_living_with(base, seed, &mut |b, r| logic.construct_random(b, r));
    logic.after_construct(base);
    Some(e)
}

/// vanilla snapTo(x, y, z, yRot, xRot) + yHeadRot/yBodyRot = yRot (EntityType.create with a
/// position, the summon / spawner paths).
pub fn snap_to(e: &mut EntityBase, pos: Vec3, y_rot: f32, x_rot: f32) {
    e.pos = pos;
    e.old_pos = pos;
    e.y_rot = y_rot;
    e.x_rot = x_rot;
    e.y_head_rot = y_rot;
    if let Some(st) = e.living.as_deref_mut() {
        st.y_body_rot = y_rot;
        st.y_body_rot_o = y_rot;
        st.y_head_rot_o = y_rot;
    }
}

/// Construct, place, `finalizeSpawn` and add a mob (vanilla `EntityType.spawn`). The yaw is
/// `Mth.wrapDegrees(level.random.nextFloat() * 360)` like `EntityType.create(.., pos, ..)`.
pub fn spawn(ctx: &mut Ctx, kind: EntityKind, pos: Vec3, reason: SpawnReason) -> Option<Handle> {
    let mut e = new_mob(ctx, kind, pos)?;
    let yaw = crate::physics::wrap_degrees(ctx.level.random.next_float() * 360.0);
    snap_to(&mut e.base, pos, yaw, 0.0);
    e.logic.finalize_spawn(&mut e.base, ctx, reason, &mut GroupData::default());
    ctx.add_fresh_entity(e)
}

// ---- default equipment ------------------------------------------------------------------------

/// vanilla Mob.getEquipmentForSlot(slot, type)
pub fn equipment_for_slot(slot: crate::combat::items::Slot, ty: i32) -> Option<&'static str> {
    use crate::combat::items::Slot;
    let set = |a: [&'static str; 6]| a.get(ty as usize).copied();
    match slot {
        Slot::Head => set([
            "minecraft:leather_helmet",
            "minecraft:copper_helmet",
            "minecraft:golden_helmet",
            "minecraft:chainmail_helmet",
            "minecraft:iron_helmet",
            "minecraft:diamond_helmet",
        ]),
        Slot::Chest => set([
            "minecraft:leather_chestplate",
            "minecraft:copper_chestplate",
            "minecraft:golden_chestplate",
            "minecraft:chainmail_chestplate",
            "minecraft:iron_chestplate",
            "minecraft:diamond_chestplate",
        ]),
        Slot::Legs => set([
            "minecraft:leather_leggings",
            "minecraft:copper_leggings",
            "minecraft:golden_leggings",
            "minecraft:chainmail_leggings",
            "minecraft:iron_leggings",
            "minecraft:diamond_leggings",
        ]),
        Slot::Feet => set([
            "minecraft:leather_boots",
            "minecraft:copper_boots",
            "minecraft:golden_boots",
            "minecraft:chainmail_boots",
            "minecraft:iron_boots",
            "minecraft:diamond_boots",
        ]),
        _ => None,
    }
}

/// vanilla Mob.populateDefaultEquipmentSlots (random armor by the special multiplier) with the
/// level random.
pub fn populate_default_equipment(e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance) {
    use crate::combat::items::Slot;
    let hard = ctx.world.difficulty as i32 == 3;
    let r = &mut ctx.level.random;
    if r.next_float() < 0.15 * d.special_multiplier() {
        let mut ty = r.next_int_bound(3);
        for _ in 1..=3 {
            if r.next_float() < 0.1087 {
                ty += 1;
            }
        }
        let partial = if hard { 0.1 } else { 0.25 };
        let mut first = true;
        for slot in [Slot::Head, Slot::Chest, Slot::Legs, Slot::Feet] {
            if !first && r.next_float() < partial {
                return;
            }
            first = false;
            let st = e.liv();
            if st.equipment[slot as usize].is_empty()
                && let Some(name) = equipment_for_slot(slot, ty)
                && let Some(stack) = ItemStack::of(name, 1)
            {
                st.equipment[slot as usize] = stack;
            }
        }
    }
}

/// vanilla Mob.populateDefaultEquipmentEnchantments: the chance rolls happen like vanilla;
/// enchanting from the `mob_spawn_equipment` provider is agent C's enchantment engine
/// (unimplemented: the item stays unenchanted and the provider's random draws are missing).
pub fn populate_default_enchantments(e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance) {
    use crate::combat::items::Slot;
    let slots = [(Slot::MainHand, 0.25f32), (Slot::Feet, 0.5), (Slot::Legs, 0.5), (Slot::Chest, 0.5), (Slot::Head, 0.5)];
    for (slot, chance) in slots {
        let empty = e.liv().equipment[slot as usize].is_empty();
        if !empty && ctx.level.random.next_float() < chance * d.special_multiplier() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!(
                    "unimplemented: enchantItemFromProvider(mob_spawn_equipment) for spawned mob equipment (agent C enchantments)"
                )
            });
        }
    }
}

/// Every Mob's state accessor (for code holding a `&dyn EntityLogic`).
pub fn mob_of(logic: &dyn EntityLogic) -> Option<&Mob> {
    logic.mob()
}

/// Shared helper for [`MobLike`] types: vanilla Mob.finalizeSpawn's base part.
pub fn base_finalize<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    crate::entity::ai::finalize_spawn(m.ai_mut(), e, &mut ctx.level.random);
}

/// vanilla Mob.convertTo(type, ConversionParams.single(mob, keepEquipment, preserveCanPickUpLoot),
/// CONVERSION): the new mob takes over position, motion, equipment (+ drop chances), fall
/// distance, hurt state, body yaw, absorption, effects, baby flag, persistence, name, flags and
/// tags; the old one is discarded. `None` if the target type is not simulated.
pub fn convert_to(
    ctx: &mut Ctx,
    from: &mut EntityBase,
    from_mob: &Mob,
    to: EntityKind,
    keep_equipment: bool,
    preserve_loot: bool,
) -> Option<Handle> {
    if from.removed.is_some() {
        return None;
    }
    let mut t = new_mob(ctx, to, from.pos)?;
    {
        let b = &mut t.base;
        snap_to(b, from.pos, from.y_rot, from.x_rot);
        b.delta = from.delta;
        b.fall_distance = from.fall_distance;
        b.on_ground = from.on_ground;
        b.permanently_invulnerable = from.permanently_invulnerable;
        b.invulnerable_time = from.invulnerable_time;
        b.portal_cooldown = from.portal_cooldown;
        b.remaining_fire_ticks = b.remaining_fire_ticks.max(0);
        b.tags = from.tags.clone();
        b.set_no_gravity(from.is_no_gravity());
        for k in [crate::entity::data::base::CUSTOM_NAME, crate::entity::data::base::CUSTOM_NAME_VISIBLE, crate::entity::data::base::SILENT]
        {
            if let Some(v) = from.data.get(k).cloned() {
                b.data.set(k, v);
            }
        }
        // vanilla setSharedFlagOnFire(from.isOnFire())
        crate::entity::set_shared_flag(b, 0, from.remaining_fire_ticks > 0);
    }
    if let Some(fs) = from.living.as_deref_mut() {
        let ts = t.base.liv();
        if keep_equipment {
            for s in crate::combat::items::Slot::ALL {
                let it = std::mem::take(&mut fs.equipment[s as usize]);
                if !it.is_empty() {
                    ts.equipment[s as usize] = it;
                    if let Some(m) = t.logic.mob_mut() {
                        m.drop_chances[s as usize] = from_mob.drop_chances[s as usize];
                    }
                }
            }
        }
        ts.last_hurt_by_player_memory_time = fs.last_hurt_by_player_memory_time;
        ts.hurt_time = fs.hurt_time;
        ts.y_body_rot = fs.y_body_rot;
        ts.absorption = fs.absorption;
        for e in fs.effects.list.clone() {
            ts.add_effect(to, e);
        }
    }
    if is_baby_data(from) {
        t.logic.set_baby(&mut t.base, true);
    }
    if let Some(m) = t.logic.mob_mut() {
        if preserve_loot {
            m.can_pick_up_loot = from_mob.can_pick_up_loot;
        }
        m.left_handed = from_mob.left_handed;
        m.no_ai = from_mob.no_ai;
        if from_mob.persistence_required {
            m.persistence_required = true;
        }
    }
    let flags = from.data.byte(crate::entity::living::data::MOB_FLAGS);
    t.base.data.set(crate::entity::living::data::MOB_FLAGS, crate::entity::DataValue::Byte(flags & 3));
    let h = ctx.add_fresh_entity(t);
    from.discard();
    h
}

/// Run an entity loot table (shearing, gifts) with the mob as `this_entity` and an optional
/// tool (vanilla `dropFromShearingLootTable` / `dropFromGiftLootTable` parameters).
pub fn run_entity_table<L: EntityLogic + ?Sized>(
    ctx: &mut Ctx,
    e: &crate::entity::EntityBase,
    logic: &L,
    table: &str,
    tool: Option<crate::item::ItemStack>,
) -> Vec<crate::item::ItemStack> {
    let res = crate::item::resources::get();
    let Some(t) = res.loot.tables.get(table).cloned() else { return Vec::new() };
    let type_name = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32).unwrap_or("minecraft:pig");
    let nbt = crate::entity::persist::save_parts(e, logic).unwrap_or_default();
    let mut snap = crate::loot::world::snapshot_from_nbt(type_name, nbt, e.pos);
    snap.uuid = e.uuid;
    let params = crate::loot::LootParams { origin: Some(e.pos), this_entity: Some(std::sync::Arc::new(snap)), tool, ..Default::default() };
    crate::loot::world::run_table(ctx, &t, &params, 0)
}
