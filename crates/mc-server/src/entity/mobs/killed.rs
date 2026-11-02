//! vanilla `Entity.killedEntity(level, victim, source)`: the killer's hook run from
//! `LivingEntity.die`; its result decides whether the victim drops its death loot.
//!
//! A mob that kills in melee is mid-tick (taken out of the entity store), so the attacking mob
//! registers itself around its attack ([`begin`] / [`end`]) and lends its entity random.
//!
//! OWNERSHIP: agent A2.

use std::any::Any;
use std::cell::RefCell;

use mc_data::EntityKind;
use mc_protocol::types::BlockPos;
use mc_worldgen::random::LegacyRandom;

use crate::entity::EntityBase;
use crate::game::ctx::Ctx;

/// The attacking mob (mid-tick) as `killedEntity` needs it.
pub struct Killer {
    pub id: i32,
    pub kind: EntityKind,
    pub random: LegacyRandom,
    pub silent: bool,
    pub pos: BlockPos,
    used: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Killer>> = const { RefCell::new(None) };
}

/// The mob `e` is about to attack (its random is lent to `killedEntity`).
pub fn begin(e: &EntityBase) {
    let Some(st) = e.living.as_deref() else { return };
    let k = Killer {
        id: e.id,
        kind: e.kind,
        random: st.random.clone(),
        silent: e.data.bool(crate::entity::data::base::SILENT),
        pos: e.block_position(),
        used: false,
    };
    ACTIVE.with(|a| *a.borrow_mut() = Some(k));
}

/// The attack is over: take the random back if `killedEntity` drew from it.
pub fn end(e: &mut EntityBase) {
    let Some(k) = ACTIVE.with(|a| a.borrow_mut().take()) else { return };
    if k.used
        && k.id == e.id
        && let Some(st) = e.living.as_deref_mut()
    {
        st.random = k.random;
    }
}

/// Run `f` with the killer's entity random (the lent one when it is mid-tick).
pub fn with_killer_random<R>(ctx: &mut Ctx, killer: i32, f: impl FnOnce(&mut LegacyRandom) -> R) -> Option<R> {
    let mut f = Some(f);
    let lent = ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        match a.as_mut() {
            Some(k) if k.id == killer => {
                k.used = true;
                Some((f.take().expect("once"))(&mut k.random))
            }
            _ => None,
        }
    });
    if lent.is_some() {
        return lent;
    }
    let h = ctx.level.entities.handle_of_id(killer)?;
    let x = ctx.level.entities.get_mut(h)?;
    let st = x.base.living.as_deref_mut()?;
    Some((f.take()?)(&mut st.random))
}

/// (kind, silent, block position) of the killer entity
fn killer_info(ctx: &Ctx, killer: i32) -> Option<(EntityKind, bool, BlockPos)> {
    let lent = ACTIVE.with(|a| a.borrow().as_ref().filter(|k| k.id == killer).map(|k| (k.kind, k.silent, k.pos)));
    if lent.is_some() {
        return lent;
    }
    let h = ctx.level.entities.handle_of_id(killer)?;
    let x = ctx.level.entities.get(h)?;
    Some((x.base.kind, x.base.data.bool(crate::entity::data::base::SILENT), x.base.block_position()))
}

/// vanilla `killer.killedEntity(level, victim, source)`: whether the victim drops its loot.
pub fn killed_entity(ctx: &mut Ctx, killer: i32, victim: &mut EntityBase, victim_logic: &mut dyn Any) -> bool {
    // vanilla Player.killedEntity: the `minecraft:killed` statistic
    if let Some(i) = ctx.players.iter().position(|p| p.entity_id == killer && p.level == ctx.li && !p.removed) {
        if let Some(name) = mc_data::registries::ENTITY_TYPE.name_of(victim.kind.0 as u32) {
            crate::advancement::stats::award(ctx, i, "minecraft:killed", name, 1);
        }
        return true;
    }
    let Some((kind, silent, pos)) = killer_info(ctx, killer) else { return true };
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
    if super::ZOMBIES.contains(&name) {
        return super::zombie::zombie_killed_entity(ctx, killer, silent, pos, victim, victim_logic);
    }
    true
}
