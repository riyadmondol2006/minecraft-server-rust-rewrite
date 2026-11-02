//! Entity death loot: vanilla `LivingEntity.dropFromLootTable` through agent C's loot engine
//! (`crate::loot::world::entity_drops`) with snapshots of the victim and the killer.
//!
//! OWNERSHIP: agent A (combat).

use crate::entity::damage::{Actor, DamageSource};
use crate::entity::{EntityBase, EntityLogic};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::loot::world::{self as lw, DeathContext};
use crate::predicate::entity::{DamageSourceSnapshot, EntitySnapshot};

/// Snapshot of an actor (player or stored entity) for loot conditions.
fn actor_snapshot(ctx: &Ctx, a: &Actor) -> Option<EntitySnapshot> {
    if a.is_player {
        let p = ctx.players.iter().find(|p| p.entity_id == a.id)?;
        return Some(lw::player_snapshot(p, &ctx.level.name));
    }
    let h = ctx.level.entities.handle_of_id(a.id)?;
    ctx.level.entities.get(h).map(lw::entity_snapshot)
}

/// vanilla LivingEntity.dropFromLootTable(level, source, playerKilled)
pub fn entity_loot<L: EntityLogic + ?Sized>(ctx: &mut Ctx, e: &EntityBase, logic: &L, table: &str, src: &DamageSource) -> Vec<ItemStack> {
    let type_name = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32).unwrap_or("minecraft:pig");
    let nbt = crate::entity::persist::save_parts(e, logic).unwrap_or_default();
    let mut victim = lw::snapshot_from_nbt(type_name, nbt, e.pos);
    victim.uuid = e.uuid;
    victim.delta = e.delta;
    victim.fall_distance = e.fall_distance;
    victim.on_ground = e.on_ground;
    victim.on_fire = e.remaining_fire_ticks > 0;
    victim.tick_count = e.tick_count;
    if let Some(l) = victim.living.as_mut() {
        l.is_baby = crate::entity::mobs::is_baby_data(e);
    }
    let damage = DamageSourceSnapshot {
        damage_type: src.ty.name.clone(),
        direct: src.direct.as_ref().and_then(|a| actor_snapshot(ctx, a)).map(Box::new),
        causing: src.causing.as_ref().and_then(|a| actor_snapshot(ctx, a)).map(Box::new),
    };
    // vanilla: lastHurtByPlayer (within its memory time) and its luck
    let st = e.living.as_deref();
    let killer = st
        .filter(|s| s.last_hurt_by_player_memory_time > 0)
        .and_then(|s| s.last_hurt_by_player)
        .and_then(|u| ctx.players.iter().position(|p| p.profile.id == u));
    let (last_damage_player, luck) = match killer {
        Some(i) => {
            let p = &ctx.players[i];
            (Some(lw::player_snapshot(p, &ctx.level.name)), p.combat.living.attributes.value(crate::entity::attributes::attr::LUCK) as f32)
        }
        None => (None, 0.0),
    };
    let seed = e.raw.get("DeathLootTableSeed").and_then(|v| v.as_i64()).unwrap_or(0);
    lw::entity_drops(ctx, victim, table, seed, DeathContext { damage, last_damage_player, luck })
}

/// vanilla EntityType.getDefaultLootTable / Mob `DeathLootTable` override
pub fn default_table(e: &EntityBase) -> Option<String> {
    if let Some(t) = e.raw.get("DeathLootTable").and_then(|v| v.as_str()) {
        return Some(mc_registry::qualified(t));
    }
    let name = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32)?;
    crate::loot::block_tables::entity_loot_table(name)
}
