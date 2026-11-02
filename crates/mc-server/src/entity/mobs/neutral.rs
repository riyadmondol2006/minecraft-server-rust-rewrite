//! vanilla `NeutralMob` (persistent anger: end time + target UUID) and
//! `ResetUniversalAngerTargetGoal`.
//!
//! OWNERSHIP: agent A2.

use mc_nbt::{Compound, Tag};
use uuid::Uuid;

use crate::entity::ai::goal::Goal;
use crate::entity::ai::{MobLike, sensing, set_target};
use crate::entity::EntityBase;
use crate::game::ctx::Ctx;

pub const KEYS: &[&str] = &["anger_end_time", "angry_at", "AngerTime"];

/// vanilla `NeutralMob` state
#[derive(Clone, Debug)]
pub struct Anger {
    /// vanilla persistentAngerEndTime (`-1` = none)
    pub end_time: i64,
    /// vanilla persistentAngerTarget
    pub target: Option<Uuid>,
    /// legacy `AngerTime` (relative) waiting for the level clock
    pending_relative: Option<i32>,
    /// the loaded `angry_at` still has to become the mob's target (vanilla does it in
    /// `readPersistentAngerSaveData` with the level at hand)
    pending_target: bool,
}

impl Default for Anger {
    fn default() -> Self {
        Anger { end_time: -1, target: None, pending_relative: None, pending_target: false }
    }
}

/// Network id → UUID of a player or entity in the level.
pub fn uuid_of(ctx: &Ctx, id: i32) -> Option<Uuid> {
    if let Some(p) = ctx.players.iter().find(|p| p.entity_id == id && p.level == ctx.li && !p.removed) {
        return Some(p.profile.id);
    }
    let h = ctx.level.entities.handle_of_id(id)?;
    ctx.level.entities.get(h).map(|x| x.base.uuid)
}

/// UUID → network id of a living player or entity in the level (vanilla
/// `EntityReference.getLivingEntity`).
pub fn id_of(ctx: &Ctx, u: Uuid) -> Option<i32> {
    if let Some(p) = ctx.players.iter().find(|p| p.profile.id == u && p.level == ctx.li && !p.removed) {
        return Some(p.entity_id);
    }
    let h = ctx.level.entities.handle_of_uuid(&u)?;
    let x = ctx.level.entities.get(h)?;
    x.base.living.is_some().then_some(x.base.id)
}

impl Anger {
    pub fn save(&self, out: &mut Compound) {
        out.insert("anger_end_time".into(), Tag::Long(self.end_time));
        match &self.target {
            Some(u) => {
                out.insert("angry_at".into(), crate::entity::persist::uuid_tag(u));
            }
            None => {
                out.shift_remove("angry_at");
            }
        }
    }
    pub fn load(&mut self, c: &Compound) {
        match c.get("anger_end_time") {
            Some(Tag::Long(v)) => self.end_time = *v,
            _ => match c.get("AngerTime").and_then(|t| t.as_i32()) {
                Some(rel) => self.pending_relative = Some(rel),
                None => self.end_time = -1,
            },
        }
        self.target = c.get("angry_at").and_then(crate::entity::persist::uuid_from_tag);
        self.pending_target = true;
    }
    /// Resolve load-time state that needs the level (first tick).
    pub fn resolve_loaded<M: MobLike>(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if let Some(rel) = self.pending_relative.take() {
            self.end_time = ctx.game_time() + rel as i64;
        }
        if std::mem::take(&mut self.pending_target) {
            let t = self.target.and_then(|u| id_of(ctx, u));
            m.ai_mut().target = None;
            set_target(m, e, ctx, t);
            return true;
        }
        false
    }
    /// vanilla setTimeToRemainAngry
    pub fn set_time_to_remain_angry(&mut self, ctx: &Ctx, ticks: i64) {
        self.end_time = ctx.game_time() + ticks;
    }
    /// vanilla isAngry
    pub fn is_angry(&self, ctx: &Ctx) -> bool {
        self.end_time > 0 && self.end_time - ctx.game_time() > 0
    }
    /// vanilla isAngryAtAllPlayers
    pub fn is_angry_at_all_players(&self, ctx: &Ctx) -> bool {
        ctx.rule_bool("minecraft:universal_anger") && self.is_angry(ctx) && self.target.is_none()
    }
    /// vanilla isAngryAt (after the mob's `canAttack` check)
    pub fn is_angry_at(&self, ctx: &Ctx, t: &sensing::TargetInfo) -> bool {
        if is_valid_player_target(ctx, t) && self.is_angry_at_all_players(ctx) {
            return true;
        }
        self.target.is_some_and(|u| uuid_of(ctx, t.id) == Some(u))
    }
}

/// vanilla NeutralMob.isValidPlayerTarget
pub fn is_valid_player_target(ctx: &Ctx, t: &sensing::TargetInfo) -> bool {
    t.is_player() && !t.creative && !t.spectator && ctx.world.difficulty as i32 != 0
}

/// A NeutralMob: the anger state and its anger timer range.
pub trait NeutralMob: MobLike {
    fn anger(&mut self) -> &mut Anger;
    fn anger_ref(&self) -> &Anger;
    /// vanilla startPersistentAngerTimer (the type's anger time range)
    fn start_persistent_anger_timer(&mut self, e: &mut EntityBase, ctx: &Ctx);
}

/// vanilla `UniformInt.sample` (`randomBetweenInclusive`)
pub fn sample_uniform(r: &mut mc_worldgen::random::LegacyRandom, lo: i32, hi: i32) -> i32 {
    r.next_int_bound(hi - lo + 1) + lo
}

/// vanilla stopBeingAngry
pub fn stop_being_angry<M: NeutralMob>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    e.liv().last_hurt_by_mob = None;
    m.anger().target = None;
    set_target(m, e, ctx, None);
    m.anger().end_time = -1;
}

/// vanilla forgetCurrentTargetAndRefreshUniversalAnger
pub fn forget_current_target_and_refresh_universal_anger<M: NeutralMob>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    stop_being_angry(m, e, ctx);
    m.start_persistent_anger_timer(e, ctx);
}

/// vanilla updatePersistentAnger(level, stayAngryIfTargetPresent)
pub fn update_persistent_anger<M: NeutralMob>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx, stay: bool) {
    let previous = m.ai().target;
    let anger_target = m.anger_ref().target;
    if let Some(prev) = previous
        && let Some(info) = sensing::info(ctx, prev)
        && info.health <= 0.0
        && anger_target.is_some_and(|u| uuid_of(ctx, prev) == Some(u))
        && !info.is_player()
    {
        stop_being_angry(m, e, ctx);
        return;
    }
    let target = crate::entity::ai::get_target(m.ai(), ctx);
    if let Some(t) = target {
        let tu = uuid_of(ctx, t);
        let new_target = anger_target.is_none() || anger_target != tu;
        if new_target {
            m.anger().target = tu;
        }
        if new_target || stay {
            m.start_persistent_anger_timer(e, ctx);
        }
    }
    // vanilla re-reads nothing here: `persistentAngerTarget` is the value from the top
    if anger_target.is_some() && !m.anger_ref().is_angry(ctx) {
        let valid_player = target.and_then(|t| sensing::info(ctx, t)).is_some_and(|i| is_valid_player_target(ctx, &i));
        if target.is_none() || !valid_player || !stay {
            stop_being_angry(m, e, ctx);
        }
    }
    if let Some(u) = anger_target
        && let Some(p) = ctx.players.iter().find(|p| p.profile.id == u && p.level == ctx.li && !p.removed)
        && (p.is_creative() || p.is_spectator() || ctx.world.difficulty as i32 == 0)
    {
        stop_being_angry(m, e, ctx);
    }
}

/// vanilla `ResetUniversalAngerTargetGoal` (alerting others of the same type is not used by the
/// implemented mobs and is not ported).
pub struct ResetUniversalAngerTargetGoal {
    last_hurt_by_player_timestamp: i32,
}

impl ResetUniversalAngerTargetGoal {
    pub fn new() -> Box<Self> {
        Box::new(ResetUniversalAngerTargetGoal { last_hurt_by_player_timestamp: 0 })
    }
}

impl<M: NeutralMob> Goal<M> for ResetUniversalAngerTargetGoal {
    fn flags(&self) -> u8 {
        0
    }
    fn can_use(&mut self, _m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !ctx.rule_bool("minecraft:universal_anger") {
            return false;
        }
        let st = e.liv();
        let Some((id, _)) = st.last_hurt_by_mob else { return false };
        let ts = st.last_hurt_by_mob_timestamp;
        ctx.players.iter().any(|p| p.entity_id == id) && ts > self.last_hurt_by_player_timestamp
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        self.last_hurt_by_player_timestamp = e.liv().last_hurt_by_mob_timestamp;
        forget_current_target_and_refresh_universal_anger(m, e, ctx);
    }
    fn name(&self) -> &'static str {
        "reset_universal_anger_target"
    }
}
