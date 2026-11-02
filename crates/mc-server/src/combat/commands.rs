//! Entity commands on agent C's command engine (`command::exec` helpers): vanilla
//! `EffectCommands`, `KillCommand`, `SummonCommand`, `SetSpawnCommand`, `DamageCommand`.
//!
//! OWNERSHIP: agent A (combat). Dispatched from `command/cmds.rs` (one arm each).

use mc_protocol::Component;
use mc_protocol::types::Vec3;

use crate::command::exec::{self, Res, success, t, tr};
use crate::command::reader::CmdError;
use crate::command::source::{CmdSource, Target as CmdTarget};
use crate::command::tree::ParsedContext;
use crate::entity::damage::DamageSource;
use crate::entity::effects::{self, EffectInstance};
use crate::game::Game;

/// The combat target of a command target (the entity's handle in its level).
fn to_target(g: &Game, t: CmdTarget) -> Option<(usize, super::Target)> {
    match t {
        CmdTarget::Player(i) => Some((g.players.get(i)?.level, super::Target::Player(i))),
        CmdTarget::Entity { level, id } => {
            let h = g.levels.get(level)?.entities.handle_of_id(id)?;
            Some((level, super::Target::Entity(h)))
        }
    }
}

fn display_name(g: &Game, t: CmdTarget) -> Component {
    match t {
        CmdTarget::Player(i) => super::player_display_name(&g.players[i]),
        CmdTarget::Entity { level, id } => g
            .levels
            .get(level)
            .and_then(|l| l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)))
            .map(|e| super::display_name_of(&e.base))
            .unwrap_or_else(|| t_("?")),
    }
}

fn t_(s: &str) -> Component {
    Component::text(s)
}

fn is_living(g: &Game, t: CmdTarget) -> bool {
    match t {
        CmdTarget::Player(_) => true,
        CmdTarget::Entity { level, id } => g
            .levels
            .get(level)
            .and_then(|l| l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)))
            .is_some_and(|e| e.base.living.is_some()),
    }
}

/// vanilla MobEffect.getDisplayName
fn effect_name(effect: u8) -> Component {
    let n = effects::def(effect).name;
    Component::translatable(format!("effect.{}", n.replace(':', ".")), vec![])
}

fn effect_arg(c: &ParsedContext) -> Result<u8, CmdError> {
    let id = exec::id(c, "effect")?;
    effects::id_of(&mc_registry::qualified(&id)).ok_or_else(|| tr("argument.resource.not_found", vec![t(id), t("minecraft:mob_effect")]))
}

/// vanilla EffectCommands (`give … [seconds|infinite] [amplifier] [hideParticles]`, `clear`)
pub fn effect(g: &mut Game, c: &ParsedContext, path: &[&'static str], s: &CmdSource) -> Res {
    match path.get(1) {
        Some(&"give") => {
            let targets = exec::entities(g, c, s, "targets")?;
            let effect = effect_arg(c)?;
            let infinite = path.contains(&"infinite");
            let seconds = if infinite {
                Some(-1)
            } else if c.has("seconds") {
                Some(exec::int(c, "seconds")?)
            } else {
                None
            };
            let amplifier = if c.has("amplifier") { exec::int(c, "amplifier")? } else { 0 };
            let particles = if c.has("hideParticles") { !exec::boolean(c, "hideParticles")? } else { true };
            // vanilla computeDurationInTicks
            let instant = effects::is_instantaneous(effect);
            let duration = match seconds {
                Some(v) if instant => v,
                Some(-1) => -1,
                Some(v) => v.saturating_mul(20),
                None if instant => 1,
                None => 600,
            };
            let mut ok = Vec::new();
            for tg in targets {
                if !is_living(g, tg) {
                    continue;
                }
                let Some((li, target)) = to_target(g, tg) else { continue };
                let inst = EffectInstance::new(effect, duration, amplifier, false, particles, particles);
                let mut ctx = g.ctx(li);
                if super::add_effect_to(&mut ctx, target, inst, None) {
                    ok.push(tg);
                }
            }
            if ok.is_empty() {
                return Err(tr("commands.effect.give.failed", vec![]));
            }
            let msg = if ok.len() == 1 {
                Component::translatable(
                    "commands.effect.give.success.single",
                    vec![effect_name(effect), display_name(g, ok[0]), t((duration / 20).to_string())],
                )
            } else {
                Component::translatable(
                    "commands.effect.give.success.multiple",
                    vec![effect_name(effect), t(ok.len().to_string()), t((duration / 20).to_string())],
                )
            };
            success(g, s, msg, true);
            Ok(ok.len() as i32)
        }
        Some(&"clear") => {
            let targets = if c.has("targets") { exec::entities(g, c, s, "targets")? } else { vec![exec::source_entity(s)?] };
            let specific = if c.has("effect") { Some(effect_arg(c)?) } else { None };
            let mut ok = Vec::new();
            for tg in targets {
                if !is_living(g, tg) {
                    continue;
                }
                let Some((li, target)) = to_target(g, tg) else { continue };
                let ctx = g.ctx(li);
                let removed = match (target, specific) {
                    (super::Target::Player(i), Some(e)) => super::player::remove_effect(&mut ctx.players[i], e),
                    (super::Target::Player(i), None) => super::player::remove_all_effects(&mut ctx.players[i]) > 0,
                    (super::Target::Entity(h), sp) => match ctx.level.entities.get_mut(h) {
                        Some(en) => {
                            let Some(st) = en.base.living.as_deref_mut() else { continue };
                            match sp {
                                Some(e) => st.remove_effect(e),
                                None => !st.remove_all_effects().is_empty(),
                            }
                        }
                        None => false,
                    },
                };
                if removed {
                    ok.push(tg);
                }
            }
            let (single, multiple, failed) = match specific {
                Some(_) => (
                    "commands.effect.clear.specific.success.single",
                    "commands.effect.clear.specific.success.multiple",
                    "commands.effect.clear.specific.failed",
                ),
                None => (
                    "commands.effect.clear.everything.success.single",
                    "commands.effect.clear.everything.success.multiple",
                    "commands.effect.clear.everything.failed",
                ),
            };
            if ok.is_empty() {
                return Err(tr(failed, vec![]));
            }
            let mut args = Vec::new();
            if let Some(e) = specific {
                args.push(effect_name(e));
            }
            let msg = if ok.len() == 1 {
                args.push(display_name(g, ok[0]));
                Component::translatable(single, args)
            } else {
                args.push(t(ok.len().to_string()));
                Component::translatable(multiple, args)
            };
            success(g, s, msg, true);
            Ok(ok.len() as i32)
        }
        _ => Err(exec::not_implemented("/effect")),
    }
}

/// vanilla KillCommand (LivingEntity.kill: genericKill for Float.MAX_VALUE; others removed)
pub fn kill(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets = if c.has("targets") { exec::entities(g, c, s, "targets")? } else { vec![exec::source_entity(s)?] };
    let names: Vec<Component> = targets.iter().map(|tg| display_name(g, *tg)).collect();
    for tg in &targets {
        let Some((li, target)) = to_target(g, *tg) else { continue };
        let living = is_living(g, *tg);
        {
            let mut ctx = g.ctx(li);
            if living {
                super::hurt(&mut ctx, target, &DamageSource::of("minecraft:generic_kill"), f32::MAX);
            } else if let super::Target::Entity(h) = target {
                if let Some(e) = ctx.level.entities.get_mut(h) {
                    e.base.removed = Some(crate::entity::RemovalReason::Killed);
                }
                ctx.remove_entity(h);
            }
        }
        g.apply_deferred();
    }
    let msg = if targets.len() == 1 {
        Component::translatable("commands.kill.success.single", vec![names[0].clone()])
    } else {
        Component::translatable("commands.kill.success.multiple", vec![t(targets.len().to_string())])
    };
    success(g, s, msg, true);
    Ok(targets.len() as i32)
}

/// vanilla SummonCommand.createEntity / spawnEntity
pub fn summon(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let name = mc_registry::qualified(&exec::id(c, "entity")?);
    let kind = mc_data::EntityKind::from_name(&name)
        .ok_or_else(|| tr("argument.resource.not_found", vec![t(name.clone()), t("minecraft:entity_type")]))?;
    let pos = if c.has("pos") { exec::vec3(g, c, s, "pos")? } else { s.pos };
    let given_nbt = if c.has("nbt") { Some(exec::compound(c, "nbt")?) } else { None };
    let bp = mc_protocol::types::BlockPos::new(crate::physics::floor(pos.x), crate::physics::floor(pos.y), crate::physics::floor(pos.z));
    // vanilla Level.isInSpawnableBounds: |x|,|z| < 30_000_000 and -20_000_000 < y < 20_000_000
    if !(bp.x.abs() < 30_000_000 && bp.z.abs() < 30_000_000 && bp.y > -20_000_000 && bp.y < 20_000_000) {
        return Err(tr("commands.summon.invalidPosition", vec![]));
    }
    if g.world.difficulty as i32 == 0 && !crate::entity::ai::sensing::allowed_in_peaceful(kind) {
        return Err(tr("commands.summon.failed.peaceful", vec![]));
    }
    if name == "minecraft:player" {
        return Err(tr("commands.summon.failed", vec![]));
    }
    let li = s.level.min(g.levels.len().saturating_sub(1));
    let finalize = given_nbt.is_none();
    let mut nbt = given_nbt.unwrap_or_default();
    nbt.insert("id".into(), mc_nbt::Tag::String(name.clone()));
    let display;
    {
        let mut ctx = g.ctx(li);
        let mut e = if finalize {
            // fresh mob: the constructor state (random yaw) at the position
            match crate::entity::mobs::new_mob(&mut ctx, kind, pos) {
                Some(e) => e,
                None => load_entity(&mut ctx, &nbt, pos).ok_or_else(|| tr("commands.summon.failed", vec![]))?,
            }
        } else {
            load_entity(&mut ctx, &nbt, pos).ok_or_else(|| tr("commands.summon.failed", vec![]))?
        };
        // vanilla: snapTo(pos, entity yRot, entity xRot)
        let (yr, xr) = (e.base.y_rot, e.base.x_rot);
        crate::entity::mobs::snap_to(&mut e.base, pos, yr, xr);
        if finalize && e.logic.mob().is_some() {
            e.logic.finalize_spawn(
                &mut e.base,
                &mut ctx,
                crate::entity::mobs::SpawnReason::Command,
                &mut crate::entity::mobs::GroupData::default(),
            );
        }
        if ctx.level.entities.handle_of_uuid(&e.base.uuid).is_some() {
            return Err(tr("commands.summon.failed.uuid", vec![]));
        }
        display = super::display_name_of(&e.base);
        if ctx.add_fresh_entity(e).is_none() {
            return Err(tr("commands.summon.failed", vec![]));
        }
    }
    g.apply_deferred();
    success(g, s, Component::translatable("commands.summon.success", vec![display]), true);
    Ok(1)
}

/// vanilla EntityType.loadEntityRecursive (no passengers) with a fresh network id.
fn load_entity(ctx: &mut crate::game::ctx::Ctx, nbt: &mc_nbt::Compound, pos: Vec3) -> Option<crate::entity::Entity> {
    let mut c = nbt.clone();
    c.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x, pos.y, pos.z])));
    let id = ctx.ids.allocate();
    let mut e = crate::entity::persist::load(&c, id, rand::random())?;
    if !nbt.contains_key("UUID") {
        e.base.uuid = uuid::Uuid::new_v4();
    }
    Some(e)
}

/// vanilla SetSpawnCommand (`/spawnpoint [targets] [pos] [angle]`)
pub fn spawnpoint(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets = if c.has("targets") { exec::players(g, c, s, "targets")? } else { vec![exec::source_player(s)?] };
    let pos = if c.has("pos") {
        exec::block_pos(g, c, s, "pos")?
    } else {
        mc_protocol::types::BlockPos::new(crate::physics::floor(s.pos.x), crate::physics::floor(s.pos.y), crate::physics::floor(s.pos.z))
    };
    let (pitch, yaw) = if c.has("angle") { exec::rotation(c, s, "angle")? } else { (0.0, 0.0) };
    let dimension = g.levels.get(s.level).map(|l| l.name.clone()).unwrap_or_else(|| "minecraft:overworld".into());
    for &i in &targets {
        g.players[i].combat.respawn = Some(super::RespawnConfig { dimension: dimension.clone(), pos, yaw, pitch, forced: true });
    }
    let coords = vec![
        t(pos.x.to_string()),
        t(pos.y.to_string()),
        t(pos.z.to_string()),
        t(java_float(yaw)),
        t(java_float(pitch)),
        t(dimension.clone()),
    ];
    let msg = if targets.len() == 1 {
        let mut a = coords;
        a.push(super::player_display_name(&g.players[targets[0]]));
        Component::translatable("commands.spawnpoint.success.single", a)
    } else {
        let mut a = coords;
        a.push(t(targets.len().to_string()));
        Component::translatable("commands.spawnpoint.success.multiple", a)
    };
    success(g, s, msg, true);
    Ok(targets.len() as i32)
}

/// vanilla DamageCommand (`/damage <target> <amount> [type] [at <pos> | by <entity> [from <cause>]]`)
pub fn damage(g: &mut Game, c: &ParsedContext, path: &[&'static str], s: &CmdSource) -> Res {
    let tg = exec::entity(g, c, s, "target")?;
    let amount = exec::float(c, "amount")?;
    let ty = if c.has("damageType") { mc_registry::qualified(&exec::id(c, "damageType")?) } else { "minecraft:generic".into() };
    let actor = |g: &Game, t: CmdTarget| -> Option<crate::entity::damage::Actor> {
        match t {
            CmdTarget::Player(i) => Some(super::actor_of_player(&g.players[i])),
            CmdTarget::Entity { level, id } => {
                let l = g.levels.get(level)?;
                l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)).map(|e| super::actor_of_entity(&e.base))
            }
        }
    };
    let src = if path.contains(&"at") {
        let at = exec::vec3(g, c, s, "location")?;
        DamageSource::at(&ty, at)
    } else if path.contains(&"by") {
        let by = exec::entity(g, c, s, "entity")?;
        let direct = actor(g, by).ok_or_else(|| tr("argument.entity.notfound.entity", vec![]))?;
        if path.contains(&"from") {
            let cause = exec::entity(g, c, s, "cause")?;
            DamageSource::indirect(&ty, direct, actor(g, cause))
        } else {
            DamageSource::indirect(&ty, direct, None)
        }
    } else {
        DamageSource::of(&ty)
    };
    let name = display_name(g, tg);
    let Some((li, target)) = to_target(g, tg) else { return Err(tr("argument.entity.notfound.entity", vec![])) };
    let hurt = {
        let mut ctx = g.ctx(li);
        super::hurt(&mut ctx, target, &src, amount)
    };
    g.apply_deferred();
    if !hurt {
        return Err(tr("commands.damage.invulnerable", vec![]));
    }
    success(g, s, Component::translatable("commands.damage.success", vec![t(java_float(amount)), name]), true);
    Ok(1)
}

/// Java `String.valueOf(float)` for the values commands print (integral values keep ".0").
pub fn java_float(v: f32) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1.0e7 { format!("{v:.1}") } else { format!("{v}") }
}
