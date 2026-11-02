//! `/loot` (vanilla `LootCommand`): sources `loot`, `kill`, `mine`, `fish` through the loot
//! engine; targets `give` and `spawn`. `insert` / `replace` need container and equipment APIs
//! and answer "not implemented yet".
//!
//! OWNERSHIP: agent C.

use std::sync::Arc;

use mc_protocol::Component;
use mc_protocol::types::Vec3;

use super::args::Arg;
use super::exec::{self, Res, arg, not_implemented, success, t, tr};
use super::source::{CmdSource, Target};
use super::tree::ParsedContext;
use crate::game::Game;
use crate::item::ItemStack;
use crate::loot::{LootParams, LootTable};
use crate::predicate::entity::DamageSourceSnapshot;

/// The loot table of the `loot` argument (id or inline).
fn table_arg(c: &ParsedContext, name: &str) -> CResult2<(Arc<LootTable>, Option<String>)> {
    let res = crate::item::resources::get();
    match arg(c, name)? {
        Arg::Id(id) => res
            .loot
            .tables
            .get(id)
            .cloned()
            .map(|t| (t, Some(id.clone())))
            .ok_or_else(|| tr("argument.resource_or_id.no_such_element", vec![t(id.clone()), t("minecraft:loot_table")])),
        Arg::Inline(tag) => {
            let tags = crate::predicate::Tags::from_resources(&res);
            let json = crate::item::json_nbt::nbt_to_json(tag);
            crate::loot::parse_table(&json, &tags)
                .map(|t| (Arc::new(t), None))
                .map_err(|m| tr("argument.resource_or_id.failed_to_parse", vec![t(m)]))
        }
        _ => Err(not_implemented("loot table argument")),
    }
}

type CResult2<T> = super::reader::CResult<T>;

/// `[<tool>|mainhand|offhand]` of `mine`/`fish` (vanilla `getSourceHandItem`)
fn tool(g: &Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> CResult2<ItemStack> {
    if c.has("tool") {
        return Ok(super::item_predicate::create_stack(arg(c, "tool")?, 1).unwrap_or_default());
    }
    let hand = if path.contains(&"mainhand") {
        Some(false)
    } else if path.contains(&"offhand") {
        Some(true)
    } else {
        None
    };
    let Some(off) = hand else { return Ok(ItemStack::EMPTY) };
    match exec::source_entity(s)? {
        Target::Player(i) => {
            let p = &g.players[i];
            Ok(if off { p.inventory[crate::game::player::OFFHAND_SLOT].clone() } else { p.held_item().clone() })
        }
        tg => Err(tr("commands.drop.no_held_items", vec![exec::display_name(g, tg)])),
    }
}

fn snapshot(g: &Game, tg: Target) -> Option<crate::predicate::entity::EntitySnapshot> {
    match tg {
        Target::Player(i) => {
            let p = g.players.get(i)?;
            let dim = g.levels.get(p.level).map(|l| l.name.clone()).unwrap_or_default();
            Some(crate::loot::world::player_snapshot(p, &dim))
        }
        Target::Entity { level, id } => {
            let l = g.levels.get(level)?;
            Some(crate::loot::world::entity_snapshot(l.entities.get(l.entities.handle_of_id(id)?)?))
        }
    }
}

/// vanilla `LootCommand` (`loot <target> <source>`)
pub fn loot(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let target = path.get(1).copied().unwrap_or("");
    // the source part starts at the first source literal after the target arguments
    let src_kind = path.iter().skip(2).find(|n| matches!(**n, "loot" | "kill" | "mine" | "fish")).copied().unwrap_or("");
    if matches!(target, "insert" | "replace") {
        return Err(not_implemented(&format!("loot {target} (container / equipment slot access)")));
    }
    let this = s.entity.and_then(|tg| snapshot(g, tg)).map(Arc::new);
    let (items, table_id): (Vec<ItemStack>, Option<String>) = match src_kind {
        "loot" => {
            let (table, id) = table_arg(c, "loot_table")?;
            let params = LootParams { origin: Some(s.pos), this_entity: this, ..Default::default() };
            let mut ctx = g.ctx(s.level);
            // vanilla: the chest-loot source reports without the table id
            let _ = id;
            (crate::loot::world::run_table(&mut ctx, &table, &params, 0), None)
        }
        "fish" => {
            let (table, _) = table_arg(c, "loot_table")?;
            let pos = exec::loaded_block_pos(g, c, s, "pos")?;
            let tool = tool(g, c, path, s)?;
            let params = LootParams {
                origin: Some(Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
                tool: Some(tool),
                this_entity: this,
                ..Default::default()
            };
            let mut ctx = g.ctx(s.level);
            (crate::loot::world::run_table(&mut ctx, &table, &params, 0), None)
        }
        "mine" => {
            let pos = exec::loaded_block_pos(g, c, s, "pos")?;
            let tool = tool(g, c, path, s)?;
            let state = g.levels[s.level].get_block(pos.x, pos.y, pos.z).unwrap_or(mc_data::BlockState::AIR);
            let Some(id) = crate::loot::world::block_loot_table(state) else {
                let name = Component::translatable(format!("block.{}", state.block().name().replace(':', ".")), vec![]);
                return Err(tr("commands.drop.no_loot_table.block", vec![name]));
            };
            let res = crate::item::resources::get();
            let table = res.loot.tables.get(&id).cloned().ok_or_else(|| not_implemented("missing block loot table"))?;
            let be = g.levels[s.level].block_entity(pos).map(|b| (b.type_name().to_owned(), b.save_full()));
            let params = LootParams {
                origin: Some(Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
                block_state: Some(state),
                block_entity: be,
                this_entity: this,
                tool: Some(tool),
                ..Default::default()
            };
            let mut ctx = g.ctx(s.level);
            (crate::loot::world::run_table(&mut ctx, &table, &params, 0), Some(id))
        }
        "kill" => {
            let victim = exec::entity(g, c, s, "target")?;
            let Some(snap) = snapshot(g, victim) else { return Err(tr("argument.entity.notfound.entity", vec![])) };
            let Some(id) = crate::loot::block_tables::entity_loot_table(&snap.type_name) else {
                return Err(tr("commands.drop.no_loot_table.entity", vec![exec::display_name(g, victim)]));
            };
            let res = crate::item::resources::get();
            let table = res.loot.tables.get(&id).cloned().ok_or_else(|| not_implemented("missing entity loot table"))?;
            let killer = this.clone();
            let killer_player = match s.entity {
                Some(Target::Player(_)) => killer.clone(),
                _ => None,
            };
            let params = LootParams {
                origin: Some(s.pos),
                this_entity: Some(Arc::new(snap)),
                attacking_entity: killer.clone(),
                direct_attacking_entity: killer.clone(),
                last_damage_player: killer_player,
                damage_source: Some(DamageSourceSnapshot { damage_type: "minecraft:magic".into(), direct: None, causing: None }),
                ..Default::default()
            };
            let mut ctx = g.ctx(s.level);
            (crate::loot::world::run_table(&mut ctx, &table, &params, 0), Some(id))
        }
        _ => return Err(not_implemented("loot source")),
    };
    let used: Vec<ItemStack> = match target {
        "give" => {
            let ps = exec::players(g, c, s, "players")?;
            let mut used = Vec::new();
            for it in &items {
                for &i in &ps {
                    let mut copy = it.clone();
                    if crate::menu::inventory::add(&mut g.players[i], &mut copy) {
                        used.push(it.clone());
                    }
                }
            }
            for &i in &ps {
                crate::game::inventory::send_slot(&mut g.players[i], 0);
            }
            used
        }
        "spawn" => {
            let pos = exec::vec3(g, c, s, "targetPos")?;
            let mut ctx = g.ctx(s.level);
            for it in &items {
                let mut e = crate::entity::types::item::new_item_entity(&mut ctx, pos, it.clone());
                if let Some(ie) = e.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
                    ie.pickup_delay = 10;
                }
                ctx.add_fresh_entity(e);
            }
            items.clone()
        }
        _ => return Err(not_implemented("loot target")),
    };
    // vanilla CommandResponseTracker.sendFeedback (with the table id for mine/kill)
    let msg = match (used.len(), &table_id) {
        (1, None) => Component::translatable(
            "commands.drop.success.single",
            vec![t(used[0].get_count().to_string()), super::cmds::item_display(&used[0])],
        ),
        (n, None) => Component::translatable("commands.drop.success.multiple", vec![t(n.to_string())]),
        (1, Some(id)) => Component::translatable(
            "commands.drop.success.single_with_table",
            vec![t(used[0].get_count().to_string()), super::cmds::item_display(&used[0]), t(id.clone())],
        ),
        (n, Some(id)) => Component::translatable("commands.drop.success.multiple_with_table", vec![t(n.to_string()), t(id.clone())]),
    };
    success(g, s, msg, false);
    Ok(used.len() as i32)
}
