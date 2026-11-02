//! vanilla `VillagerGoalPackages` and the villager-only behaviours / sensor:
//! `VillagerPanicTrigger`, `PoiCompetitorScan`, `LookAndFollowTradingPlayerSink`,
//! `GoToPotentialJobSite`, `YieldJobSite`, `AssignProfessionFromJobSite`, `ResetProfession`,
//! `WorkAtPoi` / `WorkAtComposter`, `HarvestFarmland`, `UseBonemeal`, `ShowTradesToPlayer`,
//! `GiveGiftToHero`, `SetWalkTargetFromBlockMemory`, `PlayTagWithOtherKids`, `SocializeAtBell`,
//! `TradeWithVillager`, `VillagerMakeLove`, `VillagerCalmDown`, `CelebrateVillagersSurvivedRaid`,
//! `SecondaryPoiSensor`.
//!
//! OWNERSHIP: agent A2.

use mc_protocol::types::{BlockPos, Vec3};

use super::Villager;
use super::data;
use crate::block::StateExt;
use crate::entity::EntityBase;
use crate::entity::ai::MobLike;
use crate::entity::ai::brain::behavior::{self, Behavior, DoNothing, Gate, OneShot, Order, Running, Task, Timed};
use crate::entity::ai::brain::behaviors as b;
use crate::entity::ai::brain::memory::{self, Cond, GlobalPos, Mem, MemVal, Tracker, WalkTarget};
use crate::entity::ai::brain::sensors::{self, Sensor};
use crate::entity::ai::brain::{Activity, ActivitySpec, BrainMob, absent, present, registered};
use crate::entity::ai::sensing;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::poi;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

type B = Box<dyn Behavior<Villager>>;

fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

// ---- packages -------------------------------------------------------------------------------------

/// vanilla getCorePackage(profession, 0.5)
pub fn core(profession: u8, speed: f32) -> Vec<(i32, B)> {
    let held = data::held_job_site(profession);
    vec![
        (0, b::Swim::new(0.8)),
        (0, b::interact_with_door()),
        (0, b::LookAtTargetSink::new(45, 90)),
        (0, Timed::new::<Villager>(PanicTrigger)),
        (0, b::wake_up()),
        (0, b::react_to_bell()),
        (0, b::set_raid_status()),
        (0, b::validate_nearby_poi(move |_v: &Villager, t| Some(t) == held, Mem::JobSite)),
        (0, b::validate_nearby_poi(move |_v: &Villager, t| acquirable(profession, t), Mem::PotentialJobSite)),
        (1, b::MoveToTargetSink::new()),
        (2, poi_competitor_scan()),
        (3, Timed::new::<Villager>(LookAndFollowTradingPlayer { speed })),
        (5, b::go_to_wanted_item(speed, false, 4)),
        (
            6,
            b::acquire_poi(
                move |ctx: &mut Ctx, _v: &Villager, t| acquires(ctx, profession, t),
                Mem::JobSite,
                Mem::PotentialJobSite,
                true,
                None,
                |_c, _p| true,
            ),
        ),
        (7, Timed::new::<Villager>(GoToPotentialJobSite { speed })),
        (8, yield_job_site(speed)),
        (10, b::acquire_poi(|_c: &mut Ctx, _v: &Villager, t| t == poi::types::HOME, Mem::Home, Mem::Home, false, Some(14), validate_bed)),
        (
            10,
            b::acquire_poi(
                |_c: &mut Ctx, _v: &Villager, t| t == poi::types::MEETING,
                Mem::MeetingPoint,
                Mem::MeetingPoint,
                true,
                Some(14),
                |_c, _p| true,
            ),
        ),
        (10, assign_profession_from_job_site()),
        (10, reset_profession()),
    ]
}

/// `acquirableJobSite` of a profession, with the data-pack `#acquirable_job_site` tag for NONE
fn acquires(ctx: &mut Ctx, profession: u8, t: u8) -> bool {
    let tag = poi::is_acquirable_job(ctx, t);
    data::acquires_job_site(profession, t, tag)
}
/// ValidateNearbyPoi(acquirableJobSite, POTENTIAL_JOB_SITE) without a Ctx: vanilla tag values
fn acquirable(profession: u8, t: u8) -> bool {
    data::acquires_job_site(profession, t, t < 13)
}

/// vanilla validateBedPoi: `#villagers_can_sleep_on_bed` and not occupied
fn validate_bed(ctx: &Ctx, p: BlockPos) -> bool {
    let s = ctx.block_state(p);
    crate::block::tags::state_has(s, "minecraft:villagers_can_sleep_on_bed") && !s.bool_prop("occupied")
}

/// vanilla getWorkPackage(profession, 0.5)
pub fn work(profession: u8, speed: f32) -> Vec<(i32, B)> {
    let farmer = profession == data::FARMER;
    let work: B = Timed::new::<Villager>(WorkAtPoi { last_check: 0, composter: farmer });
    vec![
        minimal_look(),
        (
            5,
            Gate::run_one(
                &[],
                vec![
                    (work, 7),
                    (b::stroll_around_poi(Mem::JobSite, 0.4, 4), 2),
                    (b::stroll_to_poi(Mem::JobSite, 0.4, 1, 10), 5),
                    (b::stroll_to_poi_list(Mem::SecondaryJobSite, speed, 1, 6, Mem::JobSite), 5),
                    (Timed::new::<Villager>(HarvestFarmland::default()), if farmer { 2 } else { 5 }),
                    (Timed::new::<Villager>(UseBonemeal::default()), if farmer { 4 } else { 7 }),
                ],
            ),
        ),
        (10, Timed::new::<Villager>(ShowTradesToPlayer::new(400, 1600))),
        (10, b::set_look_and_interact("minecraft:player", 4)),
        (2, set_walk_target_from_block_memory(Mem::JobSite, speed, 9, 100, 1200)),
        (3, Timed::new::<Villager>(GiveGiftToHero::new(100))),
        (99, b::update_activity_from_schedule()),
    ]
}

/// vanilla getPlayPackage(0.5)
pub fn play(speed: f32) -> Vec<(i32, B)> {
    vec![
        (0, b::MoveToTargetSink::with_timeout(80, 120)),
        full_look(),
        (5, play_tag_with_other_kids()),
        (
            5,
            Gate::run_one(
                &[absent(Mem::VisibleVillagerBabies)],
                vec![
                    (
                        b::interact_with(
                            "minecraft:villager",
                            8,
                            |_v: &Villager, _e, _c| true,
                            |_c, _t| true,
                            Mem::InteractionTarget,
                            speed,
                            2,
                        ),
                        2,
                    ),
                    (
                        b::interact_with("minecraft:cat", 8, |_v: &Villager, _e, _c| true, |_c, _t| true, Mem::InteractionTarget, speed, 2),
                        1,
                    ),
                    (b::village_bound_random_stroll(speed, 10, 7), 1),
                    (b::set_walk_target_from_look_target(speed, 2), 1),
                    (b::JumpOnBed::new(speed), 2),
                    (DoNothing::new(20, 40), 2),
                ],
            ),
        ),
        (99, b::update_activity_from_schedule()),
    ]
}

/// vanilla getRestPackage(0.5)
pub fn rest(speed: f32) -> Vec<(i32, B)> {
    vec![
        (2, set_walk_target_from_block_memory(Mem::Home, speed, 1, 150, 1200)),
        (3, b::validate_nearby_poi(|_v: &Villager, t| t == poi::types::HOME, Mem::Home)),
        (3, b::SleepInBed::new()),
        (
            5,
            Gate::run_one(
                &[absent(Mem::Home)],
                vec![
                    (b::set_closest_home_as_walk_target(speed), 1),
                    (b::inside_brownian_walk(speed), 4),
                    (b::go_to_closest_village(speed, 4), 2),
                    (DoNothing::new(20, 40), 2),
                ],
            ),
        ),
        minimal_look(),
        (99, b::update_activity_from_schedule()),
    ]
}

/// vanilla getMeetPackage(0.5)
pub fn meet(speed: f32) -> Vec<(i32, B)> {
    vec![
        (
            2,
            behavior::trigger_gate(
                Order::Shuffled,
                Running::RunOne,
                vec![(b::stroll_around_poi(Mem::MeetingPoint, 0.4, 40), 2), (socialize_at_bell(), 2)],
            ),
        ),
        (10, Timed::new::<Villager>(ShowTradesToPlayer::new(400, 1600))),
        (10, b::set_look_and_interact("minecraft:player", 4)),
        (2, set_walk_target_from_block_memory(Mem::MeetingPoint, speed, 6, 100, 200)),
        (3, Timed::new::<Villager>(GiveGiftToHero::new(100))),
        (3, b::validate_nearby_poi(|_v: &Villager, t| t == poi::types::MEETING, Mem::MeetingPoint)),
        (
            3,
            Gate::new(
                "GateBehavior",
                &[],
                &[Mem::InteractionTarget],
                Order::Ordered,
                Running::RunOne,
                vec![(Timed::new::<Villager>(TradeWithVillager::default()), 1)],
            ),
        ),
        full_look(),
        (99, b::update_activity_from_schedule()),
    ]
}

/// vanilla getIdlePackage(0.5)
pub fn idle(speed: f32) -> Vec<(i32, B)> {
    vec![
        (
            2,
            Gate::run_one(
                &[],
                vec![
                    (
                        b::interact_with(
                            "minecraft:villager",
                            8,
                            |_v: &Villager, _e, _c| true,
                            |_c, _t| true,
                            Mem::InteractionTarget,
                            speed,
                            2,
                        ),
                        2,
                    ),
                    (
                        b::interact_with(
                            "minecraft:villager",
                            8,
                            |v: &Villager, e: &EntityBase, _c| v.can_breed(e),
                            |c, t| super::can_breed_target(c, t.id),
                            Mem::BreedTarget,
                            speed,
                            2,
                        ),
                        1,
                    ),
                    (
                        b::interact_with("minecraft:cat", 8, |_v: &Villager, _e, _c| true, |_c, _t| true, Mem::InteractionTarget, speed, 2),
                        1,
                    ),
                    (b::village_bound_random_stroll(speed, 10, 7), 1),
                    (b::set_walk_target_from_look_target(speed, 2), 1),
                    (b::JumpOnBed::new(speed), 1),
                    (DoNothing::new(30, 60), 1),
                ],
            ),
        ),
        (3, Timed::new::<Villager>(GiveGiftToHero::new(100))),
        (3, b::set_look_and_interact("minecraft:player", 4)),
        (3, Timed::new::<Villager>(ShowTradesToPlayer::new(400, 1600))),
        (
            3,
            Gate::new(
                "GateBehavior",
                &[],
                &[Mem::InteractionTarget],
                Order::Ordered,
                Running::RunOne,
                vec![(Timed::new::<Villager>(TradeWithVillager::default()), 1)],
            ),
        ),
        (
            3,
            Gate::new(
                "GateBehavior",
                &[],
                &[Mem::BreedTarget],
                Order::Ordered,
                Running::RunOne,
                vec![(Timed::new::<Villager>(MakeLove { birth: 0 }), 1)],
            ),
        ),
        full_look(),
        (99, b::update_activity_from_schedule()),
    ]
}

/// vanilla getPanicPackage(0.5)
pub fn panic(speed: f32) -> Vec<(i32, B)> {
    let run = speed * 1.5;
    vec![
        (0, calm_down()),
        (1, b::walk_away_from_entity(Mem::NearestHostile, run, 6, false)),
        (1, b::walk_away_from_entity(Mem::HurtByEntity, run, 6, false)),
        (3, b::village_bound_random_stroll(run, 2, 2)),
        minimal_look(),
    ]
}

/// vanilla getPreRaidPackage(0.5)
pub fn pre_raid(speed: f32) -> Vec<(i32, B)> {
    vec![
        (0, b::ring_bell()),
        (
            0,
            behavior::trigger_gate(
                Order::Shuffled,
                Running::RunOne,
                vec![
                    (set_walk_target_from_block_memory_trigger(Mem::MeetingPoint, speed * 1.5, 2, 150, 200), 6),
                    (village_bound_trigger(speed * 1.5), 2),
                ],
            ),
        ),
        minimal_look(),
        (99, b::reset_raid_status()),
    ]
}

/// vanilla getRaidPackage(0.5) (no raids exist: the raid predicates are always false)
pub fn raid(speed: f32) -> Vec<(i32, B)> {
    vec![
        (
            0,
            behavior::sequence_if(
                "RaidVictoryStroll",
                |_v: &mut Villager, _e, _c| false,
                Box::new(TriggerList(vec![(b::move_to_sky_seeing_spot(speed), 5), (village_bound_trigger(speed * 1.1), 2)])),
            ),
        ),
        (0, Timed::new::<Villager>(CelebrateSurvivedRaid)),
        (2, behavior::sequence_if("RaidHide", |_v: &mut Villager, _e, _c| false, b::locate_hiding_place(24, speed * 1.4, 1))),
        minimal_look(),
        (99, b::reset_raid_status()),
    ]
}

/// vanilla getHidePackage(0.5)
pub fn hide(speed: f32) -> Vec<(i32, B)> {
    vec![(0, b::set_hidden_state(15, 3)), (1, b::locate_hiding_place(32, speed * 1.25, 2)), minimal_look()]
}

/// vanilla getFullLookBehavior()
fn full_look() -> (i32, B) {
    (
        5,
        Gate::run_one(
            &[],
            vec![
                (b::look_at_type("minecraft:cat", 8.0), 8),
                (b::look_at_type("minecraft:villager", 8.0), 2),
                (b::look_at_type("minecraft:player", 8.0), 2),
                (b::look_at_category("creature", 8.0), 1),
                (b::look_at_category("water_creature", 8.0), 1),
                (b::look_at_category("axolotls", 8.0), 1),
                (b::look_at_category("underground_water_creature", 8.0), 1),
                (b::look_at_category("water_ambient", 8.0), 1),
                (b::look_at_category("monster", 8.0), 1),
                (DoNothing::new(30, 60), 2),
            ],
        ),
    )
}

/// vanilla getMinimalLookBehavior()
fn minimal_look() -> (i32, B) {
    (
        5,
        Gate::run_one(
            &[],
            vec![
                (b::look_at_type("minecraft:villager", 8.0), 2),
                (b::look_at_type("minecraft:player", 8.0), 2),
                (DoNothing::new(30, 60), 8),
            ],
        ),
    )
}

/// TriggerGate.triggerOneShuffled used as a Trigger (raid package sequence second element)
struct TriggerList(Vec<(Box<OneShot<Villager>>, i32)>);

impl behavior::Trigger<Villager> for TriggerList {
    fn trigger(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) -> bool {
        // vanilla triggerOneShuffled: shuffled, first success wins, always true
        let mut list: behavior::ShufflingList<usize> = behavior::ShufflingList::new();
        for (i, (_, w)) in self.0.iter().enumerate() {
            list.add(i, *w);
        }
        list.shuffle();
        for (i, _, _) in list.entries.iter() {
            if behavior::Trigger::trigger(&mut *self.0[*i].0, m, e, ctx, t) {
                break;
            }
        }
        true
    }
    fn trigger_required(&self, _out: &mut Vec<Mem>) {}
}

fn village_bound_trigger(speed: f32) -> Box<OneShot<Villager>> {
    OneShot::new("VillageBoundRandomStroll", &[absent(Mem::WalkTarget)], move |m: &mut Villager, e, ctx, t| {
        let mut inner = b::village_bound_random_stroll::<Villager>(speed, 10, 7);
        inner.try_start(m, e, ctx, t)
    })
}

fn set_walk_target_from_block_memory_trigger(mem: Mem, speed: f32, close: i32, too_far: i32, too_long: i32) -> Box<OneShot<Villager>> {
    let mut inner = set_walk_target_from_block_memory_impl(mem, speed, close, too_far, too_long);
    let conds = [registered(Mem::CantReachWalkTargetSince), absent(Mem::WalkTarget), present(mem)];
    OneShot::new("SetWalkTargetFromBlockMemory", &conds, move |m: &mut Villager, e, ctx, t| inner(m, e, ctx, t))
}

// ---- villager behaviours --------------------------------------------------------------------------

/// vanilla `VillagerPanicTrigger`
struct PanicTrigger;

fn is_hurt(m: &Villager) -> bool {
    m.brain_ref().mem.has(Mem::HurtBy)
}
fn has_hostile(m: &Villager) -> bool {
    m.brain_ref().mem.has(Mem::NearestHostile)
}

impl Task<Villager> for PanicTrigger {
    fn name(&self) -> &'static str {
        "VillagerPanicTrigger"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        Vec::new()
    }
    fn can_still_use(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) -> bool {
        is_hurt(m) || has_hostile(m)
    }
    fn start(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        if is_hurt(m) || has_hostile(m) {
            let st = m.brain();
            if !st.is_active(Activity::Panic) {
                for x in [Mem::Path, Mem::WalkTarget, Mem::LookTarget, Mem::BreedTarget, Mem::InteractionTarget] {
                    st.mem.erase(x);
                }
            }
            st.set_active_activity_if_possible(Activity::Panic);
        }
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        if t % 100 == 0 {
            m.spawn_golem_if_needed(e, ctx, t, 3);
        }
    }
}

/// vanilla `PoiCompetitorScan`
fn poi_competitor_scan() -> B {
    OneShot::new("PoiCompetitorScan", &[present(Mem::JobSite), present(Mem::NearestLivingEntities)], |m: &mut Villager, e, ctx, _t| {
        let Some(job) = m.brain_ref().mem.global_pos(Mem::JobSite).cloned() else { return true };
        let Some(ty) = poi::get_type(ctx, job.pos) else { return true };
        let villager = crate::entity::types::kind("minecraft:villager");
        let others: Vec<i32> = m.brain_ref().mem.entities(Mem::NearestLivingEntities).to_vec();
        // vanilla reduce(body, selectWinner) over competitors: the loser's JOB_SITE is erased
        let mut winner: (i32, i32) = (e.id, m.villager_xp);
        for id in others {
            let Some(t) = sensing::info(ctx, id) else { continue };
            if t.kind != villager || !t.alive {
                continue;
            }
            let competes = crate::entity::ai::brain::read_other::<Villager, _>(ctx, id, |v, _| {
                v.brain_ref().mem.global_pos(Mem::JobSite) == Some(&job) && data::holds_job_site(v.data.profession, ty)
            })
            .unwrap_or(false);
            if !competes {
                continue;
            }
            let other_xp = crate::entity::ai::brain::read_other::<Villager, _>(ctx, id, |v, _| v.villager_xp).unwrap_or(0);
            // selectWinner(first, second): first wins only with strictly more xp
            let (w, l) = if winner.1 > other_xp { (winner, (id, other_xp)) } else { ((id, other_xp), winner) };
            if l.0 == e.id {
                m.brain().mem.erase(Mem::JobSite);
            } else {
                crate::entity::ai::brain::with_other::<Villager, _>(ctx, l.0, |v, _| v.brain().mem.erase(Mem::JobSite));
            }
            winner = w;
        }
        true
    })
}

/// vanilla `LookAndFollowTradingPlayerSink`
struct LookAndFollowTradingPlayer {
    speed: f32,
}

impl LookAndFollowTradingPlayer {
    fn ok(m: &Villager, e: &EntityBase, ctx: &Ctx) -> bool {
        let Some(p) = m.trading_player.and_then(|id| sensing::info(ctx, id)) else { return false };
        e.is_alive_living() && !e.in_water() && !e.living.as_deref().is_some_and(|l| l.hurt_time > 0) && dist_sqr(e.pos, p.pos) <= 16.0
    }
    fn follow(&self, m: &mut Villager) {
        let Some(id) = m.trading_player else { return };
        let st = m.brain();
        st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget { target: Tracker::entity(id, false), speed: self.speed, close_enough: 2 }));
        st.mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(id, true)));
    }
}

impl Task<Villager> for LookAndFollowTradingPlayer {
    fn name(&self) -> &'static str {
        "LookAndFollowTradingPlayerSink"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![registered(Mem::WalkTarget), registered(Mem::LookTarget)]
    }
    fn duration(&self) -> (i32, i32) {
        (i32::MAX, i32::MAX)
    }
    fn never_times_out(&self) -> bool {
        true
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        Self::ok(m, e, ctx)
    }
    fn can_still_use(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, _t: i64) -> bool {
        Self::ok(m, e, ctx)
    }
    fn start(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        self.follow(m);
    }
    fn stop(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        m.brain().mem.erase(Mem::WalkTarget);
        m.brain().mem.erase(Mem::LookTarget);
    }
    fn tick(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        self.follow(m);
    }
}

/// vanilla `GoToPotentialJobSite(speed)` (timeout 1200)
struct GoToPotentialJobSite {
    speed: f32,
}

impl Task<Villager> for GoToPotentialJobSite {
    fn name(&self) -> &'static str {
        "GoToPotentialJobSite"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::PotentialJobSite)]
    }
    fn duration(&self) -> (i32, i32) {
        (1200, 1200)
    }
    fn check_extra(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        m.brain_ref().active_non_core_activity().is_none_or(|a| matches!(a, Activity::Idle | Activity::Work | Activity::Play))
    }
    fn can_still_use(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) -> bool {
        m.brain_ref().mem.has(Mem::PotentialJobSite)
    }
    fn tick(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        if let Some(g) = m.brain_ref().mem.global_pos(Mem::PotentialJobSite).cloned() {
            b::set_walk_and_look(m, Tracker::block(g.pos), self.speed, 1);
        }
    }
    fn stop(&mut self, m: &mut Villager, _e: &mut EntityBase, ctx: &mut Ctx, _t: i64) {
        if let Some(g) = m.brain_ref().mem.global_pos(Mem::PotentialJobSite).cloned()
            && g.dimension == ctx.level.dim.name
            && poi::exists(ctx, g.pos, |_| true)
        {
            poi::release(ctx, g.pos);
        }
        m.brain().mem.erase(Mem::PotentialJobSite);
    }
}

/// vanilla `YieldJobSite.create(speed)`
fn yield_job_site(speed: f32) -> B {
    OneShot::new(
        "YieldJobSite",
        &[
            present(Mem::PotentialJobSite),
            absent(Mem::JobSite),
            present(Mem::NearestLivingEntities),
            registered(Mem::WalkTarget),
            registered(Mem::LookTarget),
        ],
        move |m: &mut Villager, e, ctx, _t| {
            if m.is_baby(e) || m.data.profession != data::NONE {
                return false;
            }
            let Some(pos) = m.brain_ref().mem.global_pos(Mem::PotentialJobSite).map(|g| g.pos) else { return true };
            let Some(ty) = poi::get_type(ctx, pos) else { return true };
            let villager = crate::entity::types::kind("minecraft:villager");
            let list = m.brain_ref().mem.entities(Mem::NearestLivingEntities).to_vec();
            for id in list {
                let Some(t) = sensing::info(ctx, id) else { continue };
                if t.kind != villager || !t.alive || id == e.id {
                    continue;
                }
                if !nearby_wants_job_site(ctx, id, ty, pos) {
                    continue;
                }
                let st = m.brain();
                st.mem.erase(Mem::WalkTarget);
                st.mem.erase(Mem::LookTarget);
                st.mem.erase(Mem::PotentialJobSite);
                let dim = ctx.level.dim.name.clone();
                crate::entity::ai::brain::with_other::<Villager, _>(ctx, id, |v, _| {
                    if !v.brain_ref().mem.has(Mem::JobSite) {
                        b::set_walk_and_look(v, Tracker::block(pos), speed, 1);
                        v.brain().mem.set(Mem::PotentialJobSite, MemVal::GlobalPos(GlobalPos::new(&dim, pos)));
                    }
                });
                break;
            }
            true
        },
    )
}

/// vanilla `YieldJobSite.nearbyWantsJobsite`
fn nearby_wants_job_site(ctx: &mut Ctx, id: i32, ty: u8, pos: BlockPos) -> bool {
    let Some((has_potential, job, profession)) = crate::entity::ai::brain::read_other::<Villager, _>(ctx, id, |v, _| {
        (v.brain_ref().mem.has(Mem::PotentialJobSite), v.brain_ref().mem.global_pos(Mem::JobSite).cloned(), v.data.profession)
    }) else {
        return false;
    };
    if has_potential || !data::holds_job_site(profession, ty) {
        return false;
    }
    match job {
        Some(g) => g.pos == pos,
        None => {
            // canReachPos: the other villager's navigation path to the POI
            let Some(h) = ctx.level.entities.handle_of_id(id) else { return false };
            let Some(mut ent) = ctx.level.entities.take(h) else { return false };
            let ok = match ent.logic.as_any_mut().downcast_mut::<Villager>() {
                Some(v) => b::create_path(v, &ent.base, ctx, pos, poi::valid_range(ty)).is_some_and(|p| p.can_reach()),
                None => false,
            };
            ctx.level.entities.put_back(h, ent);
            ok
        }
    }
}

/// vanilla `AssignProfessionFromJobSite.create()`
fn assign_profession_from_job_site() -> B {
    OneShot::new(
        "AssignProfessionFromJobSite",
        &[present(Mem::PotentialJobSite), registered(Mem::JobSite)],
        |m: &mut Villager, e, ctx, _t| {
            let Some(g) = m.brain_ref().mem.global_pos(Mem::PotentialJobSite).cloned() else { return false };
            if !memory::closer_to_center_than(g.pos, e.pos, 2.0) {
                return false;
            }
            m.brain().mem.erase(Mem::PotentialJobSite);
            m.brain().mem.set(Mem::JobSite, MemVal::GlobalPos(g.clone()));
            crate::combat::packets::broadcast_entity_event(e, 14);
            if m.data.profession != data::NONE {
                return true;
            }
            if g.dimension == ctx.level.dim.name
                && let Some(ty) = poi::get_type(ctx, g.pos)
                && let Some(p) = data::profession_for_job_site(ty)
            {
                let d = data::VillagerData { profession: p, ..m.data };
                m.set_villager_data(e, d);
                m.brain().refresh_requested = true;
            }
            true
        },
    )
}

/// vanilla `ResetProfession.create()`
fn reset_profession() -> B {
    OneShot::new("ResetProfession", &[absent(Mem::JobSite)], |m: &mut Villager, e, _ctx, _t| {
        let p = m.data.profession;
        let can_be_fired = p != data::NONE && p != data::NITWIT;
        if can_be_fired && m.villager_xp == 0 && m.data.level <= 1 {
            let d = data::VillagerData { profession: data::NONE, ..m.data };
            m.set_villager_data(e, d);
            m.brain().refresh_requested = true;
            return true;
        }
        false
    })
}

/// vanilla `WorkAtPoi` / `WorkAtComposter`
struct WorkAtPoi {
    last_check: i64,
    composter: bool,
}

impl Task<Villager> for WorkAtPoi {
    fn name(&self) -> &'static str {
        if self.composter { "WorkAtComposter" } else { "WorkAtPoi" }
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::JobSite), registered(Mem::LookTarget)]
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if ctx.game_time() - self.last_check < 300 || ctx.level.random.next_int_bound(2) != 0 {
            return false;
        }
        self.last_check = ctx.game_time();
        let Some(g) = m.brain_ref().mem.global_pos(Mem::JobSite) else { return false };
        g.dimension == ctx.level.dim.name && memory::closer_to_center_than(g.pos, e.pos, 1.73)
    }
    fn start(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        m.brain().mem.set(Mem::LastWorkedAtPoi, MemVal::Long(t));
        if let Some(g) = m.brain_ref().mem.global_pos(Mem::JobSite).cloned() {
            m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::block(g.pos)));
        }
        m.play_work_sound(e, ctx);
        if self.composter {
            use_composter(m, e, ctx);
        }
        if m.should_restock(e, ctx) {
            m.restock(e, ctx);
        }
    }
    fn can_still_use(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, _t: i64) -> bool {
        let Some(g) = m.brain_ref().mem.global_pos(Mem::JobSite) else { return false };
        g.dimension == ctx.level.dim.name && memory::closer_to_center_than(g.pos, e.pos, 1.73)
    }
}

/// vanilla WorkAtComposter.useWorkstation: bread from wheat, then compost seeds
fn use_composter(m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) {
    let Some(g) = m.brain_ref().mem.global_pos(Mem::JobSite).cloned() else { return };
    let state = ctx.block_state(g.pos);
    if state.block().name() != "minecraft:composter" {
        return;
    }
    make_bread(m, e, ctx);
    compost_items(m, ctx, g.pos, state);
}

fn make_bread(m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) {
    if m.count_item("minecraft:bread") > 36 {
        return;
    }
    let wheat = m.count_item("minecraft:wheat");
    let n = (wheat / 3).min(3);
    if n == 0 {
        return;
    }
    m.remove_item_type("minecraft:wheat", n * 3);
    let left = m.add_item(ItemStack::of("minecraft:bread", n).expect("bread"));
    if !left.is_empty() {
        crate::entity::living::hurt::spawn_at_location(ctx, e, left, 0.5);
    }
}

/// vanilla WorkAtComposter.compostItems: needs `ComposterBlock.insertItem` / `extractProduce`
/// (26.3: the item's `minecraft:compostable` layers provider) — not implemented for blocks yet.
fn compost_items(_m: &mut Villager, _ctx: &mut Ctx, _pos: BlockPos, _state: mc_data::BlockState) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::warn!("unimplemented: farmer villagers composting seeds (ComposterBlock.insertItem / compostable layers)"));
}

/// vanilla `CropBlock.isMaxAge`
fn crop_is_max_age(s: mc_data::BlockState) -> bool {
    let max = match s.block().name() {
        "minecraft:beetroots" => 3,
        "minecraft:torchflower_crop" => 2,
        _ => 7,
    };
    s.int_prop("age").is_some_and(|a| a >= max)
}
fn is_crop(s: mc_data::BlockState) -> bool {
    crate::block::registry::is_instance(s.block(), "CropBlock")
}
fn is_farmland(s: mc_data::BlockState) -> bool {
    crate::block::registry::is_instance(s.block(), "FarmlandBlock")
}

/// vanilla `HarvestFarmland`
#[derive(Default)]
struct HarvestFarmland {
    above: Option<BlockPos>,
    next_ok: i64,
    worked: i32,
    valid: Vec<BlockPos>,
}

impl HarvestFarmland {
    fn valid_pos(ctx: &Ctx, p: BlockPos) -> bool {
        let s = ctx.block_state(p);
        let below = ctx.block_state(BlockPos::new(p.x, p.y - 1, p.z));
        if is_crop(s) {
            // vanilla: a non-max crop is valid only on farmland (air never is a crop)
            crop_is_max_age(s) || is_farmland(below)
        } else {
            false
        }
    }
    fn pick(&mut self, ctx: &mut Ctx) -> Option<BlockPos> {
        if self.valid.is_empty() {
            return None;
        }
        Some(self.valid[ctx.level.random.next_int_bound(self.valid.len() as i32) as usize])
    }
}

impl Task<Villager> for HarvestFarmland {
    fn name(&self) -> &'static str {
        "HarvestFarmland"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![absent(Mem::LookTarget), absent(Mem::WalkTarget), present(Mem::SecondaryJobSite)]
    }
    fn duration(&self) -> (i32, i32) {
        (200, 200)
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !ctx.rule_bool("minecraft:mob_griefing") || m.data.profession != data::FARMER {
            return false;
        }
        self.valid.clear();
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    // vanilla mutPos.set(getX() + x, getY() + y, getZ() + z) (floored doubles)
                    let p = BlockPos::new(
                        crate::physics::floor(e.pos.x + x as f64),
                        crate::physics::floor(e.pos.y + y as f64),
                        crate::physics::floor(e.pos.z + z as f64),
                    );
                    if Self::valid_pos(ctx, p) {
                        self.valid.push(p);
                    }
                }
            }
        }
        self.above = self.pick(ctx);
        self.above.is_some()
    }
    fn start(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, t: i64) {
        if t > self.next_ok
            && let Some(p) = self.above
        {
            m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::block(p)));
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget { target: Tracker::block(p), speed: 0.5, close_enough: 1 }));
        }
    }
    fn stop(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, t: i64) {
        m.brain().mem.erase(Mem::LookTarget);
        m.brain().mem.erase(Mem::WalkTarget);
        self.worked = 0;
        self.next_ok = t + 40;
    }
    fn can_still_use(&mut self, _m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) -> bool {
        self.worked < 200
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        if let Some(p) = self.above
            && !memory::closer_to_center_than(p, e.pos, 1.0)
        {
            return;
        }
        if let Some(p) = self.above
            && t > self.next_ok
        {
            let s = ctx.block_state(p);
            let below = ctx.block_state(BlockPos::new(p.x, p.y - 1, p.z));
            if is_crop(s) && crop_is_max_age(s) {
                ctx.destroy_block(p, true, None, 512);
            }
            if s.is_air() && is_farmland(below) && m.has_farm_seeds() {
                for i in 0..m.inventory.len() {
                    let st = &m.inventory[i];
                    if st.is_empty() || !crate::item::resources::get().item_in_tag("minecraft:villager_plantable_seeds", st.item) {
                        continue;
                    }
                    let Some(place) = crate::block::place::item_block(st).map(|bl| bl.default_state()) else { continue };
                    ctx.set_block_and_update(p, place);
                    ctx.play_sound(
                        None,
                        Vec3::new(p.x as f64, p.y as f64, p.z as f64),
                        "minecraft:item.crop.plant",
                        crate::game::ctx::sound_source::BLOCKS,
                        1.0,
                        1.0,
                    );
                    m.inventory[i].shrink(1);
                    if m.inventory[i].count <= 0 {
                        m.inventory[i] = ItemStack::EMPTY;
                    }
                    break;
                }
            }
            if is_crop(s) && !crop_is_max_age(s) {
                self.valid.retain(|x| *x != p);
                self.above = self.pick(ctx);
                if let Some(np) = self.above {
                    self.next_ok = t + 20;
                    m.brain()
                        .mem
                        .set(Mem::WalkTarget, MemVal::Walk(WalkTarget { target: Tracker::block(np), speed: 0.5, close_enough: 1 }));
                    m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::block(np)));
                }
            }
        }
        self.worked += 1;
    }
}

/// vanilla `UseBonemeal`
#[derive(Default)]
struct UseBonemeal {
    next_cycle: i64,
    last_session: i32,
    worked: i32,
    crop: Option<BlockPos>,
}

impl UseBonemeal {
    fn valid(ctx: &Ctx, p: BlockPos) -> bool {
        let s = ctx.block_state(p);
        is_crop(s) && !crop_is_max_age(s)
    }
    fn pick(ctx: &mut Ctx, e: &EntityBase) -> Option<BlockPos> {
        let bp = e.block_position();
        let mut result = None;
        let mut count = 0;
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    let p = BlockPos::new(bp.x + x, bp.y + y, bp.z + z);
                    if Self::valid(ctx, p) {
                        count += 1;
                        if ctx.level.random.next_int_bound(count) == 0 {
                            result = Some(p);
                        }
                    }
                }
            }
        }
        result
    }
    fn target(&self, m: &mut Villager) {
        if let Some(p) = self.crop {
            m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::block(p)));
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget { target: Tracker::block(p), speed: 0.5, close_enough: 1 }));
        }
    }
}

impl Task<Villager> for UseBonemeal {
    fn name(&self) -> &'static str {
        "UseBonemeal"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![absent(Mem::LookTarget), absent(Mem::WalkTarget)]
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if e.tick_count % 10 != 0 {
            return false;
        }
        if (self.last_session != 0 && self.last_session + 160 > e.tick_count) || m.count_item("minecraft:bone_meal") <= 0 {
            return false;
        }
        self.crop = Self::pick(ctx, e);
        self.crop.is_some()
    }
    fn can_still_use(&mut self, _m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) -> bool {
        self.worked < 80 && self.crop.is_some()
    }
    fn start(&mut self, m: &mut Villager, e: &mut EntityBase, _ctx: &mut Ctx, t: i64) {
        self.target(m);
        e.liv().equipment[crate::combat::items::Slot::MainHand as usize] = ItemStack::of("minecraft:bone_meal", 1).expect("bone meal");
        self.next_cycle = t;
        self.worked = 0;
    }
    fn stop(&mut self, _m: &mut Villager, e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        e.liv().equipment[crate::combat::items::Slot::MainHand as usize] = ItemStack::EMPTY;
        self.last_session = e.tick_count;
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        let Some(p) = self.crop else { return };
        if t < self.next_cycle || !memory::closer_to_center_than(p, e.pos, 1.0) {
            return;
        }
        if let Some(i) = m.inventory.iter().position(|s| s.is("minecraft:bone_meal"))
            && crate::block::bonemeal::grow_crop(ctx, p, crate::block::bonemeal::Source::Mob)
        {
            m.inventory[i].shrink(1);
            if m.inventory[i].count <= 0 {
                m.inventory[i] = ItemStack::EMPTY;
            }
            ctx.level_event(None, 1505, p, 15);
            self.crop = Self::pick(ctx, e);
            self.target(m);
            self.next_cycle = t + 40;
        }
        self.worked += 1;
    }
}

/// vanilla `ShowTradesToPlayer(min, max)`
struct ShowTradesToPlayer {
    min: i32,
    max: i32,
    player_item: Option<ItemStack>,
    display: Vec<ItemStack>,
    cycle: i32,
    index: usize,
    look_time: i32,
}

impl ShowTradesToPlayer {
    fn new(min: i32, max: i32) -> ShowTradesToPlayer {
        ShowTradesToPlayer { min, max, player_item: None, display: Vec::new(), cycle: 0, index: 0, look_time: 0 }
    }
    fn ok(m: &Villager, e: &EntityBase, ctx: &Ctx) -> bool {
        let Some(id) = m.brain_ref().mem.entity(Mem::InteractionTarget) else { return false };
        let Some(t) = sensing::info(ctx, id) else { return false };
        t.is_player() && e.is_alive_living() && t.alive && !m.is_baby_v() && dist_sqr(e.pos, t.pos) <= 17.0
    }
    fn display(e: &mut EntityBase, s: ItemStack, m: &mut Villager) {
        e.liv().equipment[crate::combat::items::Slot::MainHand as usize] = s;
        m.mob.drop_chances[crate::combat::items::Slot::MainHand as usize] = 0.0;
    }
    fn clear(e: &mut EntityBase, m: &mut Villager) {
        e.liv().equipment[crate::combat::items::Slot::MainHand as usize] = ItemStack::EMPTY;
        m.mob.drop_chances[crate::combat::items::Slot::MainHand as usize] = 0.085;
    }
}

impl Task<Villager> for ShowTradesToPlayer {
    fn name(&self) -> &'static str {
        "ShowTradesToPlayer"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::InteractionTarget)]
    }
    fn duration(&self) -> (i32, i32) {
        (self.min, self.max)
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        Self::ok(m, e, ctx)
    }
    fn can_still_use(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, _t: i64) -> bool {
        Self::ok(m, e, ctx) && self.look_time > 0 && m.brain_ref().mem.has(Mem::InteractionTarget)
    }
    fn start(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        if let Some(id) = m.brain_ref().mem.entity(Mem::InteractionTarget) {
            m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(id, true)));
        }
        self.cycle = 0;
        self.index = 0;
        self.look_time = 40;
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, _t: i64) {
        let Some(id) = m.brain_ref().mem.entity(Mem::InteractionTarget) else { return };
        m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(id, true)));
        // findItemsToDisplay
        let held = sensing::info(ctx, id).and_then(|t| t.player).map(|i| ctx.players[i].held_item().clone()).unwrap_or(ItemStack::EMPTY);
        let changed = self.player_item.as_ref().is_none_or(|p| p.item != held.item);
        if changed {
            self.player_item = Some(held.clone());
            self.display.clear();
        }
        if changed && !held.is_empty() {
            let offers = m.offers(e, ctx).0.clone();
            for o in &offers {
                if !o.is_out_of_stock() && (o.base_cost_a.item == held.item || o.cost_b.as_ref().is_some_and(|c| c.item == held.item)) {
                    self.display.push(o.assemble());
                }
            }
            if !self.display.is_empty() {
                self.look_time = 900;
                let first = self.display[0].clone();
                Self::display(e, first, m);
            }
        }
        if !self.display.is_empty() {
            if self.display.len() >= 2 {
                self.cycle += 1;
                if self.cycle >= 40 {
                    self.index += 1;
                    self.cycle = 0;
                    if self.index > self.display.len() - 1 {
                        self.index = 0;
                    }
                    let s = self.display[self.index].clone();
                    Self::display(e, s, m);
                }
            }
        } else {
            Self::clear(e, m);
            self.look_time = self.look_time.min(40);
        }
        self.look_time -= 1;
    }
    fn stop(&mut self, m: &mut Villager, e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        m.brain().mem.erase(Mem::InteractionTarget);
        Self::clear(e, m);
        self.player_item = None;
    }
}

/// vanilla `GiveGiftToHero(timeout)`
struct GiveGiftToHero {
    timeout: i32,
    until_next: i32,
    given: bool,
    since_start: i64,
}

impl GiveGiftToHero {
    fn new(timeout: i32) -> GiveGiftToHero {
        GiveGiftToHero { timeout, until_next: 600, given: false, since_start: 0 }
    }
    fn hero(m: &Villager, ctx: &Ctx) -> Option<(i32, usize)> {
        let id = m.brain_ref().mem.entity(Mem::NearestVisiblePlayer)?;
        let i = ctx.players.iter().position(|p| p.entity_id == id)?;
        ctx.players[i].combat.living.effects.has(crate::entity::effects::id::HERO_OF_THE_VILLAGE).then_some((id, i))
    }
    fn gift_table(m: &Villager) -> &'static str {
        if m.is_baby_v() {
            return "minecraft:gameplay/hero_of_the_village/baby_gift";
        }
        match m.data.profession {
            1 => "minecraft:gameplay/hero_of_the_village/armorer_gift",
            2 => "minecraft:gameplay/hero_of_the_village/butcher_gift",
            3 => "minecraft:gameplay/hero_of_the_village/cartographer_gift",
            4 => "minecraft:gameplay/hero_of_the_village/cleric_gift",
            5 => "minecraft:gameplay/hero_of_the_village/farmer_gift",
            6 => "minecraft:gameplay/hero_of_the_village/fisherman_gift",
            7 => "minecraft:gameplay/hero_of_the_village/fletcher_gift",
            8 => "minecraft:gameplay/hero_of_the_village/leatherworker_gift",
            9 => "minecraft:gameplay/hero_of_the_village/librarian_gift",
            10 => "minecraft:gameplay/hero_of_the_village/mason_gift",
            12 => "minecraft:gameplay/hero_of_the_village/shepherd_gift",
            13 => "minecraft:gameplay/hero_of_the_village/toolsmith_gift",
            14 => "minecraft:gameplay/hero_of_the_village/weaponsmith_gift",
            _ => "minecraft:gameplay/hero_of_the_village/unemployed_gift",
        }
    }
}

impl Task<Villager> for GiveGiftToHero {
    fn name(&self) -> &'static str {
        "GiveGiftToHero"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![
            registered(Mem::WalkTarget),
            registered(Mem::LookTarget),
            registered(Mem::InteractionTarget),
            present(Mem::NearestVisiblePlayer),
        ]
    }
    fn duration(&self) -> (i32, i32) {
        (self.timeout, self.timeout)
    }
    fn check_extra(&mut self, m: &mut Villager, _e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if Self::hero(m, ctx).is_none() {
            return false;
        }
        if self.until_next > 0 {
            self.until_next -= 1;
            return false;
        }
        true
    }
    fn start(&mut self, m: &mut Villager, _e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        self.given = false;
        self.since_start = t;
        if let Some((id, _)) = Self::hero(m, ctx) {
            m.brain().mem.set(Mem::InteractionTarget, MemVal::Entity(id));
            b::look_at_entity(m, id);
        }
    }
    fn can_still_use(&mut self, m: &mut Villager, _e: &mut EntityBase, ctx: &mut Ctx, _t: i64) -> bool {
        Self::hero(m, ctx).is_some() && !self.given
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        let Some((id, i)) = Self::hero(m, ctx) else { return };
        b::look_at_entity(m, id);
        let pp = ctx.players[i].pos;
        let ppos = memory::containing(pp);
        if !memory::block_closer_than(e.block_position(), ppos, 5.0) {
            b::set_walk_and_look(m, Tracker::entity(id, true), 0.5, 5);
        } else if t - self.since_start > 20 {
            let table = Self::gift_table(m);
            let items = crate::entity::mobs::run_entity_table(ctx, e, &*m, table, None);
            for s in items {
                throw_item(ctx, e, s, pp);
            }
            self.given = true;
        }
    }
    fn stop(&mut self, m: &mut Villager, _e: &mut EntityBase, ctx: &mut Ctx, _t: i64) {
        self.until_next = 600 + ctx.level.random.next_int_bound(6001);
        m.brain().mem.erase(Mem::InteractionTarget);
        m.brain().mem.erase(Mem::WalkTarget);
        m.brain().mem.erase(Mem::LookTarget);
    }
}

/// vanilla `BehaviorUtils.throwItem(thrower, item, target)` (velocity 0.3, hand 0.3 below eyes)
pub fn throw_item(ctx: &mut Ctx, e: &EntityBase, s: ItemStack, target: Vec3) {
    if s.is_empty() {
        return;
    }
    let pos = Vec3::new(e.pos.x, e.eye_y() - 0.3f32 as f64, e.pos.z);
    let mut item = crate::entity::types::item::new_item_entity(ctx, pos, s);
    let dir = crate::physics::vec::normalize(crate::physics::vec::sub(target, e.pos));
    let v = 0.30000001192092896;
    item.base.delta = Vec3::new(dir.x * v, dir.y * v, dir.z * v);
    if let Some(it) = item.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
        it.thrower = Some(e.uuid);
        it.pickup_delay = 10;
    }
    ctx.add_fresh_entity(item);
}

/// vanilla `SetWalkTargetFromBlockMemory.create(memory, speed, closeEnough, tooFar, tooLong)`
fn set_walk_target_from_block_memory(mem: Mem, speed: f32, close: i32, too_far: i32, too_long: i32) -> B {
    let mut f = set_walk_target_from_block_memory_impl(mem, speed, close, too_far, too_long);
    OneShot::new(
        "SetWalkTargetFromBlockMemory",
        &[registered(Mem::CantReachWalkTargetSince), absent(Mem::WalkTarget), present(mem)],
        move |m: &mut Villager, e, ctx, t| f(m, e, ctx, t),
    )
}

#[allow(clippy::type_complexity)]
fn set_walk_target_from_block_memory_impl(
    mem: Mem,
    speed: f32,
    close: i32,
    too_far: i32,
    too_long: i32,
) -> Box<dyn FnMut(&mut Villager, &mut EntityBase, &mut Ctx, i64) -> bool + Send> {
    Box::new(move |m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64| {
        let Some(g) = m.brain_ref().mem.global_pos(mem).cloned() else { return false };
        let cant = m.brain_ref().mem.long(Mem::CantReachWalkTargetSince);
        if g.dimension != ctx.level.dim.name || cant.is_some_and(|c| ctx.game_time() - c > too_long as i64) {
            m.release_poi(ctx, mem);
            m.brain().mem.erase(mem);
            m.brain().mem.set(Mem::CantReachWalkTargetSince, MemVal::Long(t));
            return true;
        }
        let bp = e.block_position();
        if memory::dist_manhattan(g.pos, bp) <= too_far {
            if memory::dist_manhattan(g.pos, bp) > close {
                m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(g.pos, speed, close)));
            }
            return true;
        }
        let w = m.walk_weight();
        let mut towards: Option<Vec3> = None;
        let mut tries = 0;
        loop {
            match towards {
                Some(tp) if memory::dist_manhattan(memory::containing(tp), bp) <= too_far => {
                    m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_vec(tp, speed, close)));
                    return true;
                }
                _ => {
                    towards = crate::entity::ai::random_pos::default_pos_towards(
                        e,
                        m.ai(),
                        ctx,
                        15,
                        7,
                        memory::bottom_center(g.pos),
                        1.5707963705062866,
                        &w,
                    );
                    tries += 1;
                }
            }
            if tries == 1000 {
                break;
            }
        }
        m.release_poi(ctx, mem);
        m.brain().mem.erase(mem);
        m.brain().mem.set(Mem::CantReachWalkTargetSince, MemVal::Long(t));
        true
    })
}

/// vanilla `PlayTagWithOtherKids.create()`
fn play_tag_with_other_kids() -> B {
    OneShot::new(
        "PlayTagWithOtherKids",
        &[present(Mem::VisibleVillagerBabies), absent(Mem::WalkTarget), registered(Mem::LookTarget), registered(Mem::InteractionTarget)],
        |m: &mut Villager, e, ctx, _t| {
            if ctx.level.random.next_int_bound(10) != 0 {
                return false;
            }
            let friends = m.brain_ref().mem.entities(Mem::VisibleVillagerBabies).to_vec();
            let me = e.id;
            let target_of = |ctx: &Ctx, id: i32| {
                crate::entity::ai::brain::read_other::<Villager, _>(ctx, id, |v, _| v.brain_ref().mem.entity(Mem::InteractionTarget))
                    .flatten()
            };
            let chasing_me = friends.iter().any(|f| target_of(ctx, *f) == Some(me));
            if chasing_me {
                let w = m.walk_weight();
                for _ in 0..10 {
                    if let Some(p) = crate::entity::ai::random_pos::land_pos(e, m.ai(), ctx, 20, 8, &w)
                        && poi::is_village(ctx, memory::containing(p))
                    {
                        m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_vec(p, 0.6, 0)));
                        return true;
                    }
                }
                return true;
            }
            // findSomeoneBeingChased: fewest chasers (1..=5), map iteration order (vanilla HashMap
            // keyed by entity identity: arbitrary)
            let mut counts: Vec<(i32, i32)> = Vec::new();
            for f in &friends {
                if let Some(t) = target_of(ctx, *f) {
                    match counts.iter_mut().find(|(k, _)| *k == t) {
                        Some((_, c)) => *c += 1,
                        None => counts.push((t, 1)),
                    }
                }
            }
            counts.sort_by_key(|(_, c)| *c);
            let chased = counts.iter().find(|(_, c)| *c > 0 && *c <= 5).map(|(k, _)| *k);
            let kid = chased.or_else(|| friends.first().copied());
            if let Some(k) = kid {
                let st = m.brain();
                st.mem.set(Mem::InteractionTarget, MemVal::Entity(k));
                st.mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(k, true)));
                st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_entity(k, 0.6, 1)));
            }
            true
        },
    )
}

/// vanilla `SocializeAtBell.create()`
fn socialize_at_bell() -> Box<OneShot<Villager>> {
    OneShot::new(
        "SocializeAtBell",
        &[
            registered(Mem::WalkTarget),
            registered(Mem::LookTarget),
            present(Mem::MeetingPoint),
            present(Mem::NearestVisibleLivingEntities),
            absent(Mem::InteractionTarget),
        ],
        |m: &mut Villager, e, ctx, _t| {
            let Some(g) = m.brain_ref().mem.global_pos(Mem::MeetingPoint).cloned() else { return false };
            let villager = crate::entity::types::kind("minecraft:villager");
            if ctx.level.random.next_int_bound(100) == 0
                && ctx.level.dim.name == g.dimension
                && memory::closer_to_center_than(g.pos, e.pos, 4.0)
                && m.brain_ref().mem.find_closest_visible(ctx, e, |t| t.kind == villager).is_some()
            {
                if let Some(t) = m.brain_ref().mem.find_closest_visible(ctx, e, |t| t.kind == villager && dist_sqr(t.pos, e.pos) <= 32.0) {
                    let st = m.brain();
                    st.mem.set(Mem::InteractionTarget, MemVal::Entity(t.id));
                    st.mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(t.id, true)));
                    st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_entity(t.id, 0.3, 1)));
                }
                return true;
            }
            false
        },
    )
}

/// vanilla `BehaviorUtils.targetIsValid(brain, memory, type)`
fn target_is_valid(m: &Villager, e: &EntityBase, ctx: &Ctx, mem: Mem, kind: &str) -> bool {
    let k = crate::entity::types::kind(kind);
    let Some(id) = m.brain_ref().mem.entity(mem) else { return false };
    let Some(t) = sensing::info(ctx, id) else { return false };
    t.kind == k && t.alive && m.brain_ref().mem.visible_contains(ctx, e, id)
}

/// vanilla `BehaviorUtils.lockGazeAndWalkToEachOther(a, b, speed, closeEnough)`
fn lock_gaze_and_walk(ctx: &mut Ctx, m: &mut Villager, me: i32, other: i32, speed: f32, close: i32) {
    b::look_at_entity(m, other);
    crate::entity::ai::brain::with_other::<Villager, _>(ctx, other, |v, _| b::look_at_entity(v, me));
    b::set_walk_and_look(m, Tracker::entity(other, true), speed, close);
    crate::entity::ai::brain::with_other::<Villager, _>(ctx, other, |v, _| {
        b::set_walk_and_look(v, Tracker::entity(me, true), speed, close)
    });
}

/// vanilla `TradeWithVillager`
#[derive(Default)]
struct TradeWithVillager {
    trades: Vec<i32>,
}

impl Task<Villager> for TradeWithVillager {
    fn name(&self) -> &'static str {
        "TradeWithVillager"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::InteractionTarget), present(Mem::NearestVisibleLivingEntities)]
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        target_is_valid(m, e, ctx, Mem::InteractionTarget, "minecraft:villager")
    }
    fn can_still_use(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, _t: i64) -> bool {
        target_is_valid(m, e, ctx, Mem::InteractionTarget, "minecraft:villager")
    }
    fn start(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, _t: i64) {
        let Some(other) = m.brain_ref().mem.entity(Mem::InteractionTarget) else { return };
        lock_gaze_and_walk(ctx, m, e.id, other, 0.5, 2);
        let theirs = crate::entity::ai::brain::read_other::<Villager, _>(ctx, other, |v, _| v.data.profession).unwrap_or(data::NONE);
        let mine: Vec<i32> =
            data::requested_items(m.data.profession).iter().filter_map(|n| mc_data::registries::ITEM.id_of(n)).map(|i| i as i32).collect();
        self.trades = data::requested_items(theirs)
            .iter()
            .filter_map(|n| mc_data::registries::ITEM.id_of(n))
            .map(|i| i as i32)
            .filter(|i| !mine.contains(i))
            .collect();
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        let Some(other) = m.brain_ref().mem.entity(Mem::InteractionTarget) else { return };
        let Some(op) = sensing::info(ctx, other).map(|x| x.pos) else { return };
        if dist_sqr(e.pos, op) > 5.0 {
            return;
        }
        lock_gaze_and_walk(ctx, m, e.id, other, 0.5, 2);
        m.gossip(e, ctx, other, t);
        let farmer = m.data.profession == data::FARMER;
        let target_wants_food =
            crate::entity::ai::brain::read_other::<Villager, _>(ctx, other, |v, _| v.wants_more_food()).unwrap_or(false);
        if m.has_excess_food() && (farmer || target_wants_food) {
            throw_half_stack(m, e, ctx, |s| super::villager_food(s).is_some(), op);
        }
        if farmer && m.count_item("minecraft:wheat") > 64 / 2 {
            throw_half_stack(m, e, ctx, |s| s.is("minecraft:wheat"), op);
        }
        let trades = self.trades.clone();
        if !trades.is_empty() && m.inventory.iter().any(|s| trades.contains(&s.item)) {
            throw_half_stack(m, e, ctx, |s| trades.contains(&s.item), op);
        }
    }
    fn stop(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        m.brain().mem.erase(Mem::InteractionTarget);
    }
}

/// vanilla `TradeWithVillager.throwHalfStack`
fn throw_half_stack(m: &mut Villager, e: &EntityBase, ctx: &mut Ctx, pred: impl Fn(&ItemStack) -> bool, target: Vec3) {
    let mut to_throw = ItemStack::EMPTY;
    for i in 0..m.inventory.len() {
        let s = &m.inventory[i];
        if s.is_empty() || !pred(s) {
            continue;
        }
        let max = s.max_stack_size();
        // vanilla: count is assigned only in these branches (else the previous value: 0)
        let count = if s.count > max / 2 {
            s.count / 2
        } else if s.count > 24 {
            s.count - 24
        } else {
            0
        };
        to_throw = m.inventory[i].split(count);
        if m.inventory[i].count <= 0 {
            m.inventory[i] = ItemStack::EMPTY;
        }
        break;
    }
    if !to_throw.is_empty() {
        throw_item(ctx, e, to_throw, target);
    }
}

/// vanilla `VillagerMakeLove` (350 ticks)
struct MakeLove {
    birth: i64,
}

impl MakeLove {
    fn possible(m: &Villager, e: &EntityBase, ctx: &Ctx) -> bool {
        target_is_valid(m, e, ctx, Mem::BreedTarget, "minecraft:villager")
            && m.can_breed(e)
            && m.brain_ref().mem.entity(Mem::BreedTarget).is_some_and(|id| super::can_breed_target(ctx, id))
    }
}

impl Task<Villager> for MakeLove {
    fn name(&self) -> &'static str {
        "VillagerMakeLove"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::BreedTarget), present(Mem::NearestVisibleLivingEntities)]
    }
    fn duration(&self) -> (i32, i32) {
        (350, 350)
    }
    fn check_extra(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        Self::possible(m, e, ctx)
    }
    fn can_still_use(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) -> bool {
        t <= self.birth && Self::possible(m, e, ctx)
    }
    fn start(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        let Some(other) = m.brain_ref().mem.entity(Mem::BreedTarget) else { return };
        lock_gaze_and_walk(ctx, m, e.id, other, 0.5, 2);
        broadcast_event_of(ctx, other, 18);
        crate::combat::packets::broadcast_entity_event(e, 18);
        let d = 275 + e.liv().random.next_int_bound(50);
        self.birth = t + d as i64;
    }
    fn tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, t: i64) {
        let Some(other) = m.brain_ref().mem.entity(Mem::BreedTarget) else { return };
        let Some(op) = sensing::info(ctx, other).map(|x| x.pos) else { return };
        if dist_sqr(e.pos, op) > 5.0 {
            return;
        }
        lock_gaze_and_walk(ctx, m, e.id, other, 0.5, 2);
        if t >= self.birth {
            m.eat_and_digest_food();
            crate::entity::ai::brain::with_other::<Villager, _>(ctx, other, |v, _| v.eat_and_digest_food());
            try_to_give_birth(m, e, ctx, other);
        } else if e.liv().random.next_int_bound(35) == 0 {
            broadcast_event_of(ctx, other, 12);
            crate::combat::packets::broadcast_entity_event(e, 12);
        }
    }
    fn stop(&mut self, m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx, _t: i64) {
        m.brain().mem.erase(Mem::BreedTarget);
    }
}

fn broadcast_event_of(ctx: &Ctx, id: i32, ev: i8) {
    if let Some(h) = ctx.level.entities.handle_of_id(id)
        && let Some(x) = ctx.level.entities.get(h)
    {
        crate::combat::packets::broadcast_entity_event(&x.base, ev);
    }
}

/// vanilla `VillagerMakeLove.tryToGiveBirth`
fn try_to_give_birth(m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx, other: i32) {
    let center = e.block_position();
    // takeVacantBed: the first home POI with space the body can reach
    let bed = poi::take(
        ctx,
        |t| t == poi::types::HOME,
        |c: &mut Ctx, ty, p| b::create_path(m, e, c, p, poi::valid_range(ty)).is_some_and(|path| path.can_reach()),
        center,
        48,
    );
    let Some(bed) = bed else {
        broadcast_event_of(ctx, other, 13);
        crate::combat::packets::broadcast_entity_event(e, 13);
        return;
    };
    match super::breed(m, e, ctx, other) {
        Some(child) => {
            let dim = ctx.level.dim.name.clone();
            crate::entity::ai::brain::with_other::<Villager, _>(ctx, child, |v, _| {
                v.brain().mem.set(Mem::Home, MemVal::GlobalPos(GlobalPos::new(&dim, bed)))
            });
        }
        None => {
            poi::release(ctx, bed);
        }
    }
}

/// vanilla `VillagerCalmDown.create()`
fn calm_down() -> B {
    OneShot::new(
        "VillagerCalmDown",
        &[registered(Mem::HurtBy), registered(Mem::HurtByEntity), registered(Mem::NearestHostile)],
        |m: &mut Villager, e, ctx, _t| {
            let st = m.brain_ref();
            let scared = st.mem.has(Mem::HurtBy)
                || st.mem.has(Mem::NearestHostile)
                || st.mem.entity(Mem::HurtByEntity).and_then(|id| sensing::info(ctx, id)).is_some_and(|t| dist_sqr(t.pos, e.pos) <= 36.0);
            if !scared {
                let st = m.brain();
                st.mem.erase(Mem::HurtBy);
                st.mem.erase(Mem::HurtByEntity);
                st.update_activity_from_schedule(ctx);
            }
            true
        },
    )
}

/// vanilla `CelebrateVillagersSurvivedRaid` (raids are not simulated: never starts)
struct CelebrateSurvivedRaid;

impl Task<Villager> for CelebrateSurvivedRaid {
    fn name(&self) -> &'static str {
        "CelebrateVillagersSurvivedRaid"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        Vec::new()
    }
    fn duration(&self) -> (i32, i32) {
        (600, 600)
    }
    fn check_extra(&mut self, _m: &mut Villager, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        // vanilla: level.getRaidAt(pos) != null && raid.isVictory() && hasNoBlocksAbove
        false
    }
}

/// vanilla `SecondaryPoiSensor` (scan rate 40): the profession's secondary POI blocks in
/// x ±4, y ±2, z ±4.
pub struct SecondaryPoi;

impl Sensor<Villager> for SecondaryPoi {
    fn scan_rate(&self) -> i32 {
        40
    }
    fn requires(&self) -> &'static [Mem] {
        &[Mem::SecondaryJobSite]
    }
    fn do_tick(&mut self, m: &mut Villager, e: &mut EntityBase, ctx: &mut Ctx) {
        let blocks = data::secondary_poi(m.data.profession);
        let c = e.block_position();
        let dim = ctx.level.dim.name.clone();
        let mut out = Vec::new();
        if !blocks.is_empty() {
            for x in -4..=4 {
                for y in -2..=2 {
                    for z in -4..=4 {
                        let p = BlockPos::new(c.x + x, c.y + y, c.z + z);
                        if blocks.contains(&ctx.block_state(p).block().name()) {
                            out.push(GlobalPos::new(&dim, p));
                        }
                    }
                }
            }
        }
        if out.is_empty() {
            m.brain().mem.erase(Mem::SecondaryJobSite);
        } else {
            m.brain().mem.set(Mem::SecondaryJobSite, MemVal::GlobalPosList(out));
        }
    }
}

/// The villager's sensors (vanilla BRAIN_PROVIDER order).
pub fn villager_sensors() -> Vec<Box<dyn Sensor<Villager>>> {
    vec![
        Box::new(sensors::NearestLivingEntities),
        Box::new(sensors::NearestPlayers),
        Box::new(sensors::NearestItems),
        Box::new(sensors::NearestBed::default()),
        Box::new(sensors::HurtBy),
        Box::new(sensors::VillagerHostiles),
        Box::new(sensors::VillagerBabies),
        Box::new(SecondaryPoi),
        Box::new(sensors::GolemDetected),
    ]
}

/// vanilla BRAIN_PROVIDER activities (baby: PLAY instead of WORK).
pub fn villager_activities(baby: bool, profession: u8) -> Vec<ActivitySpec<Villager>> {
    let speed = 0.5f32;
    let mut v = Vec::new();
    if baby {
        v.push(ActivitySpec::pairs(Activity::Play, play(speed)));
    } else {
        v.push(ActivitySpec::pairs(Activity::Work, work(profession, speed)).requires(&[present(Mem::JobSite)]));
    }
    v.push(ActivitySpec::pairs(Activity::Core, core(profession, speed)));
    v.push(ActivitySpec::pairs(Activity::Meet, meet(speed)).requires(&[present(Mem::MeetingPoint)]));
    v.push(ActivitySpec::pairs(Activity::Rest, rest(speed)));
    v.push(ActivitySpec::pairs(Activity::Idle, idle(speed)));
    v.push(ActivitySpec::pairs(Activity::Panic, panic(speed)));
    v.push(ActivitySpec::pairs(Activity::PreRaid, pre_raid(speed)));
    v.push(ActivitySpec::pairs(Activity::Raid, raid(speed)));
    v.push(ActivitySpec::pairs(Activity::Hide, hide(speed)));
    v
}
