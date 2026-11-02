//! vanilla `MemoryModuleType`, `MemorySlot`, `MemoryMap` codec, `WalkTarget`,
//! `PositionTracker` (`BlockPosTracker` / `EntityTracker`) and `NearestVisibleLivingEntities`.
//!
//! Entity references are network ids (vanilla keeps the object; a removed entity resolves to
//! nothing here and is treated as dead / not visible).
//!
//! OWNERSHIP: agent A2 (brain AI).

use std::cell::Cell;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::EntityBase;
use crate::entity::ai::sensing::{self, TargetInfo};
use crate::game::ctx::Ctx;
use crate::physics::floor;

macro_rules! mems {
    ($($v:ident = $name:literal $(, $codec:ident)?;)*) => {
        /// vanilla `MemoryModuleType` (the ones mcrs' brains use).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Mem { $($v,)* }
        impl Mem {
            pub const ALL: &'static [Mem] = &[$(Mem::$v,)*];
            /// registry name
            pub fn name(self) -> &'static str {
                match self { $(Mem::$v => concat!("minecraft:", $name),)* }
            }
            /// the serializable value kind (vanilla `canSerialize`)
            pub fn codec(self) -> Option<Codec> {
                match self { $(Mem::$v => mems!(@codec $($codec)?),)* }
            }
        }
    };
    (@codec) => { None };
    (@codec $c:ident) => { Some(Codec::$c) };
}

/// Persistent value codecs of serializable memories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    GlobalPos,
    Bool,
    Long,
    Int,
    Unit,
    Uuid,
    GlobalPosSet,
}

mems! {
    Home = "home", GlobalPos;
    JobSite = "job_site", GlobalPos;
    PotentialJobSite = "potential_job_site", GlobalPos;
    MeetingPoint = "meeting_point", GlobalPos;
    SecondaryJobSite = "secondary_job_site";
    NearestLivingEntities = "mobs";
    NearestVisibleLivingEntities = "visible_mobs";
    VisibleVillagerBabies = "visible_villager_babies";
    NearestPlayers = "nearest_players";
    NearestVisiblePlayer = "nearest_visible_player";
    NearestVisibleAttackablePlayer = "nearest_visible_targetable_player";
    NearestVisibleAttackablePlayers = "nearest_visible_targetable_players";
    WalkTarget = "walk_target";
    LookTarget = "look_target";
    AttackTarget = "attack_target";
    AttackCoolingDown = "attack_cooling_down";
    InteractionTarget = "interaction_target";
    BreedTarget = "breed_target";
    RideTarget = "ride_target";
    Path = "path";
    DoorsToClose = "doors_to_close";
    NearestBed = "nearest_bed";
    HurtBy = "hurt_by";
    HurtByEntity = "hurt_by_entity";
    AvoidTarget = "avoid_target";
    NearestHostile = "nearest_hostile";
    NearestAttackable = "nearest_attackable";
    HidingPlace = "hiding_place";
    HeardBellTime = "heard_bell_time";
    CantReachWalkTargetSince = "cant_reach_walk_target_since";
    GolemDetectedRecently = "golem_detected_recently", Bool;
    DangerDetectedRecently = "danger_detected_recently", Bool;
    LastSlept = "last_slept", Long;
    LastWoken = "last_woken", Long;
    LastWorkedAtPoi = "last_worked_at_poi", Long;
    NearestVisibleAdult = "nearest_visible_adult";
    NearestVisibleWantedItem = "nearest_visible_wanted_item";
    NearestVisibleNemesis = "nearest_visible_nemesis";
    TemptingPlayer = "tempting_player";
    TemptationCooldownTicks = "temptation_cooldown_ticks", Int;
    IsPanicking = "is_panicking", Bool;
    AngryAt = "angry_at", Uuid;
    UniversalAnger = "universal_anger", Bool;
    AdmiringItem = "admiring_item", Bool;
    TimeTryingToReachAdmireItem = "time_trying_to_reach_admire_item";
    DisableWalkToAdmireItem = "disable_walk_to_admire_item";
    AdmiringDisabled = "admiring_disabled", Bool;
    HuntedRecently = "hunted_recently", Bool;
    CelebrateLocation = "celebrate_location";
    Dancing = "dancing";
    NearestVisibleHuntableHoglin = "nearest_visible_huntable_hoglin";
    NearestVisibleBabyHoglin = "nearest_visible_baby_hoglin";
    NearestTargetablePlayerNotWearingGold = "nearest_targetable_player_not_wearing_gold";
    NearbyAdultPiglins = "nearby_adult_piglins";
    NearestVisibleAdultPiglins = "nearest_visible_adult_piglins";
    NearestVisibleAdultHoglins = "nearest_visible_adult_hoglins";
    NearestVisibleAdultPiglin = "nearest_visible_adult_piglin";
    NearestVisibleZombified = "nearest_visible_zombified";
    VisibleAdultPiglinCount = "visible_adult_piglin_count";
    VisibleAdultHoglinCount = "visible_adult_hoglin_count";
    NearestPlayerHoldingWantedItem = "nearest_player_holding_wanted_item";
    AteRecently = "ate_recently";
    NearestRepellent = "nearest_repellent";
    Pacified = "pacified";
    ItemPickupCooldownTicks = "item_pickup_cooldown_ticks", Int;
    IsInWater = "is_in_water", Unit;
    IsPregnant = "is_pregnant", Unit;
    VisitedBlockPositions = "visited_block_positions", GlobalPosSet;
}

pub const MEM_COUNT: usize = Mem::ALL.len();

/// vanilla `MemoryStatus`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    Present,
    Absent,
    Registered,
}

/// vanilla `GlobalPos` (dimension name + block position).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalPos {
    pub dimension: String,
    pub pos: BlockPos,
}

impl GlobalPos {
    pub fn new(dimension: &str, pos: BlockPos) -> GlobalPos {
        GlobalPos { dimension: dimension.to_owned(), pos }
    }
    pub fn to_nbt(&self) -> Tag {
        let mut c = Compound::new();
        c.insert("dimension".into(), Tag::String(self.dimension.clone()));
        c.insert("pos".into(), Tag::IntArray(vec![self.pos.x, self.pos.y, self.pos.z]));
        Tag::Compound(c)
    }
    pub fn from_nbt(t: &Tag) -> Option<GlobalPos> {
        let c = t.as_compound()?;
        let dim = c.get("dimension")?.as_str()?;
        let p = c.get("pos")?.as_int_array().filter(|a| a.len() == 3)?;
        Some(GlobalPos { dimension: mc_registry::qualified(dim), pos: BlockPos::new(p[0], p[1], p[2]) })
    }
}

/// vanilla `BlockPos.closerToCenterThan(pos, dist)`: centre of the block within `dist`.
pub fn closer_to_center_than(b: BlockPos, p: Vec3, dist: f64) -> bool {
    let (dx, dy, dz) = (b.x as f64 + 0.5 - p.x, b.y as f64 + 0.5 - p.y, b.z as f64 + 0.5 - p.z);
    dx * dx + dy * dy + dz * dz < dist * dist
}

/// vanilla `Vec3i.closerThan(other, dist)` (`distSqr < dist²`, block corners).
pub fn block_closer_than(a: BlockPos, b: BlockPos, dist: f64) -> bool {
    dist_sqr(a, b) < dist * dist
}

/// vanilla `Vec3i.distSqr`
pub fn dist_sqr(a: BlockPos, b: BlockPos) -> f64 {
    let (dx, dy, dz) = (a.x as f64 - b.x as f64, a.y as f64 - b.y as f64, a.z as f64 - b.z as f64);
    dx * dx + dy * dy + dz * dz
}

/// vanilla `Vec3i.distManhattan`
pub fn dist_manhattan(a: BlockPos, b: BlockPos) -> i32 {
    (b.x - a.x).abs().wrapping_add((b.y - a.y).abs()).wrapping_add((b.z - a.z).abs())
}

/// vanilla `BlockPos.containing(vec)`
pub fn containing(v: Vec3) -> BlockPos {
    BlockPos::new(floor(v.x), floor(v.y), floor(v.z))
}

/// vanilla `Vec3.atBottomCenterOf` / `atCenterOf`
pub fn bottom_center(b: BlockPos) -> Vec3 {
    Vec3::new(b.x as f64 + 0.5, b.y as f64, b.z as f64 + 0.5)
}
pub fn center(b: BlockPos) -> Vec3 {
    Vec3::new(b.x as f64 + 0.5, b.y as f64 + 0.5, b.z as f64 + 0.5)
}

/// What a tracker knows about an entity it follows (refreshed whenever it resolves).
#[derive(Clone, Debug, PartialEq)]
pub struct EntityTrack {
    pub id: i32,
    /// vanilla trackEyeHeight (currentPosition adds the eye height)
    pub track_eye: bool,
    /// vanilla targetEyeHeight (currentBlockPosition at the eyes)
    pub target_eye: bool,
}

/// vanilla `PositionTracker`
#[derive(Clone, Debug, PartialEq)]
pub enum Tracker {
    /// vanilla BlockPosTracker (block + its centre, or a raw vector)
    Block {
        pos: BlockPos,
        center: Vec3,
    },
    Entity(EntityTrack),
}

/// The live view of a tracked entity (`None` = gone from this level).
pub fn resolve(ctx: &Ctx, id: i32) -> Option<TargetInfo> {
    sensing::info(ctx, id)
}

impl Tracker {
    pub fn block(pos: BlockPos) -> Tracker {
        Tracker::Block { pos, center: center(pos) }
    }
    /// vanilla `new BlockPosTracker(Vec3)`
    pub fn vec(v: Vec3) -> Tracker {
        Tracker::Block { pos: containing(v), center: v }
    }
    pub fn entity(id: i32, track_eye: bool) -> Tracker {
        Tracker::Entity(EntityTrack { id, track_eye, target_eye: false })
    }
    pub fn entity_id(&self) -> Option<i32> {
        match self {
            Tracker::Entity(t) => Some(t.id),
            _ => None,
        }
    }
    /// vanilla currentPosition (a removed entity: its last known place is unknown → origin of
    /// the tracker is the caller's problem; returns `None`)
    pub fn current_position(&self, ctx: &Ctx) -> Option<Vec3> {
        match self {
            Tracker::Block { center, .. } => Some(*center),
            Tracker::Entity(t) => {
                let i = resolve(ctx, t.id)?;
                Some(if t.track_eye { Vec3::new(i.pos.x, i.eye_y, i.pos.z) } else { i.pos })
            }
        }
    }
    /// vanilla currentBlockPosition
    pub fn current_block_position(&self, ctx: &Ctx) -> Option<BlockPos> {
        match self {
            Tracker::Block { pos, .. } => Some(*pos),
            Tracker::Entity(t) => {
                let i = resolve(ctx, t.id)?;
                Some(if t.target_eye { containing(Vec3::new(i.pos.x, i.eye_y, i.pos.z)) } else { containing(i.pos) })
            }
        }
    }
    /// vanilla isVisibleBy(body): blocks always; living entities alive and in the body's
    /// NEAREST_VISIBLE_LIVING_ENTITIES (line of sight evaluated lazily).
    pub fn is_visible_by(&self, ctx: &Ctx, e: &EntityBase, mems: &Memories) -> bool {
        match self {
            Tracker::Block { .. } => true,
            Tracker::Entity(t) => {
                let Some(i) = resolve(ctx, t.id) else { return false };
                if !i.living {
                    return true;
                }
                if !i.alive {
                    return false;
                }
                mems.visible_contains(ctx, e, t.id)
            }
        }
    }
}

/// vanilla `WalkTarget`
#[derive(Clone, Debug, PartialEq)]
pub struct WalkTarget {
    pub target: Tracker,
    pub speed: f32,
    pub close_enough: i32,
}

impl WalkTarget {
    pub fn to_block(pos: BlockPos, speed: f32, close_enough: i32) -> WalkTarget {
        WalkTarget { target: Tracker::block(pos), speed, close_enough }
    }
    /// vanilla `new WalkTarget(Vec3, ...)` = a BlockPosTracker at `BlockPos.containing(v)`
    pub fn to_vec(v: Vec3, speed: f32, close_enough: i32) -> WalkTarget {
        WalkTarget { target: Tracker::block(containing(v)), speed, close_enough }
    }
    pub fn to_entity(id: i32, speed: f32, close_enough: i32) -> WalkTarget {
        WalkTarget { target: Tracker::entity(id, false), speed, close_enough }
    }
}

/// vanilla `NearestVisibleLivingEntities`: the sensed list (closest first) and a lazily filled
/// line-of-sight cache (`Sensor.isEntityTargetable`).
#[derive(Clone, Debug, Default)]
pub struct Visible {
    pub ids: Vec<i32>,
    /// 0 = unknown, 1 = targetable, 2 = not
    cache: Vec<Cell<u8>>,
}

impl PartialEq for Visible {
    fn eq(&self, o: &Visible) -> bool {
        self.ids == o.ids
    }
}

thread_local! {
    /// vanilla `Sensor.TARGET_CONDITIONS` ranges: static, set from the FOLLOW_RANGE of whichever
    /// mob's sensor scanned last (`updateTargetingConditionRanges`), read lazily by every brain.
    pub static SENSOR_RANGE: Cell<f64> = const { Cell::new(16.0) };
}

impl Visible {
    pub fn new(ids: Vec<i32>) -> Visible {
        let cache = ids.iter().map(|_| Cell::new(0)).collect();
        Visible { ids, cache }
    }
    /// vanilla `Sensor.isEntityTargetable(level, body, target)` (non-combat conditions with the
    /// static sensor range; invisibility is ignored for the current attack target).
    pub fn targetable(ctx: &Ctx, e: &EntityBase, attack_target: Option<i32>, t: &TargetInfo) -> bool {
        let range = SENSOR_RANGE.with(|r| r.get());
        let mut c = sensing::TargetingConditions::for_non_combat().range(range);
        if attack_target == Some(t.id) {
            c = c.ignore_invisibility_testing();
        }
        let mut s = sensing::Sensing::default();
        c.test(ctx, Some((e, Some(&mut s))), t, None)
    }
    fn test_at(&self, i: usize, ctx: &Ctx, e: &EntityBase, attack_target: Option<i32>) -> Option<TargetInfo> {
        let t = sensing::info(ctx, self.ids[i])?;
        match self.cache[i].get() {
            1 => Some(t),
            2 => None,
            _ => {
                let ok = Self::targetable(ctx, e, attack_target, &t);
                self.cache[i].set(if ok { 1 } else { 2 });
                ok.then_some(t)
            }
        }
    }
    /// vanilla findClosest(filter): the filter runs first, the line-of-sight test only for
    /// entities that pass it.
    pub fn find_closest(
        &self,
        ctx: &Ctx,
        e: &EntityBase,
        attack_target: Option<i32>,
        mut filter: impl FnMut(&TargetInfo) -> bool,
    ) -> Option<TargetInfo> {
        for i in 0..self.ids.len() {
            let Some(t) = sensing::info(ctx, self.ids[i]) else { continue };
            if filter(&t) && self.test_at(i, ctx, e, attack_target).is_some() {
                return Some(t);
            }
        }
        None
    }
    /// vanilla findAll(filter)
    pub fn find_all(
        &self,
        ctx: &Ctx,
        e: &EntityBase,
        attack_target: Option<i32>,
        mut filter: impl FnMut(&TargetInfo) -> bool,
    ) -> Vec<TargetInfo> {
        let mut out = Vec::new();
        for i in 0..self.ids.len() {
            let Some(t) = sensing::info(ctx, self.ids[i]) else { continue };
            if filter(&t) && self.test_at(i, ctx, e, attack_target).is_some() {
                out.push(t);
            }
        }
        out
    }
    /// vanilla contains(entity)
    pub fn contains(&self, ctx: &Ctx, e: &EntityBase, attack_target: Option<i32>, id: i32) -> bool {
        match self.ids.iter().position(|x| *x == id) {
            Some(i) => self.test_at(i, ctx, e, attack_target).is_some(),
            None => false,
        }
    }
}

/// A memory value (vanilla stores typed objects).
#[derive(Clone, Debug)]
pub enum MemVal {
    Unit,
    Bool(bool),
    Int(i32),
    Long(i64),
    Pos(BlockPos),
    Vec3(Vec3),
    Uuid(uuid::Uuid),
    GlobalPos(GlobalPos),
    GlobalPosList(Vec<GlobalPos>),
    /// vanilla `Set<GlobalPos>` (insertion order kept)
    GlobalPosSet(Vec<GlobalPos>),
    Entity(i32),
    Entities(Vec<i32>),
    Visible(Visible),
    Walk(WalkTarget),
    Look(Tracker),
    /// the navigation path object with this serial (see `Navigation::path_serial`)
    Path(u32),
    Damage(Box<crate::entity::damage::DamageSource>),
}

impl MemVal {
    fn is_empty_collection(&self) -> bool {
        match self {
            MemVal::GlobalPosList(v) | MemVal::GlobalPosSet(v) => v.is_empty(),
            MemVal::Entities(v) => v.is_empty(),
            _ => false,
        }
    }
}

/// vanilla `MemorySlot`
#[derive(Clone, Debug)]
pub struct Slot {
    pub value: Option<MemVal>,
    /// `i64::MAX` = never expires
    pub ttl: i64,
}

const NEVER: i64 = i64::MAX;

/// The memories of one brain (only registered types have a slot).
#[derive(Clone, Debug)]
pub struct Memories {
    slots: Vec<Option<Slot>>,
}

impl Default for Memories {
    fn default() -> Self {
        Memories { slots: vec![None; MEM_COUNT] }
    }
}

impl Memories {
    /// vanilla registerMemory (putIfAbsent)
    pub fn register(&mut self, m: Mem) {
        let s = &mut self.slots[m as usize];
        if s.is_none() {
            *s = Some(Slot { value: None, ttl: NEVER });
        }
    }
    pub fn is_registered(&self, m: Mem) -> bool {
        self.slots[m as usize].is_some()
    }
    /// vanilla forgetOutdatedMemories (MemorySlot.tick)
    pub fn tick(&mut self) {
        for s in self.slots.iter_mut().flatten() {
            if s.value.is_some() && s.ttl != NEVER {
                if s.ttl <= 0 {
                    s.value = None;
                    s.ttl = NEVER;
                } else {
                    s.ttl -= 1;
                }
            }
        }
    }
    /// vanilla clearMemories
    pub fn clear(&mut self) {
        for s in self.slots.iter_mut().flatten() {
            s.value = None;
            s.ttl = NEVER;
        }
    }
    pub fn get(&self, m: Mem) -> Option<&MemVal> {
        self.slots[m as usize].as_ref()?.value.as_ref()
    }
    pub fn has(&self, m: Mem) -> bool {
        self.get(m).is_some()
    }
    /// vanilla checkMemory(type, status)
    pub fn check(&self, m: Mem, c: Cond) -> bool {
        match &self.slots[m as usize] {
            None => false,
            Some(s) => match c {
                Cond::Registered => true,
                Cond::Present => s.value.is_some(),
                Cond::Absent => s.value.is_none(),
            },
        }
    }
    pub fn check_all(&self, conds: &[(Mem, Cond)]) -> bool {
        conds.iter().all(|(m, c)| self.check(*m, *c))
    }
    /// vanilla setMemory (empty collections clear the slot; unregistered types are ignored)
    pub fn set(&mut self, m: Mem, v: MemVal) {
        if let Some(s) = &mut self.slots[m as usize] {
            if v.is_empty_collection() {
                s.value = None;
                s.ttl = NEVER;
            } else {
                s.value = Some(v);
                s.ttl = NEVER;
            }
        }
    }
    /// vanilla setMemory(type, Optional) / setMemory(type, null)
    pub fn set_opt(&mut self, m: Mem, v: Option<MemVal>) {
        match v {
            Some(v) => self.set(m, v),
            None => self.erase(m),
        }
    }
    /// vanilla setMemoryWithExpiry
    pub fn set_with_expiry(&mut self, m: Mem, v: MemVal, ttl: i64) {
        if let Some(s) = &mut self.slots[m as usize] {
            if v.is_empty_collection() {
                s.value = None;
                s.ttl = NEVER;
            } else {
                s.value = Some(v);
                s.ttl = ttl;
            }
        }
    }
    /// vanilla eraseMemory
    pub fn erase(&mut self, m: Mem) {
        if let Some(s) = &mut self.slots[m as usize] {
            s.value = None;
            s.ttl = NEVER;
        }
    }
    /// vanilla getTimeUntilExpiry
    pub fn ttl(&self, m: Mem) -> i64 {
        self.slots[m as usize].as_ref().map(|s| s.ttl).unwrap_or(NEVER)
    }
    // ---- typed accessors ----
    pub fn global_pos(&self, m: Mem) -> Option<&GlobalPos> {
        match self.get(m)? {
            MemVal::GlobalPos(g) => Some(g),
            _ => None,
        }
    }
    pub fn entity(&self, m: Mem) -> Option<i32> {
        match self.get(m)? {
            MemVal::Entity(id) => Some(*id),
            _ => None,
        }
    }
    pub fn entities(&self, m: Mem) -> &[i32] {
        match self.get(m) {
            Some(MemVal::Entities(v)) => v,
            _ => &[],
        }
    }
    pub fn long(&self, m: Mem) -> Option<i64> {
        match self.get(m)? {
            MemVal::Long(v) => Some(*v),
            _ => None,
        }
    }
    pub fn int(&self, m: Mem) -> Option<i32> {
        match self.get(m)? {
            MemVal::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn bool(&self, m: Mem) -> Option<bool> {
        match self.get(m)? {
            MemVal::Bool(v) => Some(*v),
            _ => None,
        }
    }
    pub fn pos(&self, m: Mem) -> Option<BlockPos> {
        match self.get(m)? {
            MemVal::Pos(v) => Some(*v),
            _ => None,
        }
    }
    pub fn walk(&self) -> Option<&WalkTarget> {
        match self.get(Mem::WalkTarget)? {
            MemVal::Walk(w) => Some(w),
            _ => None,
        }
    }
    pub fn look(&self) -> Option<&Tracker> {
        match self.get(Mem::LookTarget)? {
            MemVal::Look(t) => Some(t),
            _ => None,
        }
    }
    pub fn visible(&self) -> Option<&Visible> {
        match self.get(Mem::NearestVisibleLivingEntities)? {
            MemVal::Visible(v) => Some(v),
            _ => None,
        }
    }
    pub fn global_pos_list(&self, m: Mem) -> &[GlobalPos] {
        match self.get(m) {
            Some(MemVal::GlobalPosList(v)) | Some(MemVal::GlobalPosSet(v)) => v,
            _ => &[],
        }
    }
    /// vanilla isMemoryValue(type, value) for entity memories
    pub fn is_entity(&self, m: Mem, id: i32) -> bool {
        self.entity(m) == Some(id)
    }
    /// vanilla `BehaviorUtils.entityIsVisible` / `canSee`: the target is in the visible list
    /// and passes the (cached) line-of-sight test.
    pub fn visible_contains(&self, ctx: &Ctx, e: &EntityBase, id: i32) -> bool {
        let at = self.entity(Mem::AttackTarget);
        self.visible().is_some_and(|v| v.contains(ctx, e, at, id))
    }
    pub fn find_closest_visible(&self, ctx: &Ctx, e: &EntityBase, filter: impl FnMut(&TargetInfo) -> bool) -> Option<TargetInfo> {
        let at = self.entity(Mem::AttackTarget);
        self.visible()?.find_closest(ctx, e, at, filter)
    }
    pub fn find_all_visible(&self, ctx: &Ctx, e: &EntityBase, filter: impl FnMut(&TargetInfo) -> bool) -> Vec<TargetInfo> {
        let at = self.entity(Mem::AttackTarget);
        match self.visible() {
            Some(v) => v.find_all(ctx, e, at, filter),
            None => Vec::new(),
        }
    }

    // ---- persistence (vanilla Brain.Packed: {memories: {"<type>": {value, ttl?}}}) ----

    /// vanilla `Brain.pack()` → the `Brain` compound.
    pub fn save(&self) -> Compound {
        let mut mems = Compound::new();
        for m in Mem::ALL {
            let Some(codec) = m.codec() else { continue };
            let Some(s) = &self.slots[*m as usize] else { continue };
            let Some(v) = &s.value else { continue };
            let value = match (codec, v) {
                (Codec::GlobalPos, MemVal::GlobalPos(g)) => g.to_nbt(),
                (Codec::Bool, MemVal::Bool(b)) => Tag::Byte(*b as i8),
                (Codec::Long, MemVal::Long(l)) => Tag::Long(*l),
                (Codec::Int, MemVal::Int(i)) => Tag::Int(*i),
                (Codec::Unit, MemVal::Unit) => Tag::Compound(Compound::new()),
                (Codec::Uuid, MemVal::Uuid(u)) => crate::entity::persist::uuid_tag(u),
                (Codec::GlobalPosSet, MemVal::GlobalPosSet(v)) => Tag::List(mc_nbt::List::Compound(
                    v.iter()
                        .filter_map(|g| match g.to_nbt() {
                            Tag::Compound(c) => Some(c),
                            _ => None,
                        })
                        .collect(),
                )),
                _ => continue,
            };
            let mut e = Compound::new();
            e.insert("value".into(), value);
            if s.ttl != NEVER {
                e.insert("ttl".into(), Tag::Long(s.ttl));
            }
            mems.insert(m.name().into(), Tag::Compound(e));
        }
        let mut c = Compound::new();
        c.insert("memories".into(), Tag::Compound(mems));
        c
    }

    /// vanilla `Brain.Packed` decode into this (registered types only; unknown or
    /// non-serializable keys are skipped, values of the wrong shape too).
    pub fn load(&mut self, brain: &Compound) {
        let Some(Tag::Compound(mems)) = brain.get("memories") else { return };
        for (k, v) in mems {
            let key = mc_registry::qualified(k);
            let Some(m) = Mem::ALL.iter().find(|m| m.name() == key) else { continue };
            let Some(codec) = m.codec() else { continue };
            let Some(e) = v.as_compound() else { continue };
            let Some(raw) = e.get("value") else { continue };
            let val = match codec {
                Codec::GlobalPos => GlobalPos::from_nbt(raw).map(MemVal::GlobalPos),
                Codec::Bool => raw.as_bool().map(MemVal::Bool),
                Codec::Long => raw.as_i64().map(MemVal::Long),
                Codec::Int => raw.as_i32().map(MemVal::Int),
                Codec::Unit => Some(MemVal::Unit),
                Codec::Uuid => crate::entity::persist::uuid_from_tag(raw).map(MemVal::Uuid),
                Codec::GlobalPosSet => match raw {
                    Tag::List(l) => Some(MemVal::GlobalPosSet(l.iter().filter_map(|t| GlobalPos::from_nbt(&t)).collect())),
                    _ => None,
                },
            };
            let Some(val) = val else { continue };
            match e.get("ttl").and_then(|t| t.as_i64()) {
                Some(ttl) => self.set_with_expiry(*m, val, ttl),
                None => self.set(*m, val),
            }
        }
    }

    /// The serializable memories (vanilla `pack()` → `makeBrain(packed)` on refresh).
    pub fn packed(&self) -> Vec<(Mem, MemVal, i64)> {
        let mut out = Vec::new();
        for m in Mem::ALL {
            if m.codec().is_none() {
                continue;
            }
            if let Some(Slot { value: Some(v), ttl }) = &self.slots[*m as usize] {
                out.push((*m, v.clone(), *ttl));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_expire_like_vanilla() {
        let mut m = Memories::default();
        m.set(Mem::HeardBellTime, MemVal::Long(5)); // unregistered: ignored
        assert!(!m.has(Mem::HeardBellTime));
        m.register(Mem::GolemDetectedRecently);
        m.set_with_expiry(Mem::GolemDetectedRecently, MemVal::Bool(true), 2);
        // ttl 2 → 1 → 0 → cleared on the third tick (MemorySlot.tick: expired when ttl <= 0)
        m.tick();
        m.tick();
        assert!(m.has(Mem::GolemDetectedRecently));
        m.tick();
        assert!(!m.has(Mem::GolemDetectedRecently));
        m.register(Mem::NearestLivingEntities);
        m.set(Mem::NearestLivingEntities, MemVal::Entities(vec![]));
        assert!(m.check(Mem::NearestLivingEntities, Cond::Absent), "empty collections erase");
    }

    #[test]
    fn brain_nbt_round_trip() {
        let mut m = Memories::default();
        for x in [Mem::Home, Mem::JobSite, Mem::LastSlept, Mem::GolemDetectedRecently, Mem::WalkTarget] {
            m.register(x);
        }
        m.set(Mem::Home, MemVal::GlobalPos(GlobalPos::new("minecraft:overworld", BlockPos::new(1, -60, 3))));
        m.set(Mem::LastSlept, MemVal::Long(1234));
        m.set_with_expiry(Mem::GolemDetectedRecently, MemVal::Bool(true), 599);
        m.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(BlockPos::new(0, 0, 0), 0.5, 1)));
        let c = m.save();
        let mems = c.get("memories").unwrap().as_compound().unwrap();
        assert!(mems.contains_key("minecraft:home"));
        assert!(!mems.contains_key("minecraft:walk_target"), "non-serializable");
        assert_eq!(mems.get("minecraft:golem_detected_recently").unwrap().as_compound().unwrap().get("ttl"), Some(&Tag::Long(599)));
        let mut n = Memories::default();
        for x in [Mem::Home, Mem::JobSite, Mem::LastSlept, Mem::GolemDetectedRecently] {
            n.register(x);
        }
        n.load(&c);
        assert_eq!(n.global_pos(Mem::Home).unwrap().pos, BlockPos::new(1, -60, 3));
        assert_eq!(n.long(Mem::LastSlept), Some(1234));
        assert_eq!(n.ttl(Mem::GolemDetectedRecently), 599);
    }
}
