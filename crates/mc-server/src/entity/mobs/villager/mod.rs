//! vanilla `Villager` (+ `AbstractVillager`, `AgeableMob` age, `InventoryCarrier`): a brain mob
//! with professions from job-site POIs, schedules, gossip/reputation, trading offers from the
//! 26.3 trade-set registries, restocking, levelling, breeding, iron-golem summoning, sleeping.
//!
//! The merchant menu itself is agent C2's (`menu/`): [`open_trading_screen`] is the seam; the
//! offers/xp/level API is on [`Villager`] (`offers`, `notify_trade`, `notify_trade_updated`,
//! `set_trading_player`, …) and [`with_villager`].
//!
//! OWNERSHIP: agent A2.

pub mod brain;
pub mod data;
pub mod gossip;
pub mod trades;

use mc_nbt::{Compound, List, Tag};
use mc_protocol::types::Vec3;
use uuid::Uuid;

use crate::block::InteractionResult;
use crate::entity::ai::brain::memory::{Mem, MemVal};
use crate::entity::ai::brain::{self as brainmod, Brain, BrainMob, BrainState, Schedule};
use crate::entity::ai::goal::GoalSelector;
use crate::entity::ai::nav::PathType;
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::{Mob, MobLike};
use crate::entity::damage::DamageSource;
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use data::VillagerData;
use gossip::{GossipContainer, GossipType};
use trades::MerchantOffers;

/// Synched data slots (AgeableMob 16/17, AbstractVillager 18, Villager 19/20).
pub mod slots {
    pub const BABY: u8 = 16;
    pub const AGE_LOCKED: u8 = 17;
    pub const UNHAPPY_COUNTER: u8 = 18;
    pub const VILLAGER_DATA: u8 = 19;
    pub const DATA_FINALIZED: u8 = 20;
}

/// vanilla `ReputationEventType`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reputation {
    ZombieVillagerCured,
    GolemKilled,
    VillagerHurt,
    VillagerKilled,
    Trade,
}

pub const BABY_START_AGE: i32 = -24000;

pub struct Villager {
    pub mob: Mob,
    goals: GoalSelector<Villager>,
    targets: GoalSelector<Villager>,
    pub brain: BrainState,
    logic: Brain<Villager>,
    brain_built: bool,
    schedule_pending: bool,
    // AgeableMob
    pub age: i32,
    pub forced_age: i32,
    pub forced_age_timer: i32,
    pub age_lock_timer: i32,
    // AbstractVillager
    /// trading player (network id)
    pub trading_player: Option<i32>,
    pub offers: Option<MerchantOffers>,
    pub inventory: [ItemStack; 8],
    // Villager
    pub data: VillagerData,
    pub last_traded_player: Option<i32>,
    pub food_level: i32,
    pub gossips: GossipContainer,
    pub last_gossip_time: i64,
    pub last_gossip_decay_time: i64,
    pub villager_xp: i32,
    pub last_restock_game_time: i64,
    pub number_of_restocks_today: i32,
    pub last_restock_check_day: i64,
}

pub const KEYS: &[&str] = &[
    "Age",
    "ForcedAge",
    "AgeLocked",
    "Offers",
    "Inventory",
    "VillagerData",
    "VillagerDataFinalized",
    "FoodLevel",
    "Gossips",
    "Xp",
    "LastRestock",
    "LastGossipDecay",
    "RestocksToday",
    "Brain",
];

impl Default for Villager {
    fn default() -> Self {
        Self::new()
    }
}

impl Villager {
    pub fn new() -> Villager {
        let k = crate::entity::types::kind("minecraft:villager");
        let mut mob = Mob::new(k, NavKind::Ground);
        // vanilla Villager ctor: doors, floating, required path length 48, picks up loot
        mob.nav.can_open_doors = true;
        mob.nav.can_float = true;
        mob.can_pick_up_loot = true;
        // AbstractVillager ctor: FIRE_IN_NEIGHBOR 16, FIRE -1
        mob.malus.set(PathType::FireInNeighbor, 16.0);
        mob.malus.set(PathType::Fire, -1.0);
        Villager {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            brain: BrainState::new(),
            logic: Brain::default(),
            brain_built: false,
            schedule_pending: true,
            age: 0,
            forced_age: 0,
            forced_age_timer: 0,
            age_lock_timer: 0,
            trading_player: None,
            offers: None,
            inventory: Default::default(),
            data: VillagerData::default(),
            last_traded_player: None,
            food_level: 0,
            gossips: GossipContainer::default(),
            last_gossip_time: 0,
            last_gossip_decay_time: 0,
            villager_xp: 0,
            last_restock_game_time: 0,
            number_of_restocks_today: 0,
            last_restock_check_day: 0,
        }
    }

    pub fn is_baby_v(&self) -> bool {
        self.age < 0
    }

    /// vanilla setVillagerData (a profession change drops the offers)
    pub fn set_villager_data(&mut self, e: &mut EntityBase, d: VillagerData) {
        if d.profession != self.data.profession {
            self.offers = None;
        }
        self.data = d;
        e.data.set(slots::VILLAGER_DATA, DataValue::Raw(data::SERIALIZER_VILLAGER_DATA, d.network()));
    }
    pub fn set_data_finalized(&mut self, e: &mut EntityBase, v: bool) {
        e.data.set(slots::DATA_FINALIZED, DataValue::Bool(v));
    }
    pub fn data_finalized(e: &EntityBase) -> bool {
        e.data.bool(slots::DATA_FINALIZED)
    }
    fn unhappy(e: &EntityBase) -> i32 {
        e.data.int(slots::UNHAPPY_COUNTER)
    }

    // ---- AgeableMob ----
    /// vanilla AgeableMob.setAge (boundary: baby flag, dimensions, ageBoundaryReached)
    pub fn set_age(&mut self, e: &mut EntityBase, ctx: Option<&mut Ctx>, new_age: i32) {
        let old = self.age;
        self.age = new_age;
        if (old < 0 && new_age >= 0) || (old >= 0 && new_age < 0) {
            e.data.set(slots::BABY, DataValue::Bool(new_age < 0));
            e.dims_override = if new_age < 0 { Some([0.49, 0.98, 0.63]) } else { None };
            // vanilla Villager.ageBoundaryReached → refreshBrain (server)
            if self.brain_built {
                brainmod::refresh(self, e, ctx);
                self.schedule_pending = true;
            }
        }
    }

    // ---- inventory (SimpleContainer(8)) ----
    pub fn count_item(&self, name: &str) -> i32 {
        self.inventory.iter().filter(|s| s.is(name)).map(|s| s.count).sum()
    }
    /// vanilla SimpleContainer.removeItemType(item, count)
    pub fn remove_item_type(&mut self, name: &str, mut count: i32) {
        for s in self.inventory.iter_mut() {
            if count <= 0 {
                break;
            }
            if s.is(name) {
                let n = s.count.min(count);
                s.shrink(n);
                count -= n;
                if s.count <= 0 {
                    *s = ItemStack::EMPTY;
                }
            }
        }
    }
    /// vanilla SimpleContainer.canAddItem
    pub fn can_add_item(&self, stack: &ItemStack) -> bool {
        self.inventory.iter().any(|s| s.is_empty() || (crate::item::same_item_same_components(s, stack) && s.count < s.max_stack_size()))
    }
    /// vanilla SimpleContainer.addItem: merge into matching stacks, then empty slots; the
    /// remainder is returned
    pub fn add_item(&mut self, mut stack: ItemStack) -> ItemStack {
        for s in self.inventory.iter_mut() {
            if stack.is_empty() {
                break;
            }
            if !s.is_empty() && crate::item::same_item_same_components(s, &stack) {
                let room = s.max_stack_size().min(64) - s.count;
                let n = room.min(stack.count);
                if n > 0 {
                    s.grow(n);
                    stack.shrink(n);
                }
            }
        }
        if stack.is_empty() {
            return ItemStack::EMPTY;
        }
        for s in self.inventory.iter_mut() {
            if s.is_empty() {
                *s = stack;
                return ItemStack::EMPTY;
            }
        }
        stack
    }
    pub fn has_farm_seeds(&self) -> bool {
        let res = crate::item::resources::get();
        self.inventory.iter().any(|s| !s.is_empty() && res.item_in_tag("minecraft:villager_plantable_seeds", s.item))
    }
    fn count_food_points(&self) -> i32 {
        self.inventory.iter().map(|s| villager_food(s).map(|n| n * s.count).unwrap_or(0)).sum()
    }
    pub fn has_excess_food(&self) -> bool {
        self.count_food_points() >= 24
    }
    pub fn wants_more_food(&self) -> bool {
        self.count_food_points() < 12
    }
    /// vanilla canBreed: enough food, awake, adult with age 0
    pub fn can_breed(&self, e: &EntityBase) -> bool {
        self.food_level + self.count_food_points() >= 12 && !crate::entity::living::sleep::is_sleeping(e) && self.age == 0
    }
    /// vanilla eatAndDigestFood
    pub fn eat_and_digest_food(&mut self) {
        // eatUntilFull
        if self.food_level < 12 {
            'outer: for i in 0..self.inventory.len() {
                let Some(n) = villager_food(&self.inventory[i]) else { continue };
                let count = self.inventory[i].count;
                let mut remove = 0;
                for _ in 0..count {
                    self.food_level += n;
                    remove += 1;
                    if self.food_level >= 12 {
                        self.inventory[i].shrink(remove);
                        if self.inventory[i].count <= 0 {
                            self.inventory[i] = ItemStack::EMPTY;
                        }
                        break 'outer;
                    }
                }
                self.inventory[i].shrink(remove);
                if self.inventory[i].count <= 0 {
                    self.inventory[i] = ItemStack::EMPTY;
                }
            }
        }
        self.food_level -= 12;
    }

    // ---- trading ----
    /// vanilla AbstractVillager.getOffers (generated on first use)
    pub fn offers(&mut self, e: &EntityBase, ctx: &mut Ctx) -> &MerchantOffers {
        if self.offers.is_none() {
            self.offers = Some(MerchantOffers::default());
            self.update_trades(e, ctx);
        }
        self.offers.as_ref().expect("set")
    }
    /// vanilla Villager.updateTrades: add the trade set of the current level
    pub fn update_trades(&mut self, e: &EntityBase, ctx: &mut Ctx) {
        let Some(set) = data::trade_set(self.data.profession, self.data.level) else { return };
        let snap = self.snapshot(e);
        let mut offers = self.offers.take().unwrap_or_default();
        trades::add_offers_from_trade_set(ctx, &mut offers, &set, snap, e.pos);
        self.offers = Some(offers);
        if let Some(p) = self.trading_player {
            self.update_special_prices(e, ctx, p);
        }
    }
    fn snapshot(&self, e: &EntityBase) -> crate::predicate::entity::EntitySnapshot {
        let nbt = crate::entity::persist::save_parts(e, self).unwrap_or_default();
        let mut s = crate::loot::world::snapshot_from_nbt("minecraft:villager", nbt, e.pos);
        s.uuid = e.uuid;
        // entity data component used by trade predicates (`minecraft:villager/variant`)
        s.components.insert("minecraft:villager/variant".into(), Tag::String(self.data.type_name().into()));
        s
    }
    /// vanilla setTradingPlayer (clearing it stops trading: special prices reset)
    pub fn set_trading_player(&mut self, e: &EntityBase, ctx: &mut Ctx, player: Option<i32>) {
        let stop = self.trading_player.is_some() && player.is_none();
        self.trading_player = player;
        if stop {
            self.reset_special_prices(e, ctx);
        }
    }
    fn reset_special_prices(&mut self, e: &EntityBase, ctx: &mut Ctx) {
        let _ = self.offers(e, ctx);
        if let Some(o) = &mut self.offers {
            for x in o.0.iter_mut() {
                x.special_price_diff = 0;
            }
        }
    }
    /// vanilla updateSpecialPrices(player): reputation and Hero of the Village discounts
    pub fn update_special_prices(&mut self, e: &EntityBase, ctx: &mut Ctx, player_id: i32) {
        self.reset_special_prices(e, ctx);
        let Some(pi) = ctx.players.iter().position(|p| p.entity_id == player_id) else { return };
        let uuid = ctx.players[pi].profile.id;
        let rep = self.gossips.reputation(uuid, |_| true);
        let hero = ctx.players[pi].combat.living.effects.get(crate::entity::effects::id::HERO_OF_THE_VILLAGE).map(|x| x.amplifier);
        // vanilla: 0.3f + 0.0625f * amplifier (float), widened to double
        let hero_mod = hero.map(|a| (0.3f32 + 0.0625f32 * a as f32) as f64).unwrap_or(0.0);
        if let Some(o) = &mut self.offers {
            for x in o.0.iter_mut() {
                if rep != 0 {
                    x.special_price_diff -= ((rep as f32 * x.price_multiplier).floor()) as i32;
                }
                if hero_mod > 0.0 {
                    let red = (hero_mod * x.base_cost_a.count as f64).floor() as i32;
                    x.special_price_diff -= red.max(1);
                }
            }
        }
    }
    /// vanilla AbstractVillager.notifyTrade(offer): uses++, ambient sound timer, xp reward
    pub fn notify_trade(&mut self, e: &mut EntityBase, ctx: &mut Ctx, index: usize) {
        let Some(offer) = self.offers.as_mut().and_then(|o| o.0.get_mut(index)) else { return };
        offer.increase_uses();
        let offer = offer.clone();
        self.mob.ambient_sound_time = -self.mob.ambient_sound_interval;
        self.reward_trade_xp(e, ctx, &offer);
    }
    /// vanilla notifyTradeUpdated(stack): yes/no sound, rate limited by the ambient timer
    pub fn notify_trade_updated(&mut self, e: &mut EntityBase, ctx: &mut Ctx, stack: &ItemStack) {
        if self.mob.ambient_sound_time > -self.mob.ambient_sound_interval + 20 {
            self.mob.ambient_sound_time = -self.mob.ambient_sound_interval;
            let s = if stack.is_empty() { "minecraft:entity.villager.no" } else { "minecraft:entity.villager.yes" };
            self.make_sound(e, ctx, s);
        }
    }
    /// vanilla Mob.makeSound(sound): getSoundVolume (1.0), getVoicePitch
    fn make_sound(&self, e: &mut EntityBase, ctx: &mut Ctx, s: &str) {
        let pitch = crate::entity::living::hurt::voice_pitch(e.liv(), self.is_baby_v());
        crate::entity::living::tick::play_entity_sound(e, ctx, s, 1.0, pitch);
    }
    /// vanilla Villager.rewardTradeXp
    fn reward_trade_xp(&mut self, e: &mut EntityBase, ctx: &mut Ctx, offer: &trades::MerchantOffer) {
        let mut pop = 3 + e.liv().random.next_int_bound(4);
        self.villager_xp += offer.xp;
        self.last_traded_player = self.trading_player;
        if self.should_increase_level() {
            self.increase_merchant_career(e, ctx);
            let eff = crate::entity::effects::EffectInstance::simple(crate::entity::effects::id::REGENERATION, 200, 0);
            let kind = e.kind;
            let (changed, _) = e.liv().add_effect(kind, eff);
            if changed {
                crate::combat::packets::effect_updated_for_passengers(ctx, e, crate::entity::effects::id::REGENERATION);
            }
            pop += 5;
        }
        if offer.reward_exp {
            let orb = crate::entity::types::experience_orb::new_orb(ctx, Vec3::new(e.pos.x, e.pos.y + 0.5, e.pos.z), pop);
            ctx.add_fresh_entity(orb);
        }
    }
    fn should_increase_level(&self) -> bool {
        let lvl = self.data.level;
        VillagerData::can_level_up(lvl) && self.villager_xp >= VillagerData::max_xp_per_level(lvl)
    }
    fn increase_merchant_career(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let d = VillagerData { level: self.data.level + 1, ..self.data };
        self.set_villager_data(e, d);
        self.update_trades(e, ctx);
    }
    /// vanilla restock()
    pub fn restock(&mut self, e: &EntityBase, ctx: &mut Ctx) {
        let _ = self.offers(e, ctx);
        if let Some(o) = &mut self.offers {
            for x in o.0.iter_mut() {
                x.update_demand();
            }
            for x in o.0.iter_mut() {
                x.reset_uses();
            }
        }
        if let Some(p) = self.trading_player {
            self.update_special_prices(e, ctx, p);
        }
        self.last_restock_game_time = ctx.game_time();
        self.number_of_restocks_today += 1;
    }
    fn allowed_to_restock(&self, ctx: &Ctx) -> bool {
        self.number_of_restocks_today == 0 || (self.number_of_restocks_today < 2 && ctx.game_time() > self.last_restock_game_time + 2400)
    }
    fn needs_to_restock(&mut self, e: &EntityBase, ctx: &mut Ctx) -> bool {
        // vanilla iterates getOffers(): generates the offers on first use
        self.offers(e, ctx).0.iter().any(|x| x.needs_restock())
    }
    /// vanilla shouldRestock(level)
    pub fn should_restock(&mut self, e: &EntityBase, ctx: &mut Ctx) -> bool {
        let half_day = self.last_restock_game_time + 12000;
        let gt = ctx.game_time();
        let mut new_day = gt > half_day;
        // Timelines.OVERWORLD_DAY period count on its clock
        let day = ctx.world.clock_ticks("minecraft:overworld").div_euclid(24000);
        new_day |= self.last_restock_check_day > 0 && day > self.last_restock_check_day;
        self.last_restock_check_day = day;
        if new_day {
            self.last_restock_game_time = gt;
            self.catch_up_demand(e, ctx);
            self.number_of_restocks_today = 0;
        }
        self.allowed_to_restock(ctx) && self.needs_to_restock(e, ctx)
    }
    fn catch_up_demand(&mut self, e: &EntityBase, ctx: &mut Ctx) {
        let missed = 2 - self.number_of_restocks_today;
        if missed > 0 {
            // vanilla getOffers(): generated on first use
            let _ = self.offers(e, ctx);
            if let Some(o) = &mut self.offers {
                for x in o.0.iter_mut() {
                    x.reset_uses();
                }
                for _ in 0..missed {
                    for x in o.0.iter_mut() {
                        x.update_demand();
                    }
                }
            }
        }
        if let Some(p) = self.trading_player {
            self.update_special_prices(e, ctx, p);
        }
    }
    /// vanilla playWorkSound
    pub fn play_work_sound(&self, e: &mut EntityBase, ctx: &mut Ctx) {
        if let Some(s) = data::work_sound(self.data.profession) {
            self.make_sound(e, ctx, s);
        }
    }

    // ---- gossip / reputation ----
    /// vanilla gossip(level, target, timestamp)
    pub fn gossip(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: i32, ts: i64) {
        if !(ts < self.last_gossip_time || ts >= self.last_gossip_time + 1200) {
            return;
        }
        let Some((tl, tg)) = brainmod::read_other::<Villager, _>(ctx, target, |v, _| (v.last_gossip_time, v.gossips.clone())) else {
            return;
        };
        if ts >= tl && ts < tl + 1200 {
            return;
        }
        let n = self.gossips.transfer_from(&tg, &mut e.liv().random, 10);
        self.last_gossip_time = ts;
        brainmod::with_other::<Villager, _>(ctx, target, |v, _| v.last_gossip_time = ts);
        self.spawn_golem_if_needed(e, ctx, ts, 5);
        if let Some(p) = self.trading_player
            && n > 0
        {
            self.update_special_prices(e, ctx, p);
        }
    }
    fn maybe_decay_gossip(&mut self, ctx: &Ctx) {
        let ts = ctx.game_time();
        if self.last_gossip_decay_time == 0 {
            self.last_gossip_decay_time = ts;
        } else if ts >= self.last_gossip_decay_time + 24000 {
            self.gossips.decay();
            self.last_gossip_decay_time = ts;
        }
    }
    /// vanilla onReputationEventFrom(type, source)
    pub fn on_reputation_event(&mut self, e: &EntityBase, ctx: &mut Ctx, t: Reputation, source: Uuid) {
        match t {
            Reputation::ZombieVillagerCured => {
                self.gossips.add(source, GossipType::MajorPositive, 20);
                self.gossips.add(source, GossipType::MinorPositive, 25);
            }
            Reputation::Trade => self.gossips.add(source, GossipType::Trading, 2),
            Reputation::VillagerHurt => self.gossips.add(source, GossipType::MinorNegative, 25),
            Reputation::VillagerKilled => self.gossips.add(source, GossipType::MajorNegative, 25),
            Reputation::GolemKilled => {}
        }
        if let Some(p) = self.trading_player
            && ctx.players.iter().any(|x| x.entity_id == p && x.profile.id == source)
        {
            self.update_special_prices(e, ctx, p);
        }
    }

    // ---- golems ----
    fn golem_spawn_conditions_met(&self, gt: i64) -> bool {
        self.brain.mem.long(Mem::LastSlept).is_some_and(|l| gt - l < 24000)
    }
    pub fn wants_to_spawn_golem(&self, gt: i64) -> bool {
        self.golem_spawn_conditions_met(gt) && !self.brain.mem.has(Mem::GolemDetectedRecently)
    }
    /// vanilla spawnGolemIfNeeded(level, timestamp, villagersNeededToAgree)
    pub fn spawn_golem_if_needed(&mut self, e: &EntityBase, ctx: &mut Ctx, _ts: i64, needed: usize) {
        let gt = ctx.game_time();
        if !self.wants_to_spawn_golem(gt) {
            return;
        }
        let area = e.bb().inflate(10.0, 10.0, 10.0);
        let villager = crate::entity::types::kind("minecraft:villager");
        let mut nearby: Vec<i32> = Vec::new();
        ctx.level.entities.query(&area, |_, x| {
            if x.base.kind == villager && x.base.bb().intersects(&area) {
                nearby.push(x.base.id);
            }
            true
        });
        // vanilla getEntitiesOfClass includes the caller itself (it is outside the store here)
        let mut wanting = 1usize;
        for id in &nearby {
            if wanting >= 5 {
                break;
            }
            if brainmod::read_other::<Villager, _>(ctx, *id, |v, _| v.wants_to_spawn_golem(gt)).unwrap_or(false) {
                wanting += 1;
            }
        }
        if wanting < needed {
            return;
        }
        let golem = crate::entity::types::kind("minecraft:iron_golem");
        if crate::entity::spawn::util::try_spawn_mob(
            ctx,
            golem,
            SpawnReason::MobSummoned,
            e.block_position(),
            10,
            8,
            6,
            crate::entity::spawn::util::Strategy::LegacyIronGolem,
            false,
        )
        .is_none()
        {
            return;
        }
        crate::entity::ai::brain::sensors::golem_detected(&mut self.brain);
        for id in nearby {
            brainmod::with_other::<Villager, _>(ctx, id, |v, _| crate::entity::ai::brain::sensors::golem_detected(&mut v.brain));
        }
    }

    // ---- POIs ----
    /// vanilla releasePoi(memoryType)
    pub fn release_poi(&mut self, ctx: &mut Ctx, mem: Mem) {
        let Some(g) = self.brain.mem.global_pos(mem).cloned() else { return };
        if g.dimension != ctx.level.dim.name {
            // vanilla resolves the POI's own level; mcrs' POI managers are per level and the
            // Ctx sees one level: other-dimension POIs are left claimed (logged)
            tracing::debug!("villager POI {:?} in another dimension not released", g);
            return;
        }
        let Some(t) = crate::entity::poi::get_type(ctx, g.pos) else { return };
        let ok = match mem {
            Mem::Home => t == crate::entity::poi::types::HOME,
            Mem::JobSite => data::holds_job_site(self.data.profession, t),
            Mem::PotentialJobSite => crate::entity::poi::is_acquirable_job(ctx, t),
            Mem::MeetingPoint => t == crate::entity::poi::types::MEETING,
            _ => false,
        };
        if ok {
            crate::entity::poi::release(ctx, g.pos);
        }
    }
    fn release_all_pois(&mut self, ctx: &mut Ctx) {
        for m in [Mem::Home, Mem::JobSite, Mem::PotentialJobSite, Mem::MeetingPoint] {
            self.release_poi(ctx, m);
        }
    }

    /// vanilla finalizeVillagerType(level, pos)
    fn finalize_villager_type(&mut self, e: &mut EntityBase, ctx: &Ctx) {
        if !Self::data_finalized(e) {
            let bid = ctx.biome_at(e.block_position());
            let name = ctx.level.biomes.get(bid as usize).cloned().unwrap_or_default();
            let d = VillagerData { ty: data::type_by_biome(&name), ..self.data };
            self.set_villager_data(e, d);
            self.set_data_finalized(e, true);
        }
    }

    fn ensure_brain(&mut self, e: &mut EntityBase) {
        if !self.brain_built {
            self.brain_built = true;
            let (b, regs) = self.make_brain(e);
            for r in regs {
                self.brain.add_activity(r);
            }
            self.logic = b;
        }
    }
}

/// vanilla `DataComponents.VILLAGER_FOOD` nutrition of a stack
pub fn villager_food(s: &ItemStack) -> Option<i32> {
    if s.is_empty() {
        return None;
    }
    let c = s.component("minecraft:villager_food")?;
    match c.as_ref() {
        Tag::Compound(m) => m.get("nutrition").and_then(|t| t.as_i32()),
        _ => None,
    }
}

/// `canBreed()` of another villager in the level
pub fn can_breed_target(ctx: &Ctx, id: i32) -> bool {
    brainmod::read_other::<Villager, _>(ctx, id, |v, b| v.can_breed(b)).unwrap_or(false)
}

/// vanilla VillagerMakeLove.breed: `getBreedOffspring`, parents' age 6000, baby at the source.
pub fn breed(m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, other: i32) -> Option<i32> {
    let roll = e.liv().random.next_double();
    let other_type = brainmod::read_other::<Villager, _>(ctx, other, |v, _| v.data.ty)?;
    let ty = if roll < 0.5 {
        let bid = ctx.biome_at(e.block_position());
        let name = ctx.level.biomes.get(bid as usize).cloned().unwrap_or_default();
        data::type_by_biome(&name)
    } else if roll < 0.75 {
        m.data.ty
    } else {
        other_type
    };
    let kind = crate::entity::types::kind("minecraft:villager");
    let mut child = crate::entity::mobs::new_mob(ctx, kind, e.pos)?;
    {
        let base = &mut child.base;
        let v = child.logic.as_any_mut().downcast_mut::<Villager>()?;
        let d = VillagerData { ty, profession: data::NONE, level: v.data.level };
        v.set_villager_data(base, d);
        v.set_data_finalized(base, true);
    }
    m.set_age(e, Some(&mut *ctx), 6000);
    brainmod::with_other::<Villager, _>(ctx, other, |v, b| v.set_age(b, None, 6000));
    {
        let base = &mut child.base;
        if let Some(v) = child.logic.as_any_mut().downcast_mut::<Villager>() {
            v.set_age(base, None, BABY_START_AGE);
        }
    }
    crate::entity::mobs::snap_to(&mut child.base, e.pos, 0.0, 0.0);
    let id = child.base.id;
    let h = ctx.add_fresh_entity(child)?;
    if let Some(c) = ctx.level.entities.get(h) {
        crate::combat::packets::broadcast_entity_event(&c.base, 12);
    }
    Some(id)
}

/// Run `f` on the villager with network id `id` in the context's level (merchant API for the
/// menu code: offers, trades, trading player).
pub fn with_villager<R>(ctx: &mut Ctx, id: i32, f: impl FnOnce(&mut Villager, &mut EntityBase, &mut Ctx) -> R) -> Option<R> {
    let h = ctx.level.entities.handle_of_id(id)?;
    let mut ent = ctx.level.entities.take(h)?;
    let r = {
        let crate::entity::Entity { base, logic } = &mut *ent;
        logic.as_any_mut().downcast_mut::<Villager>().map(|v| f(v, base, ctx))
    };
    ctx.level.entities.put_back(h, ent);
    r
}

/// vanilla `Merchant.openTradingScreen(player, title, level)`: the merchant menu is agent C2's;
/// until it exists the trade is refused (logged once) and the trading player is cleared again.
pub fn open_trading_screen(m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, player: usize) -> bool {
    if crate::menu::merchant::open_trading_screen(m, e, ctx, player) {
        return true;
    }
    m.set_trading_player(e, ctx, None);
    false
}

impl HurtHooks for Villager {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some("minecraft:entity.villager.hurt".into())
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some("minecraft:entity.villager.death".into())
    }
    fn is_baby(&self, _e: &EntityBase) -> bool {
        self.is_baby_v()
    }
    fn after_hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, _amount: f32) {
        // vanilla Villager.setLastHurtByMob: VILLAGER_HURT reputation, angry particles (13) for
        // players
        if let Some(c) = &src.causing
            && c.is_living
        {
            self.on_reputation_event(e, ctx, Reputation::VillagerHurt, c.uuid);
            if e.is_alive_living() && c.is_player {
                crate::combat::packets::broadcast_entity_event(e, 13);
            }
        }
    }
    fn on_death(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource) {
        tracing::info!("Villager {} died, message: '{}'", e.uuid, src.ty.name);
        if let Some(c) = &src.causing {
            // vanilla tellWitnessesThatIWasMurdered: visible villagers get VILLAGER_KILLED
            let villager = crate::entity::types::kind("minecraft:villager");
            let witnesses: Vec<i32> = self.brain.mem.find_all_visible(ctx, e, |t| t.kind == villager).into_iter().map(|t| t.id).collect();
            let who = c.uuid;
            for w in witnesses {
                with_villager(ctx, w, |v, b, ctx| v.on_reputation_event(b, ctx, Reputation::VillagerKilled, who));
            }
        }
        self.release_all_pois(ctx);
        // AbstractVillager.die → stopTrading
        self.set_trading_player(e, ctx, None);
    }
}

impl BrainMob for Villager {
    fn brain(&mut self) -> &mut BrainState {
        &mut self.brain
    }
    fn brain_ref(&self) -> &BrainState {
        &self.brain
    }
    fn brain_logic(&mut self) -> &mut Brain<Self> {
        &mut self.logic
    }
    fn make_brain(&mut self, e: &mut EntityBase) -> (Brain<Self>, Vec<brainmod::ActivityReg>) {
        let baby = self.is_baby_v();
        let prof = self.data.profession;
        let random = &mut e.liv().random;
        Brain::build(&mut self.brain.mem, random, brain::villager_sensors(), &[], brain::villager_activities(baby, prof))
    }
    fn after_brain_made(&mut self, _e: &mut EntityBase, ctx: Option<&Ctx>) {
        // vanilla registerBrainGoals: schedule + updateActivityFromSchedule
        self.brain.schedule = Some(if self.is_baby_v() { Schedule::BabyVillager } else { Schedule::Villager });
        match ctx {
            Some(c) => self.brain.update_activity_from_schedule(c),
            None => self.schedule_pending = true,
        }
    }
    fn stop_sleeping(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        crate::entity::living::sleep::stop_sleeping(e, ctx);
        self.brain.mem.set(Mem::LastWoken, MemVal::Long(ctx.game_time()));
    }
}

impl MobLike for Villager {
    fn ai(&self) -> &Mob {
        &self.mob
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
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if !self.brain_built {
            self.ensure_brain(e);
            self.after_brain_made(e, None);
        }
        if self.schedule_pending {
            self.schedule_pending = false;
            self.brain.schedule = Some(if self.is_baby_v() { Schedule::BabyVillager } else { Schedule::Villager });
            self.brain.update_activity_from_schedule(ctx);
        }
        // vanilla Villager ctor: navigation.setRequiredPathLength(48)
        if self.mob.nav.path.is_none() && e.tick_count <= 1 {
            self.mob.nav.set_required_path_length(e, 48.0);
        }
    }
    fn custom_server_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        brainmod::tick(self, e, ctx);
        if let Some(p) = self.last_traded_player.take()
            && let Some(u) = ctx.players.iter().find(|x| x.entity_id == p).map(|x| x.profile.id)
        {
            self.on_reputation_event(e, ctx, Reputation::Trade, u);
            crate::combat::packets::broadcast_entity_event(e, 14);
        }
        // vanilla: !isNoAi() && random.nextInt(100) == 0 && raid at pos (no raids in mcrs)
        if !self.mob.no_ai {
            let _ = e.liv().random.next_int_bound(100);
        }
        if self.offers.as_ref().is_none_or(|o| o.0.is_empty()) && self.trading_player.is_some() {
            self.set_trading_player(e, ctx, None);
        }
    }
    fn after_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        // AgeableMob.aiStep
        if self.forced_age_timer > 0 {
            if self.forced_age_timer % 4 == 0 {
                let r = &mut e.liv().random;
                let _ = (r.next_double(), r.next_double(), r.next_double());
            }
            self.forced_age_timer -= 1;
        }
        if e.is_alive_living() {
            let age = self.age;
            let locked = e.data.bool(slots::AGE_LOCKED);
            if age < 0 && !locked {
                self.set_age(e, Some(ctx), age + 1);
            } else if age > 0 {
                self.set_age(e, Some(ctx), age - 1);
            }
        }
        if self.age_lock_timer > 0 {
            if self.age_lock_timer % 2 == 0 {
                let r = &mut e.liv().random;
                let _ = (r.next_double(), r.next_double(), r.next_double());
            }
            self.age_lock_timer -= 1;
        }
    }
    fn after_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let u = Self::unhappy(e);
        if u > 0 {
            e.data.set(slots::UNHAPPY_COUNTER, DataValue::Int(u - 1));
        }
        self.maybe_decay_gossip(ctx);
    }
    fn ambient_sound(&self, e: &EntityBase) -> Option<String> {
        if crate::entity::living::sleep::is_sleeping(e) {
            return None;
        }
        Some(if self.trading_player.is_some() { "minecraft:entity.villager.trade" } else { "minecraft:entity.villager.ambient" }.into())
    }
    fn remove_when_far_away(&self, _e: &EntityBase, _d: f64) -> bool {
        false
    }
    fn wants_to_pick_up(&self, _e: &EntityBase, _ctx: &Ctx, stack: &ItemStack) -> bool {
        let res = crate::item::resources::get();
        let requested = data::requested_items(self.data.profession).iter().any(|n| stack.is(n));
        (res.item_in_tag("minecraft:villager_picks_up", stack.item) || villager_food(stack).is_some() || requested)
            && self.can_add_item(stack)
    }
    fn pick_up_item(&mut self, e: &mut EntityBase, ctx: &mut Ctx, item: crate::entity::Handle) {
        // vanilla InventoryCarrier.pickUpItem
        let Some(stack) = crate::entity::mobs::pickup::item_stack_of(ctx, item) else { return };
        if !self.wants_to_pick_up(e, ctx, &stack) || !self.can_add_item(&stack) {
            return;
        }
        let count = stack.count;
        let rem = self.add_item(stack);
        let taken = count - rem.count;
        crate::entity::mobs::pickup::take(ctx, item, e.id, taken);
        crate::entity::mobs::pickup::shrink_item_entity(ctx, item, taken);
    }
    fn path_memory_serial(&self) -> Option<u32> {
        match self.brain.mem.get(Mem::Path) {
            Some(MemVal::Path(s)) => Some(*s),
            _ => None,
        }
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(slots::BABY, DataValue::Bool(false));
        d.define(slots::AGE_LOCKED, DataValue::Bool(false));
        d.define(slots::UNHAPPY_COUNTER, DataValue::Int(0));
        d.define(slots::VILLAGER_DATA, DataValue::Raw(data::SERIALIZER_VILLAGER_DATA, VillagerData::default().network()));
        d.define(slots::DATA_FINALIZED, DataValue::Bool(false));
    }
    fn type_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn set_baby_flag(&mut self, e: &mut EntityBase, baby: bool) {
        self.set_age(e, None, if baby { BABY_START_AGE } else { 0 });
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("Brain".into(), Tag::Compound(self.brain.mem.save()));
        out.insert("Age".into(), Tag::Int(self.age));
        out.insert("ForcedAge".into(), Tag::Int(self.forced_age));
        out.insert("AgeLocked".into(), Tag::Byte(e.data.bool(slots::AGE_LOCKED) as i8));
        match &self.offers {
            Some(o) => {
                out.insert("Offers".into(), Tag::Compound(o.to_nbt()));
            }
            None => {
                out.shift_remove("Offers");
            }
        }
        let inv: Vec<Compound> = self.inventory.iter().filter(|s| !s.is_empty()).filter_map(|s| s.to_nbt()).collect();
        out.insert("Inventory".into(), Tag::List(if inv.is_empty() { List::Empty } else { List::Compound(inv) }));
        out.insert("VillagerData".into(), Tag::Compound(self.data.to_nbt()));
        out.insert("VillagerDataFinalized".into(), Tag::Byte(Self::data_finalized(e) as i8));
        out.insert("FoodLevel".into(), Tag::Byte(self.food_level as i8));
        out.insert("Gossips".into(), self.gossips.to_nbt());
        out.insert("Xp".into(), Tag::Int(self.villager_xp));
        out.insert("LastRestock".into(), Tag::Long(self.last_restock_game_time));
        out.insert("LastGossipDecay".into(), Tag::Long(self.last_gossip_decay_time));
        out.insert("RestocksToday".into(), Tag::Int(self.number_of_restocks_today));
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        let age = c.get("Age").and_then(|v| v.as_i32()).unwrap_or(0);
        self.set_age(e, None, age);
        self.forced_age = c.get("ForcedAge").and_then(|v| v.as_i32()).unwrap_or(0);
        e.data.set(slots::AGE_LOCKED, DataValue::Bool(c.get("AgeLocked").and_then(|v| v.as_bool()).unwrap_or(false)));
        self.offers = c.get("Offers").and_then(|t| t.as_compound()).map(MerchantOffers::from_nbt);
        self.inventory = Default::default();
        if let Some(Tag::List(l)) = c.get("Inventory") {
            let mut i = 0;
            for t in l.iter() {
                if i >= 8 {
                    break;
                }
                if let Some(s) = t.as_compound().and_then(ItemStack::from_nbt)
                    && !s.is_empty()
                {
                    self.inventory[i] = s;
                    i += 1;
                }
            }
        }
        let vd = c.get("VillagerData").and_then(|t| t.as_compound()).map(VillagerData::from_nbt);
        if c.get("VillagerDataFinalized").and_then(|v| v.as_bool()).unwrap_or(false) || vd.is_some() {
            self.set_data_finalized(e, true);
            let d = vd.unwrap_or_default();
            self.data = d;
            e.data.set(slots::VILLAGER_DATA, DataValue::Raw(data::SERIALIZER_VILLAGER_DATA, d.network()));
        }
        self.food_level = c.get("FoodLevel").and_then(|v| v.as_i32()).unwrap_or(0) as i8 as i32;
        self.gossips = c.get("Gossips").map(GossipContainer::from_nbt).unwrap_or_default();
        self.villager_xp = c.get("Xp").and_then(|v| v.as_i32()).unwrap_or(0);
        self.last_restock_game_time = c.get("LastRestock").and_then(|v| v.as_i64()).unwrap_or(0);
        self.last_gossip_decay_time = c.get("LastGossipDecay").and_then(|v| v.as_i64()).unwrap_or(0);
        self.number_of_restocks_today = c.get("RestocksToday").and_then(|v| v.as_i32()).unwrap_or(0);
        // vanilla: makeBrain(packed memories) then refreshBrain (serializable memories kept)
        self.brain = BrainState::new();
        self.brain_built = false;
        self.ensure_brain(e);
        if let Some(Tag::Compound(b)) = c.get("Brain") {
            self.brain.mem.load(b);
        }
        self.after_brain_made(e, None);
    }
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
        let held = if main_hand {
            ctx.players[player].held_item().clone()
        } else {
            ctx.players[player].inventory[crate::game::player::OFFHAND_SLOT].clone()
        };
        if !held.is("minecraft:villager_spawn_egg")
            && e.is_alive_living()
            && self.trading_player.is_none()
            && !crate::entity::living::sleep::is_sleeping(e)
        {
            if self.is_baby_v() {
                self.set_unhappy(e, ctx);
                return InteractionResult::Success;
            }
            let no_offers = self.offers(e, ctx).0.is_empty();
            if main_hand {
                if no_offers {
                    self.set_unhappy(e, ctx);
                }
                crate::advancement::stats::award_custom(ctx, player, "minecraft:talked_to_villager", 1);
            }
            if no_offers {
                return InteractionResult::Consume;
            }
            // startTrading: special prices, trading player, the merchant screen
            let pid = ctx.players[player].entity_id;
            self.update_special_prices(e, ctx, pid);
            self.set_trading_player(e, ctx, Some(pid));
            open_trading_screen(self, e, ctx, player);
            return InteractionResult::Success;
        }
        InteractionResult::Pass
    }
    fn finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _d: &DifficultyInstance, reason: SpawnReason, group: &mut GroupData) {
        if reason == SpawnReason::Breeding {
            let d = VillagerData { profession: data::NONE, ..self.data };
            self.set_villager_data(e, d);
        }
        self.finalize_villager_type(e, ctx);
        // AbstractVillager: AgeableMobGroupData(false) when absent; AgeableMob: no baby roll
        let g = group.ageable.get_or_insert((0, false, 0.05));
        if g.1 && g.0 > 0 && ctx.level.random.next_float() <= g.2 {
            self.set_age(e, Some(ctx), BABY_START_AGE);
        }
        g.0 += 1;
        crate::entity::mobs::base_finalize(self, e, ctx);
    }
}

impl Villager {
    /// vanilla setUnhappy: counter 40 + VILLAGER_NO
    fn set_unhappy(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        e.data.set(slots::UNHAPPY_COUNTER, DataValue::Int(40));
        self.make_sound(e, ctx, "minecraft:entity.villager.no");
    }
}

crate::impl_mob_logic!(Villager);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_add_and_food() {
        let mut v = Villager::new();
        let bread = ItemStack::of("minecraft:bread", 10).unwrap();
        assert!(v.add_item(bread).is_empty());
        assert_eq!(villager_food(&v.inventory[0]), Some(4));
        assert!(v.has_excess_food(), "40 food points");
        v.food_level = 0;
        v.eat_and_digest_food();
        // eats 3 bread (12 points) then digests 12
        assert_eq!(v.count_item("minecraft:bread"), 7);
        assert_eq!(v.food_level, 0);
    }
}
