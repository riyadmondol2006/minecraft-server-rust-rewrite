//! Management-RPC player actions owned by the combat side (`mcrs:players/effects/*`, `xp`,
//! `spawnpoint`, `kill`) with the semantics of the equivalent vanilla commands, and the
//! `details` values (xp, effects, respawn point, last death).
//!
//! OWNERSHIP: agent A (combat). Called from `game/admin.rs` (one arm each).

use serde_json::{Value, json};

use crate::entity::damage::DamageSource;
use crate::entity::effects::{self, EffectInstance};
use crate::game::Game;

/// `/effect give <p> <effect> [seconds] [amplifier] [hideParticles]` (seconds `None` = the
/// command default, `-1` = infinite).
pub fn give_effect(g: &mut Game, i: usize, effect: &str, seconds: Option<i64>, amplifier: i64, particles: bool) -> Result<(), String> {
    let id = effects::id_of(&mc_registry::qualified(effect)).ok_or_else(|| format!("unknown effect {effect}"))?;
    if !(0..=255).contains(&amplifier) {
        return Err("amplifier must be 0..255".into());
    }
    if let Some(s) = seconds
        && s != -1
        && !(1..=1_000_000).contains(&s)
    {
        return Err("seconds must be 1..1000000 or -1 (infinite)".into());
    }
    let instant = effects::is_instantaneous(id);
    let duration = match seconds {
        Some(-1) => -1,
        Some(s) if instant => s as i32,
        Some(s) => s as i32 * 20,
        None if instant => 1,
        None => 600,
    };
    let li = g.players[i].level;
    let inst = EffectInstance::new(id, duration, amplifier as i32, false, particles, particles);
    let mut ctx = g.ctx(li);
    if !super::add_effect_to(&mut ctx, super::Target::Player(i), inst, None) {
        // vanilla: commands.effect.give.failed
        return Err("Unable to apply this effect (target is either immune to effects, or has something stronger)".into());
    }
    Ok(())
}

/// `/effect clear <p>`; `false` when there was nothing to remove.
pub fn clear_effects(g: &mut Game, i: usize) -> bool {
    super::player::remove_all_effects(&mut g.players[i]) > 0
}

/// `/xp set|add <p> <n> levels|points`
pub fn xp(g: &mut Game, i: usize, set: bool, amount: i64, levels: bool) -> Result<(), String> {
    let amount = amount.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let p = &mut g.players[i];
    match (set, levels) {
        (false, false) => p.give_experience_points(amount),
        (false, true) => p.give_experience_levels(amount),
        (true, true) => {
            if amount < 0 {
                return Err("level must be >= 0".into());
            }
            // vanilla ExperienceCommand.setLevels: setExperienceLevels
            p.experience_level = amount;
            p.last_sent_exp = -1;
        }
        (true, false) => {
            // vanilla setPoints: refused above the points needed for the next level
            let needed = p.xp_needed_for_next_level();
            if amount < 0 || amount > needed {
                return Err(format!("points must be 0..{needed} for level {}", p.experience_level));
            }
            p.experience_progress = amount as f32 / needed as f32;
            p.last_sent_exp = -1;
        }
    }
    Ok(())
}

/// `/spawnpoint <p> <x> <y> <z>` in `dimension` (forced, yaw/pitch 0)
pub fn spawnpoint(g: &mut Game, i: usize, dimension: &str, x: i32, y: i32, z: i32) -> Result<(), String> {
    let d = mc_registry::qualified(dimension);
    if g.level_index(&d).is_none() {
        return Err(format!("unknown dimension {d}"));
    }
    g.players[i].combat.respawn =
        Some(super::RespawnConfig { dimension: d, pos: mc_protocol::types::BlockPos::new(x, y, z), yaw: 0.0, pitch: 0.0, forced: true });
    Ok(())
}

/// `/kill <p>` (LivingEntity.kill: generic_kill for Float.MAX_VALUE)
pub fn kill(g: &mut Game, i: usize) -> Result<(), String> {
    if g.players[i].health <= 0.0 {
        return Err(format!("{} is already dead", g.players[i].profile.name));
    }
    let li = g.players[i].level;
    {
        let mut ctx = g.ctx(li);
        super::player::hurt_player(&mut ctx, i, &DamageSource::of("minecraft:generic_kill"), f32::MAX);
    }
    g.apply_deferred();
    Ok(())
}

/// The combat parts of `mcrs:players/details`.
pub fn details(g: &Game, i: usize) -> Vec<(&'static str, Value)> {
    let p = &g.players[i];
    let st = &p.combat.living;
    let effects: Vec<Value> = st
        .effects
        .list
        .iter()
        .map(|e| json!({ "effect": effects::def(e.effect).name, "amplifier": e.amplifier, "duration": e.duration, "ambient": e.ambient, "particles": e.visible }))
        .collect();
    let spawn = p.combat.respawn.as_ref().map(|r| json!({ "dimension": r.dimension, "x": r.pos.x, "y": r.pos.y, "z": r.pos.z, "yaw": r.yaw, "pitch": r.pitch, "forced": r.forced }));
    let death = p.combat.last_death.as_ref().map(|(d, bp)| json!({ "dimension": d, "x": bp.x, "y": bp.y, "z": bp.z }));
    vec![
        ("xp_level", json!(p.experience_level)),
        ("xp_progress", json!(p.experience_progress)),
        ("xp_total", json!(p.total_experience)),
        ("effects", Value::Array(effects)),
        ("spawn", spawn.unwrap_or(Value::Null)),
        ("last_death", death.unwrap_or(Value::Null)),
        ("max_health", json!(st.max_health())),
        ("absorption", json!(st.absorption)),
        ("air", json!(p.combat.air_supply)),
    ]
}
