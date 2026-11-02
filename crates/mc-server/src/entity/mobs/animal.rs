//! vanilla `AgeableMob` + `Animal` and the farm animals `Cow`, `Pig`, `Sheep`, `Chicken`
//! (`net.minecraft.world.entity.animal.*`): ageing, love/breeding, tempting, following parents,
//! grass eating, shearing, egg laying, slow chicken falls, milking, biome variants and sound
//! variants.
//!
//! Not modelled (explicit): pig saddles/riding and carrot-on-a-stick steering (vehicles), chicken
//! jockeys, golden-dandelion age locking interactions (the data flag is kept and saved).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::block::InteractionResult;
use crate::entity::ai::goal::{Goal, GoalSelector, adjusted_tick_delay, flag, reduced_tick_delay};
use crate::entity::ai::goals::{FloatGoal, LookAtPlayerGoal, PanicGoal, RandomLookAroundGoal, RandomStrollGoal};
use crate::entity::ai::nav::PathType;
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::sensing::{self, TargetInfo, TargetingConditions};
use crate::entity::ai::{Mob, MobLike, random_pos};
use crate::entity::damage::DamageSource;
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// AgeableMob / Animal / type synched data
pub mod data {
    pub const BABY: u8 = 16;
    pub const AGE_LOCKED: u8 = 17;
    /// Cow/Pig/Chicken variant holder, Sheep wool byte, Pig boost time
    pub const SLOT_18: u8 = 18;
    pub const SLOT_19: u8 = 19;
    pub const SLOT_20: u8 = 20;
}

/// vanilla AgeableMob.BABY_START_AGE
pub const BABY_START_AGE: i32 = -24000;
/// vanilla Animal.PARENT_AGE_AFTER_BREEDING
pub const PARENT_AGE: i32 = 6000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Species {
    Cow,
    Pig,
    Sheep,
    Chicken,
}

impl Species {
    fn name(self) -> &'static str {
        match self {
            Species::Cow => "minecraft:cow",
            Species::Pig => "minecraft:pig",
            Species::Sheep => "minecraft:sheep",
            Species::Chicken => "minecraft:chicken",
        }
    }
    fn food_tag(self) -> &'static str {
        match self {
            Species::Cow => "minecraft:cow_food",
            Species::Pig => "minecraft:pig_food",
            Species::Sheep => "minecraft:sheep_food",
            Species::Chicken => "minecraft:chicken_food",
        }
    }
    /// the variant / sound-variant registries (cow, pig, chicken)
    fn variant_registries(self) -> Option<(&'static str, &'static str, i32, i32)> {
        match self {
            Species::Cow => Some(("minecraft:cow_variant", "minecraft:cow_sound_variant", 23, 24)),
            Species::Pig => Some(("minecraft:pig_variant", "minecraft:pig_sound_variant", 28, 29)),
            Species::Chicken => Some(("minecraft:chicken_variant", "minecraft:chicken_sound_variant", 30, 31)),
            Species::Sheep => None,
        }
    }
    /// vanilla BABY_DIMENSIONS
    fn baby_dims(self) -> [f32; 3] {
        match self {
            Species::Cow => [0.45, 0.7, 0.69],
            Species::Pig => [0.45, 0.45, 0.40625],
            Species::Sheep => [0.45, 0.65, 0.65625],
            Species::Chicken => [0.3, 0.4, 0.28125],
        }
    }
}

pub struct Animal {
    pub mob: Mob,
    goals: GoalSelector<Animal>,
    targets: GoalSelector<Animal>,
    pub species: Species,
    pub age: i32,
    pub forced_age: i32,
    pub forced_age_timer: i32,
    pub age_lock_timer: i32,
    pub in_love: i32,
    pub love_cause: Option<uuid::Uuid>,
    /// variant / sound variant identifiers (cow, pig, chicken)
    pub variant: String,
    pub sound_variant: String,
    /// Chicken
    pub egg_time: i32,
    pub flapping: f32,
    pub flap_speed: f32,
    pub flap: f32,
    pub chicken_jockey: bool,
    /// Sheep: the EatBlockGoal's animation counter mirrored by customServerAiStep
    pub eat_animation_tick: i32,
}

pub const KEYS: &[&str] = &[
    "Age",
    "ForcedAge",
    "AgeLocked",
    "InLove",
    "LoveCause",
    "variant",
    "sound_variant",
    "EggLayTime",
    "IsChickenJockey",
    "Sheared",
    "Color",
];

impl Animal {
    pub fn new(species: Species) -> Animal {
        let k = kind(species.name());
        let mut mob = Mob::new(k, NavKind::Ground);
        // vanilla Animal constructor: FIRE_IN_NEIGHBOR 16, FIRE -1 (+ chicken: WATER 0)
        mob.malus.set(PathType::FireInNeighbor, 16.0);
        mob.malus.set(PathType::Fire, -1.0);
        if species == Species::Chicken {
            mob.malus.set(PathType::Water, 0.0);
        }
        mob.ambient_sound_interval = 120;
        let (variant, sound) = match species {
            Species::Sheep => (String::new(), String::new()),
            _ => ("minecraft:temperate".to_string(), "minecraft:classic".to_string()),
        };
        Animal {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            species,
            age: 0,
            forced_age: 0,
            forced_age_timer: 0,
            age_lock_timer: 0,
            in_love: 0,
            love_cause: None,
            variant,
            sound_variant: sound,
            egg_time: 0,
            flapping: 1.0,
            flap_speed: 0.0,
            flap: 0.0,
            chicken_jockey: false,
            eat_animation_tick: 0,
        }
    }
    pub fn is_baby(&self) -> bool {
        self.age < 0
    }
    /// vanilla AgeableMob.setAge (baby flag + dimensions on the boundary)
    pub fn set_age(&mut self, e: &mut EntityBase, new_age: i32) {
        let old = self.age;
        self.age = new_age;
        if (old < 0 && new_age >= 0) || (old >= 0 && new_age < 0) {
            e.data.set(data::BABY, DataValue::Bool(new_age < 0));
        }
        e.dims_override = if new_age < 0 { Some(self.species.baby_dims()) } else { None };
    }
    /// vanilla AgeableMob.ageUp(seconds, forced)
    pub fn age_up(&mut self, e: &mut EntityBase, seconds: i32, forced: bool) {
        let age = self.age;
        let mut age2 = age.wrapping_add(seconds.wrapping_mul(20));
        if age2 > 0 {
            age2 = 0;
        }
        let delta = age2 - age;
        self.set_age(e, age2);
        if forced {
            self.forced_age += delta;
            if self.forced_age_timer == 0 {
                self.forced_age_timer = 40;
            }
        }
        if self.age == 0 {
            let f = self.forced_age;
            self.set_age(e, f);
        }
    }
    fn is_age_locked(e: &EntityBase) -> bool {
        e.data.bool(data::AGE_LOCKED)
    }
    fn can_age_up(&self, e: &EntityBase) -> bool {
        self.is_baby() && !Self::is_age_locked(e)
    }
    pub fn is_in_love(&self) -> bool {
        self.in_love > 0
    }
    /// vanilla Animal.setInLove(player)
    pub fn set_in_love(&mut self, e: &EntityBase, player: Option<uuid::Uuid>) {
        self.in_love = 600;
        if player.is_some() {
            self.love_cause = player;
        }
        crate::combat::packets::broadcast_entity_event(e, 18);
    }
    pub fn is_food(&self, stack: &ItemStack) -> bool {
        !stack.is_empty() && crate::item::resources::get().item_in_tag(self.species.food_tag(), stack.item)
    }
    fn sheared(e: &EntityBase) -> bool {
        e.data.byte(data::SLOT_18) & 16 != 0
    }
    fn set_sheared(e: &mut EntityBase, v: bool) {
        let b = e.data.byte(data::SLOT_18);
        e.data.set(data::SLOT_18, DataValue::Byte(if v { b | 16 } else { b & !16 }));
    }
    fn color(e: &EntityBase) -> i8 {
        e.data.byte(data::SLOT_18) & 15
    }
    fn set_color(e: &mut EntityBase, c: i8) {
        let b = e.data.byte(data::SLOT_18);
        e.data.set(data::SLOT_18, DataValue::Byte((b & !15) | (c & 15)));
    }
    /// vanilla Mob.ate (Sheep: regrow wool, babies age up 60 s)
    pub fn ate(&mut self, e: &mut EntityBase) {
        if self.species == Species::Sheep {
            Self::set_sheared(e, false);
            if self.can_age_up(e) {
                self.age_up(e, 60, false);
            }
        }
    }
    /// The variant data value (registry id holder).
    fn variant_value(registry: &str, serializer: i32, name: &str) -> DataValue {
        let id = crate::data::installed().and_then(|d| d.registries.id_of(registry, name)).unwrap_or(0);
        let mut w = Vec::new();
        mc_protocol::codec::WriteExt::put_varint(&mut w, id as i32);
        DataValue::Raw(serializer, w)
    }
    /// vanilla `setVariant(holder)` (cow, pig, chicken)
    pub fn set_variant(&mut self, e: &mut EntityBase, variant: &str) {
        self.variant = mc_registry::qualified(variant);
        self.sync_variants(e);
    }
    fn sync_variants(&self, e: &mut EntityBase) {
        if let Some((vr, sr, vs, ss)) = self.species.variant_registries() {
            let (vslot, sslot) = match self.species {
                Species::Pig => (data::SLOT_19, data::SLOT_20),
                _ => (data::SLOT_18, data::SLOT_19),
            };
            e.data.set(vslot, Self::variant_value(vr, vs, &self.variant));
            e.data.set(sslot, Self::variant_value(sr, ss, &self.sound_variant));
        }
    }
    /// vanilla VariantUtils.selectVariantToSpawn: highest-priority matching spawn condition,
    /// random among those (level random); `None` if nothing matches.
    fn select_variant(ctx: &mut Ctx, registry: &str, pos: BlockPos) -> Option<String> {
        let data = crate::data::installed()?;
        let mut names: Vec<(u32, &str)> =
            data.registries.entry_names(registry)?.into_iter().filter_map(|n| data.registries.id_of(registry, n).map(|i| (i, n))).collect();
        names.sort();
        let biome = ctx.biome_at(pos);
        let mut entries: Vec<(i32, bool, &str)> = Vec::new();
        for (_, n) in &names {
            let j = data.registries.get_json(registry, n);
            for sel in j.and_then(|j| j.get("spawn_conditions")).and_then(|v| v.as_array()).into_iter().flatten() {
                let prio = sel.get("priority").and_then(|p| p.as_i64()).unwrap_or(0) as i32;
                let ok = match sel.get("condition") {
                    None => true,
                    Some(c) => match c.get("type").and_then(|t| t.as_str()) {
                        Some("minecraft:biome") => c.get("biomes").is_some_and(|b| biome_matches(ctx, biome, b)),
                        other => {
                            static ONCE: std::sync::Once = std::sync::Once::new();
                            let o = other.unwrap_or("?").to_string();
                            ONCE.call_once(move || tracing::warn!("unimplemented: variant spawn condition {o} (treated as not matching)"));
                            false
                        }
                    },
                };
                entries.push((prio, ok, n));
            }
        }
        // stable sort, highest priority first, then vanilla's filter
        entries.sort_by_key(|e| std::cmp::Reverse(e.0));
        let mut highest = i32::MIN;
        let mut kept: Vec<&str> = Vec::new();
        for (p, ok, n) in entries {
            if p < highest {
                continue;
            }
            if ok {
                highest = p;
                kept.push(n);
            }
        }
        if kept.is_empty() {
            return None;
        }
        let i = ctx.level.random.next_int_bound(kept.len() as i32) as usize;
        Some(kept[i].to_string())
    }
    /// vanilla *SoundVariants.pickRandomSoundVariant: Registry.getRandom (level random)
    fn random_sound_variant(ctx: &mut Ctx, registry: &str) -> Option<String> {
        let data = crate::data::installed()?;
        let mut names: Vec<(u32, &str)> =
            data.registries.entry_names(registry)?.into_iter().filter_map(|n| data.registries.id_of(registry, n).map(|i| (i, n))).collect();
        names.sort();
        if names.is_empty() {
            return None;
        }
        let i = ctx.level.random.next_int_bound(names.len() as i32) as usize;
        Some(names[i].1.to_string())
    }
    /// vanilla getSoundSet sounds
    fn sound(&self, which: &str) -> Option<String> {
        let reg = match self.species {
            Species::Cow => "minecraft:cow_sound_variant",
            Species::Pig => "minecraft:pig_sound_variant",
            Species::Chicken => "minecraft:chicken_sound_variant",
            Species::Sheep => return Some(format!("minecraft:entity.sheep.{which}")),
        };
        let data = crate::data::installed()?;
        let j = data.registries.get_json(reg, &self.sound_variant)?;
        let key = match which {
            "ambient" => "ambient_sound",
            "hurt" => "hurt_sound",
            "death" => "death_sound",
            _ => "step_sound",
        };
        j.get(key).and_then(|v| v.as_str()).map(mc_registry::qualified)
    }
    /// vanilla Animal.spawnChildFromBreeding + finalizeSpawnChildFromBreeding
    fn spawn_child(&mut self, e: &mut EntityBase, ctx: &mut Ctx, partner_h: crate::entity::Handle) {
        let Some(mut child) = crate::entity::mobs::new_mob(ctx, e.kind, e.pos) else { return };
        let (pv, pc) = match ctx
            .level
            .entities
            .get(partner_h)
            .and_then(|p| p.logic_as::<Animal>().map(|a| (a.variant.clone(), Animal::color_of(&p.base))))
        {
            Some(x) => x,
            None => return,
        };
        // vanilla getBreedOffspring: variant from either parent (entity random)
        if let Some(a) = child.logic.as_any_mut().downcast_mut::<Animal>() {
            match self.species {
                Species::Sheep => {
                    let mixed = mix_dye(Self::color(e), pc, &mut ctx.level.random);
                    Self::set_color(&mut child.base, mixed);
                }
                _ => {
                    a.variant = if e.liv().random.next_bool() { self.variant.clone() } else { pv };
                    a.sync_variants(&mut child.base);
                }
            }
            a.set_age(&mut child.base, BABY_START_AGE);
        }
        crate::entity::mobs::snap_to(&mut child.base, e.pos, 0.0, 0.0);
        // finalizeSpawnChildFromBreeding
        self.set_age(e, PARENT_AGE);
        self.in_love = 0;
        if let Some(p) = ctx.level.entities.get_mut(partner_h) {
            let crate::entity::Entity { base, logic } = p;
            if let Some(a) = logic.as_any_mut().downcast_mut::<Animal>() {
                a.set_age(base, PARENT_AGE);
                a.in_love = 0;
            }
        }
        crate::combat::packets::broadcast_entity_event(e, 18);
        if ctx.rule_bool("minecraft:mob_drops") {
            let xp = e.liv().random.next_int_bound(7) + 1;
            let pos = e.pos;
            crate::entity::types::experience_orb::award(ctx, pos, xp);
        }
        ctx.add_fresh_entity(child);
    }
    fn color_of(b: &EntityBase) -> i8 {
        Self::color(b)
    }
}

/// vanilla DyeColor.getMixedColor: the 2-dye crafting recipes of the vanilla data pack, else
/// one of the parents (level random).
fn mix_dye(a: i8, b: i8, r: &mut mc_worldgen::random::LegacyRandom) -> i8 {
    // white 0, orange 1, magenta 2, light_blue 3, yellow 4, lime 5, pink 6, gray 7,
    // light_gray 8, cyan 9, purple 10, blue 11, brown 12, green 13, red 14, black 15
    const PAIRS: [(i8, i8, i8); 9] =
        [(11, 13, 9), (15, 0, 7), (11, 0, 3), (7, 0, 8), (13, 0, 5), (10, 6, 2), (14, 4, 1), (14, 0, 6), (11, 14, 10)];
    for (x, y, out) in PAIRS {
        if (a == x && b == y) || (a == y && b == x) {
            return out;
        }
    }
    if r.next_bool() { a } else { b }
}

fn biome_matches(ctx: &Ctx, biome: u16, v: &serde_json::Value) -> bool {
    let data = ctx.data();
    let name = data.biome_names.get(biome as usize).cloned().unwrap_or_default();
    let one = |s: &str| -> bool {
        if let Some(tag) = s.strip_prefix('#') {
            let tags = data.registries.all_tags();
            let q = mc_registry::qualified(tag);
            tags.get("minecraft:worldgen/biome")
                .and_then(|m| m.get(&q).or_else(|| m.get(tag)))
                .is_some_and(|ids| ids.contains(&(biome as u32)))
        } else {
            mc_registry::qualified(s) == name
        }
    };
    match v {
        serde_json::Value::String(s) => one(s),
        serde_json::Value::Array(a) => a.iter().any(|x| x.as_str().is_some_and(one)),
        _ => false,
    }
}

/// vanilla SheepColorSpawnRules.getSheepColor (level random)
fn sheep_spawn_color(ctx: &mut Ctx, pos: BlockPos) -> i8 {
    let biome = ctx.biome_at(pos);
    let warm = biome_matches(ctx, biome, &serde_json::Value::String("#minecraft:spawns_warm_variant_farm_animals".into()));
    let cold = !warm && biome_matches(ctx, biome, &serde_json::Value::String("#minecraft:spawns_cold_variant_farm_animals".into()));
    // (singles..., common color with weight 82 → 499:1 with pink)
    let (singles, common): ([(i8, i32); 4], i8) = if warm {
        ([(7, 5), (8, 5), (0, 5), (15, 3)], 12)
    } else if cold {
        ([(8, 5), (7, 5), (0, 5), (12, 3)], 15)
    } else {
        ([(15, 5), (7, 5), (8, 5), (12, 3)], 0)
    };
    let r = &mut ctx.level.random;
    // WeightedList.getRandomOrThrow: nextInt(total) over the entries in order
    let mut sel = r.next_int_bound(5 + 5 + 5 + 3 + 82);
    for (c, w) in singles {
        sel -= w;
        if sel < 0 {
            return c;
        }
    }
    // commonColors: 499 × common, 1 × pink
    if r.next_int_bound(500) < 499 { common } else { 6 }
}

impl HurtHooks for Animal {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        self.sound("hurt")
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        self.sound("death")
    }
    fn sound_volume(&self, _e: &EntityBase) -> f32 {
        // vanilla AbstractCow.getSoundVolume 0.4; others 1.0
        if self.species == Species::Cow { 0.4 } else { 1.0 }
    }
    fn is_baby(&self, _e: &EntityBase) -> bool {
        self.is_baby()
    }
    fn experience_reward(&mut self, e: &mut EntityBase, _ctx: &mut Ctx) -> i32 {
        // vanilla Animal.getBaseExperienceReward: 1 + nextInt(3) (chicken jockeys: 10)
        if self.chicken_jockey {
            return 10;
        }
        1 + e.liv().random.next_int_bound(3)
    }
    fn before_actually_hurt(&mut self, _e: &mut EntityBase, _ctx: &mut Ctx, _src: &DamageSource, _amount: f32) {
        // vanilla Animal.actuallyHurt: resetLove()
        self.in_love = 0;
    }
    fn drop_custom_death_loot(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _src: &DamageSource, killed_by_player: bool) {
        crate::entity::ai::drop_mob_equipment(&self.mob, e, ctx, killed_by_player);
    }
}

impl MobLike for Animal {
    fn ai(&self) -> &Mob {
        &self.mob
    }
    /// vanilla Chicken constructor: `eggTime = random.nextInt(6000) + 6000` (after the
    /// LivingEntity yaw draw)
    fn after_construct(&mut self, e: &mut EntityBase) {
        if self.species == Species::Chicken {
            self.egg_time = e.liv().random.next_int_bound(6000) + 6000;
        }
    }
    fn ai_mut(&mut self) -> &mut Mob {
        &mut self.mob
    }
    fn goals(&mut self) -> &mut GoalSelector<Self> {
        &mut self.goals
    }
    fn target_goals(&mut self) -> &mut GoalSelector<Self> {
        &mut self.targets
    }
    fn register_goals(&mut self, _e: &mut EntityBase) {
        let food = self.species;
        let float = FloatGoal::new(self);
        match self.species {
            Species::Cow => {
                self.goals.add(0, float);
                self.goals.add(1, PanicGoal::new(2.0));
                self.goals.add(2, BreedGoal::new(1.0));
                self.goals.add(3, TemptGoal::new(1.25, Tempt::Food(food)));
                self.goals.add(4, FollowParentGoal::new(1.25));
                self.goals.add(5, RandomStrollGoal::water_avoiding(1.0));
                self.goals.add(6, LookAtPlayerGoal::player(6.0));
                self.goals.add(7, RandomLookAroundGoal::new());
            }
            Species::Pig => {
                self.goals.add(0, float);
                self.goals.add(1, PanicGoal::new(1.25));
                self.goals.add(3, BreedGoal::new(1.0));
                self.goals.add(4, TemptGoal::new(1.2, Tempt::Item("minecraft:carrot_on_a_stick")));
                self.goals.add(4, TemptGoal::new(1.2, Tempt::Food(food)));
                self.goals.add(5, FollowParentGoal::new(1.1));
                self.goals.add(6, RandomStrollGoal::water_avoiding(1.0));
                self.goals.add(7, LookAtPlayerGoal::player(6.0));
                self.goals.add(8, RandomLookAroundGoal::new());
            }
            Species::Sheep => {
                self.goals.add(0, float);
                self.goals.add(1, PanicGoal::new(1.25));
                self.goals.add(2, BreedGoal::new(1.0));
                self.goals.add(3, TemptGoal::new(1.1, Tempt::Food(food)));
                self.goals.add(4, FollowParentGoal::new(1.1));
                self.goals.add(5, EatBlockGoal::new());
                self.goals.add(6, RandomStrollGoal::water_avoiding(1.0));
                self.goals.add(7, LookAtPlayerGoal::player(6.0));
                self.goals.add(8, RandomLookAroundGoal::new());
            }
            Species::Chicken => {
                self.goals.add(0, float);
                self.goals.add(1, PanicGoal::new(1.4));
                self.goals.add(2, BreedGoal::new(1.0));
                self.goals.add(3, TemptGoal::new(1.0, Tempt::Food(food)));
                self.goals.add(4, FollowParentGoal::new(1.1));
                self.goals.add(5, RandomStrollGoal::water_avoiding(1.0));
                self.goals.add(6, LookAtPlayerGoal::player(6.0));
                self.goals.add(7, RandomLookAroundGoal::new());
            }
        }
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        self.sound("ambient")
    }
    fn walk_weight(&self) -> fn(&Ctx, BlockPos) -> f64 {
        random_pos::animal_weight
    }
    fn remove_when_far_away(&self, _e: &EntityBase, _d: f64) -> bool {
        // vanilla Animal.removeWhenFarAway
        false
    }
    fn custom_server_ai_step(&mut self, _e: &mut EntityBase, _ctx: &mut Ctx) {
        // vanilla Animal.customServerAiStep: getAge() != 0 → inLove = 0
        if self.age != 0 {
            self.in_love = 0;
        }
    }
    fn after_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        // ---- AgeableMob.aiStep
        if self.forced_age_timer > 0 {
            if self.forced_age_timer % 4 == 0 {
                random_particle_draws(e, true);
            }
            self.forced_age_timer -= 1;
        }
        if e.is_alive_living() {
            let age = self.age;
            if self.can_age_up(e) {
                self.set_age(e, age + 1);
            } else if age > 0 {
                self.set_age(e, age - 1);
            }
        }
        if self.age_lock_timer > 0 {
            if self.age_lock_timer % 2 == 0 {
                random_particle_draws(e, false);
            }
            self.age_lock_timer -= 1;
        }
        // ---- Animal.aiStep
        if self.age != 0 {
            self.in_love = 0;
        }
        if self.in_love > 0 {
            self.in_love -= 1;
            if self.in_love % 10 == 0 {
                // addParticle is client-only; the random draws happen on the server too
                let r = &mut e.liv().random;
                for _ in 0..3 {
                    r.next_gaussian();
                }
                random_particle_draws(e, true);
            }
        }
        // ---- Chicken.aiStep
        if self.species == Species::Chicken {
            self.flap_speed += if e.on_ground { -1.0f32 } else { 4.0 } * 0.3;
            self.flap_speed = self.flap_speed.clamp(0.0, 1.0);
            if !e.on_ground && self.flapping < 1.0 {
                self.flapping = 1.0;
            }
            self.flapping *= 0.9;
            if !e.on_ground && e.delta.y < 0.0 {
                e.delta = Vec3::new(e.delta.x, e.delta.y * 0.6, e.delta.z);
            }
            self.flap += self.flapping * 2.0;
            if e.is_alive_living() && !self.is_baby() && !self.chicken_jockey {
                self.egg_time -= 1;
                if self.egg_time <= 0 {
                    if gift_loot(ctx, e, self, "minecraft:gameplay/chicken_lay") {
                        let r = &mut e.liv().random;
                        let pitch = (r.next_float() - r.next_float()) * 0.2 + 1.0;
                        crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.chicken.egg", 1.0, pitch);
                    }
                    self.egg_time = e.liv().random.next_int_bound(6000) + 6000;
                }
            }
        }
    }
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
        let stack = ctx.players[player].item_in_hand(main_hand).clone();
        // Cow: milking
        if self.species == Species::Cow && stack.item_name() == "minecraft:bucket" && !self.is_baby() {
            let pos = ctx.players[player].pos;
            ctx.play_sound(None, pos, "minecraft:entity.cow.milk", crate::game::ctx::sound_source::PLAYERS, 1.0, 1.0);
            crate::combat::items::create_filled_result(ctx, player, main_hand, "minecraft:milk_bucket");
            return InteractionResult::Success;
        }
        // Sheep: shearing
        if self.species == Species::Sheep && stack.item_name() == "minecraft:shears" {
            if !Self::sheared(e) && !self.is_baby() {
                self.shear(e, ctx, &stack);
                crate::combat::items::hurt_held_item(ctx, player, main_hand, 1);
                return InteractionResult::SuccessServer;
            }
            return InteractionResult::Consume;
        }
        if self.species == Species::Pig && stack.item_name() == "minecraft:saddle" {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: saddling and riding pigs (vehicles)"));
        }
        // Animal.mobInteract: feeding
        if self.is_food(&stack) {
            let age = self.age;
            if age == 0 && self.in_love <= 0 {
                crate::combat::items::use_player_item(ctx, player, main_hand);
                let uuid = ctx.players[player].profile.id;
                self.set_in_love(e, Some(uuid));
                return InteractionResult::SuccessServer;
            }
            if self.can_age_up(e) {
                crate::combat::items::use_player_item(ctx, player, main_hand);
                // vanilla getSpeedUpSecondsWhenFeeding: (int)((ticks / 20) * 0.1f)
                let secs = (((-age) / 20) as f32 * 0.1) as i32;
                self.age_up(e, secs, true);
                return InteractionResult::Success;
            }
        }
        InteractionResult::Pass
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::BABY, DataValue::Bool(false));
        d.define(data::AGE_LOCKED, DataValue::Bool(false));
        match self.species {
            Species::Sheep => d.define(data::SLOT_18, DataValue::Byte(0)),
            Species::Pig => {
                d.define(data::SLOT_18, DataValue::Int(0));
                d.define(data::SLOT_19, Self::variant_value("minecraft:pig_variant", 28, "minecraft:temperate"));
                d.define(data::SLOT_20, Self::variant_value("minecraft:pig_sound_variant", 29, "minecraft:classic"));
            }
            Species::Cow => {
                d.define(data::SLOT_18, Self::variant_value("minecraft:cow_variant", 23, "minecraft:temperate"));
                d.define(data::SLOT_19, Self::variant_value("minecraft:cow_sound_variant", 24, "minecraft:classic"));
            }
            Species::Chicken => {
                d.define(data::SLOT_18, Self::variant_value("minecraft:chicken_variant", 30, "minecraft:temperate"));
                d.define(data::SLOT_19, Self::variant_value("minecraft:chicken_sound_variant", 31, "minecraft:classic"));
            }
        }
    }
    fn type_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn set_baby_flag(&mut self, e: &mut EntityBase, baby: bool) {
        self.set_age(e, if baby { BABY_START_AGE } else { 0 });
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("Age".into(), Tag::Int(self.age));
        out.insert("ForcedAge".into(), Tag::Int(self.forced_age));
        out.insert("AgeLocked".into(), Tag::Byte(Self::is_age_locked(e) as i8));
        out.insert("InLove".into(), Tag::Int(self.in_love));
        match self.love_cause {
            Some(u) => {
                out.insert("LoveCause".into(), crate::entity::persist::uuid_tag(&u));
            }
            None => {
                out.shift_remove("LoveCause");
            }
        }
        match self.species {
            Species::Sheep => {
                out.insert("Sheared".into(), Tag::Byte(Self::sheared(e) as i8));
                out.insert("Color".into(), Tag::Byte(Self::color(e)));
            }
            _ => {
                out.insert("variant".into(), Tag::String(self.variant.clone()));
                out.insert("sound_variant".into(), Tag::String(self.sound_variant.clone()));
            }
        }
        if self.species == Species::Chicken {
            out.insert("EggLayTime".into(), Tag::Int(self.egg_time));
            out.insert("IsChickenJockey".into(), Tag::Byte(self.chicken_jockey as i8));
        }
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        let age = c.get("Age").and_then(|v| v.as_i32()).unwrap_or(0);
        self.set_age(e, age);
        self.forced_age = c.get("ForcedAge").and_then(|v| v.as_i32()).unwrap_or(0);
        e.data.set(data::AGE_LOCKED, DataValue::Bool(c.get("AgeLocked").and_then(|v| v.as_bool()).unwrap_or(false)));
        self.in_love = c.get("InLove").and_then(|v| v.as_i32()).unwrap_or(0);
        self.love_cause = c.get("LoveCause").and_then(crate::entity::persist::uuid_from_tag);
        match self.species {
            Species::Sheep => {
                Self::set_sheared(e, c.get("Sheared").and_then(|v| v.as_bool()).unwrap_or(false));
                Self::set_color(e, c.get("Color").and_then(|v| v.as_i32()).unwrap_or(0) as i8);
            }
            _ => {
                if let Some(v) = c.get("variant").and_then(|v| v.as_str()) {
                    self.variant = mc_registry::qualified(v);
                }
                if let Some(v) = c.get("sound_variant").and_then(|v| v.as_str()) {
                    self.sound_variant = mc_registry::qualified(v);
                }
                self.sync_variants(e);
            }
        }
        if self.species == Species::Chicken {
            if let Some(t) = c.get("EggLayTime").and_then(|v| v.as_i32()) {
                self.egg_time = t;
            }
            self.chicken_jockey = c.get("IsChickenJockey").and_then(|v| v.as_bool()).unwrap_or(false);
        }
    }
    fn finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _d: &DifficultyInstance, _reason: SpawnReason, group: &mut GroupData) {
        // type-specific part first (vanilla Cow/Pig/Chicken/Sheep.finalizeSpawn → super)
        let pos = e.block_position();
        match self.species {
            Species::Sheep => {
                let c = sheep_spawn_color(ctx, pos);
                Self::set_color(e, c);
            }
            _ => {
                let (vr, sr, _, _) = self.species.variant_registries().expect("variant species");
                if let Some(v) = Self::select_variant(ctx, vr, pos) {
                    self.variant = v;
                }
                if let Some(s) = Self::random_sound_variant(ctx, sr) {
                    self.sound_variant = s;
                }
                self.sync_variants(e);
            }
        }
        // AgeableMob.finalizeSpawn (AgeableMobGroupData(true): baby chance 0.05 after the first)
        let g = group.ageable.get_or_insert((0, true, 0.05));
        if g.1 && g.0 > 0 && ctx.level.random.next_float() <= g.2 {
            self.set_age(e, BABY_START_AGE);
        }
        g.0 += 1;
        crate::entity::mobs::base_finalize(self, e, ctx);
    }
}

impl Animal {
    /// vanilla Sheep.shear: sound, the `shearing/sheep` loot table (1 entity per item with a
    /// random push), sheared flag
    fn shear(&mut self, e: &mut EntityBase, ctx: &mut Ctx, tool: &ItemStack) {
        crate::combat::packets::sound_entity(
            ctx,
            None,
            e,
            "minecraft:entity.sheep.shear",
            crate::game::ctx::sound_source::PLAYERS,
            1.0,
            1.0,
        );
        let drops = run_entity_table(ctx, e, self, "minecraft:shearing/sheep", Some(tool.clone()));
        for d in drops {
            for _ in 0..d.count {
                let mut one = d.clone();
                one.count = 1;
                let r = &mut e.liv().random;
                let dx = ((r.next_float() - r.next_float()) * 0.1) as f64;
                let dy = (r.next_float() * 0.05) as f64;
                let dz = ((r.next_float() - r.next_float()) * 0.1) as f64;
                crate::entity::living::hurt::spawn_at_location_with(ctx, e, one, 1.0, Vec3::new(dx, dy, dz));
            }
        }
        Self::set_sheared(e, true);
    }
}

/// The random draws of `getRandomX(1) / getRandomY() (+0.5) / getRandomZ(1)` for client-only
/// particles the server still computes.
fn random_particle_draws(e: &mut EntityBase, _with_y: bool) {
    let r = &mut e.liv().random;
    r.next_double();
    r.next_double();
    r.next_double();
}

fn run_entity_table(ctx: &mut Ctx, e: &EntityBase, a: &Animal, table: &str, tool: Option<ItemStack>) -> Vec<ItemStack> {
    super::run_entity_table(ctx, e, a, table, tool)
}

/// vanilla Mob.dropFromGiftLootTable(level, key, spawnAtLocation): true when it dropped items
fn gift_loot(ctx: &mut Ctx, e: &EntityBase, a: &Animal, table: &str) -> bool {
    let drops = run_entity_table(ctx, e, a, table, None);
    let any = !drops.is_empty();
    for d in drops {
        crate::entity::living::hurt::spawn_at_location(ctx, e, d, 0.0);
    }
    any
}

// ---- Animal goals -----------------------------------------------------------------------------

fn animal_of(ctx: &Ctx, id: i32) -> Option<(crate::entity::Handle, i32, bool, bool, bool)> {
    let h = ctx.level.entities.handle_of_id(id)?;
    let e = ctx.level.entities.get(h)?;
    let a = e.logic_as::<Animal>()?;
    Some((h, a.age, a.is_in_love(), e.base.is_alive_living(), a.mob.panicking))
}

/// vanilla BreedGoal
pub struct BreedGoal {
    speed: f64,
    partner: Option<i32>,
    love_time: i32,
}

impl BreedGoal {
    pub fn new(speed: f64) -> Box<Self> {
        Box::new(BreedGoal { speed, partner: None, love_time: 0 })
    }
}

impl Goal<Animal> for BreedGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !m.is_in_love() {
            return false;
        }
        // vanilla getNearbyEntities(class, forNonCombat().range(8).ignoreLineOfSight(), bb.inflate(8))
        let area = e.bb().inflate(8.0, 8.0, 8.0);
        let cond = TargetingConditions::for_non_combat().range(8.0).ignore_line_of_sight();
        let mut best: Option<(i32, f64)> = None;
        let mut cands: Vec<TargetInfo> = Vec::new();
        ctx.level.entities.query(&area, |_, o| {
            if o.base.kind == e.kind && o.base.id != e.id && o.base.bb().intersects(&area) {
                cands.push(sensing::info_entity(&o.base));
            }
            cands.len() < 256
        });
        for t in cands {
            if !cond.test(ctx, Some((e, None)), &t, None) {
                continue;
            }
            let Some((_, _, love, _, panicking)) = animal_of(ctx, t.id) else { continue };
            let d = {
                let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
                dx * dx + dy * dy + dz * dz
            };
            if love && !panicking && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((t.id, d));
            }
        }
        self.partner = best.map(|b| b.0);
        self.partner.is_some()
    }
    fn can_continue_to_use(&mut self, _m: &mut Animal, _e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let Some((_, _, love, alive, panicking)) = self.partner.and_then(|id| animal_of(ctx, id)) else { return false };
        alive && love && self.love_time < 60 && !panicking
    }
    fn stop(&mut self, _m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.partner = None;
        self.love_time = 0;
    }
    fn tick(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(t) = self.partner.and_then(|id| sensing::info(ctx, id)) else { return };
        let xmax = m.mob.max_head_x_rot as f32;
        m.mob.look_at_with(Vec3::new(t.pos.x, t.eye_y, t.pos.z), 10.0, xmax);
        let tp = BlockPos::new(crate::physics::floor(t.pos.x), crate::physics::floor(t.pos.y), crate::physics::floor(t.pos.z));
        let path = m.mob.nav.create_path_to_entity(e, ctx, &m.mob.malus, tp, 1);
        m.mob.nav.move_to_path(e, ctx, path, self.speed);
        self.love_time += 1;
        let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
        if self.love_time >= adjusted_tick_delay(true, 60)
            && dx * dx + dy * dy + dz * dz < 9.0
            && let Some(h) = ctx.level.entities.handle_of_id(t.id)
        {
            m.spawn_child(e, ctx, h);
        }
    }
    fn requires_update_every_tick(&self) -> bool {
        // vanilla Goal default false; BreedGoal does not override (ticks every other tick)
        false
    }
    fn name(&self) -> &'static str {
        "breed"
    }
}

/// What a TemptGoal follows
#[derive(Clone, Copy, Debug)]
pub enum Tempt {
    Food(Species),
    Item(&'static str),
}

/// vanilla TemptGoal (canScare = false for the farm animals)
pub struct TemptGoal {
    speed: f64,
    what: Tempt,
    player: Option<usize>,
    calm_down: i32,
    pub running: bool,
}

impl TemptGoal {
    pub fn new(speed: f64, what: Tempt) -> Box<Self> {
        Box::new(TemptGoal { speed, what, player: None, calm_down: 0, running: false })
    }
    fn tempting(&self, ctx: &Ctx, i: usize) -> bool {
        let p = &ctx.players[i];
        let test = |s: &ItemStack| match self.what {
            Tempt::Food(sp) => !s.is_empty() && crate::item::resources::get().item_in_tag(sp.food_tag(), s.item),
            Tempt::Item(n) => s.item_name() == n,
        };
        test(p.held_item()) || test(&p.inventory[crate::game::player::OFFHAND_SLOT])
    }
}

impl Goal<Animal> for TemptGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if self.calm_down > 0 {
            self.calm_down -= 1;
            return false;
        }
        let range = e.liv().attributes.value(crate::entity::attributes::attr::TEMPT_RANGE);
        let cond = TargetingConditions::for_non_combat().ignore_line_of_sight().range(range);
        let pos = e.pos;
        let mut best: Option<(usize, f64)> = None;
        let players: Vec<usize> = ctx.level_players().collect();
        for i in players {
            if !self.tempting(ctx, i) {
                continue;
            }
            let t = sensing::info_player(ctx, i);
            let mut s = std::mem::take(&mut m.mob.sensing);
            let ok = cond.test(ctx, Some((e, Some(&mut s))), &t, None);
            m.mob.sensing = s;
            if !ok {
                continue;
            }
            let (dx, dy, dz) = (t.pos.x - pos.x, t.pos.y - pos.y, t.pos.z - pos.z);
            let d = dx * dx + dy * dy + dz * dz;
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        self.player = best.map(|b| b.0);
        self.player.is_some()
    }
    fn start(&mut self, _m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.running = true;
    }
    fn stop(&mut self, m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.player = None;
        m.mob.nav.stop();
        self.calm_down = reduced_tick_delay(100);
        self.running = false;
    }
    fn tick(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(i) = self.player.filter(|&i| i < ctx.players.len()) else { return };
        let t = sensing::info_player(ctx, i);
        let (ymax, xmax) = ((m.mob.max_head_y_rot + 20) as f32, m.mob.max_head_x_rot as f32);
        m.mob.look_at_with(Vec3::new(t.pos.x, t.eye_y, t.pos.z), ymax, xmax);
        let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
        if dx * dx + dy * dy + dz * dz < 2.5 * 2.5 {
            m.mob.nav.stop();
        } else {
            let tp = BlockPos::new(crate::physics::floor(t.pos.x), crate::physics::floor(t.pos.y), crate::physics::floor(t.pos.z));
            let path = m.mob.nav.create_path_to_entity(e, ctx, &m.mob.malus, tp, 1);
            m.mob.nav.move_to_path(e, ctx, path, self.speed);
        }
    }
    fn name(&self) -> &'static str {
        "tempt"
    }
}

/// vanilla FollowParentGoal
pub struct FollowParentGoal {
    speed: f64,
    parent: Option<i32>,
    recalc: i32,
}

impl FollowParentGoal {
    pub fn new(speed: f64) -> Box<Self> {
        Box::new(FollowParentGoal { speed, parent: None, recalc: 0 })
    }
}

impl Goal<Animal> for FollowParentGoal {
    fn can_use(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if m.age >= 0 {
            return false;
        }
        let area = e.bb().inflate(8.0, 4.0, 8.0);
        let mut best: Option<(i32, f64)> = None;
        ctx.level.entities.query(&area, |_, o| {
            if o.base.kind == e.kind
                && o.base.bb().intersects(&area)
                && let Some(a) = o.logic_as::<Animal>()
                && a.age >= 0
            {
                let (dx, dy, dz) = (o.base.pos.x - e.pos.x, o.base.pos.y - e.pos.y, o.base.pos.z - e.pos.z);
                let d = dx * dx + dy * dy + dz * dz;
                if best.is_none_or(|(_, bd)| d <= bd) {
                    best = Some((o.base.id, d));
                }
            }
            true
        });
        match best {
            Some((id, d)) if d >= 9.0 => {
                self.parent = Some(id);
                true
            }
            _ => false,
        }
    }
    fn can_continue_to_use(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if m.age >= 0 {
            return false;
        }
        let Some(t) = self.parent.and_then(|id| sensing::info(ctx, id)) else { return false };
        if !t.alive {
            return false;
        }
        let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
        let d = dx * dx + dy * dy + dz * dz;
        (9.0..=256.0).contains(&d)
    }
    fn start(&mut self, _m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.recalc = 0;
    }
    fn stop(&mut self, _m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.parent = None;
    }
    fn tick(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) {
        self.recalc -= 1;
        if self.recalc > 0 {
            return;
        }
        self.recalc = adjusted_tick_delay(false, 10);
        let Some(t) = self.parent.and_then(|id| sensing::info(ctx, id)) else { return };
        let tp = BlockPos::new(crate::physics::floor(t.pos.x), crate::physics::floor(t.pos.y), crate::physics::floor(t.pos.z));
        let path = m.mob.nav.create_path_to_entity(e, ctx, &m.mob.malus, tp, 1);
        m.mob.nav.move_to_path(e, ctx, path, self.speed);
    }
    fn name(&self) -> &'static str {
        "follow_parent"
    }
}

/// vanilla EatBlockGoal (sheep)
pub struct EatBlockGoal {
    tick: i32,
}

impl EatBlockGoal {
    pub fn new() -> Box<Self> {
        Box::new(EatBlockGoal { tick: 0 })
    }
}

impl Goal<Animal> for EatBlockGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK | flag::JUMP
    }
    fn can_use(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let bound = adjusted_tick_delay(false, if m.is_baby() { 50 } else { 1000 });
        if e.liv().random.next_int_bound(bound) != 0 {
            return false;
        }
        let p = e.block_position();
        ctx.block_in_tag("minecraft:edible_for_sheep", ctx.block_state(p).block())
            || ctx.block_state(BlockPos::new(p.x, p.y - 1, p.z)).block() == crate::block::ids::GRASS_BLOCK
    }
    fn start(&mut self, m: &mut Animal, e: &mut EntityBase, _ctx: &mut Ctx) {
        self.tick = adjusted_tick_delay(false, 40);
        crate::combat::packets::broadcast_entity_event(e, 10);
        m.mob.nav.stop();
    }
    fn stop(&mut self, _m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.tick = 0;
    }
    fn can_continue_to_use(&mut self, _m: &mut Animal, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        self.tick > 0
    }
    fn tick(&mut self, m: &mut Animal, e: &mut EntityBase, ctx: &mut Ctx) {
        self.tick = (self.tick - 1).max(0);
        m.eat_animation_tick = self.tick;
        if self.tick != adjusted_tick_delay(false, 4) {
            return;
        }
        let p = e.block_position();
        let griefing = ctx.rule_bool("minecraft:mob_griefing");
        if ctx.block_in_tag("minecraft:edible_for_sheep", ctx.block_state(p).block()) {
            if griefing {
                ctx.destroy_block(p, false, None, 512);
            }
            m.ate(e);
            return;
        }
        let below = BlockPos::new(p.x, p.y - 1, p.z);
        if ctx.block_state(below).block() == crate::block::ids::GRASS_BLOCK {
            if griefing {
                let grass = crate::block::ids::GRASS_BLOCK.default_state();
                ctx.level_event(None, 2001, below, grass.0 as i32);
                ctx.set_block(below, crate::block::ids::DIRT.default_state(), 2);
            }
            m.ate(e);
        }
    }
    fn name(&self) -> &'static str {
        "eat_block"
    }
}

crate::impl_mob_logic!(Animal);
