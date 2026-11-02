//! `/setblock`, `/fill` and `/tick` (vanilla `SetBlockCommand`, `FillCommand`, `TickCommand`)
//! with vanilla block-input semantics (`BlockInput.place`: shape update from neighbours, explicit
//! properties re-applied, block-entity NBT merge; then `ServerLevel.updateNeighboursOnBlockSet`).
//!
//! OWNERSHIP: agent B (block side); wired into `game/commands.rs` (agent C) with one `Def` and
//! one dispatch arm each.
#![allow(clippy::result_large_err)]

use mc_data::{Block, BlockState};
use mc_protocol::Component;
use mc_protocol::types::BlockPos;

use super::{BlockBehaviour, UPDATE_SHAPE_ORDER, behaviour, flags};
use crate::game::Game;
use crate::game::commands::{Source, feedback, reply};
use crate::game::ctx::Ctx;

type R = Result<(), Component>;

fn tr(key: &str, args: Vec<Component>) -> Component {
    Component::translatable(key, args)
}
fn t(s: impl Into<String>) -> Component {
    Component::text(s)
}
fn usage(s: &str) -> Component {
    tr("command.unknown.argument", vec![]).append(t(format!(" (usage: {s})")))
}

/// vanilla `BlockInput`: a state, the properties the command named explicitly and NBT.
#[derive(Clone, Debug)]
pub struct BlockInput {
    pub state: BlockState,
    pub defined: Vec<(String, String)>,
    pub nbt: Option<mc_nbt::Compound>,
}

/// vanilla `BlockPredicateArgument` subset: a block (+ properties, + NBT ignored) or a tag.
#[derive(Clone, Debug)]
pub enum BlockPredicate {
    Block { block: Block, props: Vec<(String, String)> },
    Tag { tag: String, props: Vec<(String, String)> },
}

impl BlockPredicate {
    pub fn test(&self, s: BlockState) -> bool {
        let (ok, props) = match self {
            BlockPredicate::Block { block, props } => (s.block() == *block, props),
            BlockPredicate::Tag { tag, props } => (super::tags::state_has(s, tag), props),
        };
        ok && props.iter().all(|(k, v)| s.get(k) == Some(v.as_str()))
    }
}

/// Split `name[props]{nbt}` into its three parts.
fn split_block_arg(arg: &str) -> Result<(&str, Option<&str>, Option<&str>), Component> {
    let name_end = arg.find(['[', '{']).unwrap_or(arg.len());
    let name = &arg[..name_end];
    let mut rest = &arg[name_end..];
    let mut props = None;
    if rest.starts_with('[') {
        let Some(close) = rest.find(']') else { return Err(tr("argument.block.property.unclosed", vec![])) };
        props = Some(&rest[1..close]);
        rest = &rest[close + 1..];
    }
    let nbt = if rest.starts_with('{') {
        Some(rest)
    } else if rest.is_empty() {
        None
    } else {
        return Err(tr("command.expected.separator", vec![]));
    };
    Ok((name, props, nbt))
}

fn parse_props(block_name: &str, props: Option<&str>) -> Result<Vec<(String, String)>, Component> {
    let mut out = Vec::new();
    let Some(p) = props else { return Ok(out) };
    for kv in p.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((k, v)) = kv.split_once('=') else {
            return Err(tr("argument.block.property.novalue", vec![t(kv.to_owned()), t(block_name.to_owned())]));
        };
        let (k, v) = (k.trim(), v.trim());
        if out.iter().any(|(ok, _): &(String, String)| ok == k) {
            return Err(tr("argument.block.property.duplicate", vec![t(k.to_owned()), t(block_name.to_owned())]));
        }
        out.push((k.to_owned(), v.to_owned()));
    }
    Ok(out)
}

/// vanilla `BlockStateParser.parseForBlock` (no tags).
pub fn parse_block_input(arg: &str) -> Result<BlockInput, Component> {
    let (name, props, nbt) = split_block_arg(arg)?;
    let id = mc_registry::qualified(name);
    let Some(block) = Block::from_name(&id) else { return Err(tr("argument.block.id.invalid", vec![t(id)])) };
    let defined = parse_props(&id, props)?;
    let mut s = block.default_state();
    for (k, v) in &defined {
        match s.with(k, v) {
            Some(n) => s = n,
            None if block.properties().any(|p| p.name == k) => {
                return Err(tr("argument.block.property.invalid", vec![t(id.clone()), t(v.clone()), t(k.clone())]));
            }
            None => return Err(tr("argument.block.property.unknown", vec![t(id.clone()), t(k.clone())])),
        }
    }
    let nbt = match nbt {
        Some(n) => match mc_nbt::parse_snbt(n) {
            Ok(mc_nbt::Tag::Compound(c)) => Some(c),
            Ok(_) | Err(_) => return Err(tr("argument.nbt.invalid", vec![t(n.to_owned())])),
        },
        None => None,
    };
    Ok(BlockInput { state: s, defined, nbt })
}

/// vanilla `BlockPredicateArgument.parse`.
pub fn parse_block_predicate(arg: &str) -> Result<BlockPredicate, Component> {
    let (name, props, _nbt) = split_block_arg(arg)?;
    if let Some(tag) = name.strip_prefix('#') {
        let tag = mc_registry::qualified(tag);
        return Ok(BlockPredicate::Tag { props: parse_props(&tag, props)?, tag });
    }
    let id = mc_registry::qualified(name);
    let Some(block) = Block::from_name(&id) else { return Err(tr("argument.block.id.invalid", vec![t(id)])) };
    Ok(BlockPredicate::Block { block, props: parse_props(&id, props)? })
}

/// Source position / rotation / level of a command source (vanilla `CommandSourceStack`; the
/// console sits at the overworld spawn with rotation 0).
fn source_frame(g: &Game, src: Source) -> ((f64, f64, f64), (f32, f32), usize) {
    match src {
        Source::Player(i) => {
            let p = &g.players[i];
            ((p.pos.x, p.pos.y, p.pos.z), (p.y_rot, p.x_rot), p.level)
        }
        Source::Console => {
            let s = g.world.spawn;
            ((s.0 as f64, s.1 as f64, s.2 as f64), (0.0, 0.0), 0)
        }
    }
}

/// vanilla `BlockPosArgument` (`WorldCoordinates` / `LocalCoordinates`) → block position.
pub fn parse_block_pos(args: &[&str], origin: (f64, f64, f64), rot: (f32, f32)) -> Result<BlockPos, Component> {
    if args.len() < 3 {
        return Err(tr("argument.pos3d.incomplete", vec![]));
    }
    let local = args[..3].iter().filter(|a| a.starts_with('^')).count();
    if local != 0 && local != 3 {
        return Err(tr("argument.pos.mixed", vec![]));
    }
    let num = |s: &str| -> Result<f64, Component> {
        if s.is_empty() { Ok(0.0) } else { s.parse::<f64>().map_err(|_| tr("argument.pos.missing.double", vec![])) }
    };
    if local == 3 {
        // vanilla LocalCoordinates.getPosition (rotation → forward/up/left vectors)
        let (l, u, f) = (num(&args[0][1..])?, num(&args[1][1..])?, num(&args[2][1..])?);
        let (y_rot, x_rot) = rot;
        let y1 = crate::physics::mth_cos(((y_rot + 90.0) * 0.017453292f32) as f64);
        let y2 = crate::physics::mth_sin(((y_rot + 90.0) * 0.017453292f32) as f64);
        let x1 = crate::physics::mth_cos((-x_rot * 0.017453292f32) as f64);
        let x2 = crate::physics::mth_sin((-x_rot * 0.017453292f32) as f64);
        let x3 = crate::physics::mth_cos(((-x_rot + 90.0) * 0.017453292f32) as f64);
        let x4 = crate::physics::mth_sin(((-x_rot + 90.0) * 0.017453292f32) as f64);
        let fwd = ((y1 * x1) as f64, x2 as f64, (y2 * x1) as f64);
        let up = ((y1 * x3) as f64, x4 as f64, (y2 * x3) as f64);
        // left = forward × up, negated (vanilla: forward.cross(up).scale(-1))
        let left = (-(fwd.1 * up.2 - fwd.2 * up.1), -(fwd.2 * up.0 - fwd.0 * up.2), -(fwd.0 * up.1 - fwd.1 * up.0));
        let x = origin.0 + fwd.0 * f + up.0 * u + left.0 * l;
        let y = origin.1 + fwd.1 * f + up.1 * u + left.1 * l;
        let z = origin.2 + fwd.2 * f + up.2 * u + left.2 * l;
        return Ok(BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32));
    }
    let coord = |s: &str, o: f64| -> Result<i32, Component> {
        if let Some(r) = s.strip_prefix('~') {
            Ok((o + num(r)?).floor() as i32)
        } else {
            s.parse::<i32>().map_err(|_| tr("argument.pos.missing.int", vec![]))
        }
    };
    Ok(BlockPos::new(coord(args[0], origin.0)?, coord(args[1], origin.1)?, coord(args[2], origin.2)?))
}

/// vanilla `BlockPosArgument.getLoadedBlockPos`
fn loaded_pos(ctx: &Ctx, pos: BlockPos) -> Result<BlockPos, Component> {
    if !ctx.is_loaded(pos) {
        return Err(tr("argument.pos.unloaded", vec![]));
    }
    if !ctx.inside_build_height(pos.y) || !(-30_000_000..30_000_000).contains(&pos.x) || !(-30_000_000..30_000_000).contains(&pos.z) {
        return Err(tr("argument.pos.outofworld", vec![]));
    }
    Ok(pos)
}

/// vanilla `Block.updateFromNeighbourShapes(state, level, pos)`
pub fn update_from_neighbour_shapes(ctx: &mut Ctx, state: BlockState, pos: BlockPos) -> BlockState {
    let mut s = state;
    for d in UPDATE_SHAPE_ORDER {
        let n = pos.relative(d);
        let ns = ctx.block_state(n);
        s = behaviour(s.block()).update_shape(s, ctx, pos, d, n, ns);
    }
    s
}

impl BlockInput {
    /// vanilla `BlockInput.overwriteWithDefinedProperties`
    fn overwrite_with_defined(&self, state: BlockState) -> BlockState {
        if state == self.state {
            return state;
        }
        let mut s = state;
        for (k, v) in &self.defined {
            if let Some(n) = s.with(k, v) {
                s = n;
            }
        }
        s
    }
    /// vanilla `BlockInput.place(level, pos, updateFlags)`
    pub fn place(&self, ctx: &mut Ctx, pos: BlockPos, update: i32) -> bool {
        let mut state =
            if update & flags::UPDATE_KNOWN_SHAPE != 0 { self.state } else { update_from_neighbour_shapes(ctx, self.state, pos) };
        if state.is_air() {
            state = self.state;
        }
        let state = self.overwrite_with_defined(state);
        let mut affected = ctx.set_block(pos, state, update);
        if let Some(tag) = &self.nbt
            && ctx.level.block_entity(pos).is_some()
            && crate::block_entity::load_with_components(ctx, pos, tag)
        {
            affected = true;
            ctx.level.block_changed(pos);
        }
        affected
    }
}

/// vanilla `ServerLevel.updateNeighboursOnBlockSet(pos, oldState)`
pub fn update_neighbours_on_block_set(ctx: &mut Ctx, pos: BlockPos, old: BlockState) {
    let state = ctx.block_state(pos);
    let new_block = state.block();
    if old.block() != new_block {
        behaviour(old.block()).affect_neighbors_after_removal(old, ctx, pos, false);
    }
    ctx.update_neighbors_at(pos, new_block);
    if behaviour(new_block).has_analog_output_signal(state) {
        ctx.update_neighbour_for_output_signal(pos, new_block);
    }
}

/// `/setblock <pos> <block> [destroy|keep|replace|strict]`
pub fn setblock(g: &mut Game, src: Source, args: &[&str]) -> R {
    const U: &str = "/setblock <pos> <block> [destroy|keep|replace|strict]";
    if args.len() < 4 {
        return Err(usage(U));
    }
    let (origin, rot, li) = source_frame(g, src);
    let pos = parse_block_pos(&args[..3], origin, rot)?;
    let input = parse_block_input(args[3])?;
    let mode = args.get(4).copied().unwrap_or("replace");
    if args.len() > 5 || !["destroy", "keep", "replace", "strict"].contains(&mode) {
        return Err(usage(U));
    }
    {
        let mut ctx = g.ctx(li);
        let pos = loaded_pos(&ctx, pos)?;
        let strict = mode == "strict";
        if mode == "keep" && !ctx.block_state(pos).is_air() {
            return Err(tr("commands.setblock.failed", vec![]));
        }
        let place_needed = if mode == "destroy" {
            ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
            !(input.state.is_air() && ctx.block_state(pos).is_air())
        } else {
            true
        };
        let old = ctx.block_state(pos);
        if place_needed {
            let fl = flags::UPDATE_CLIENTS
                | if strict { flags::UPDATE_SKIP_ALL_SIDEEFFECTS } else { flags::UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS };
            if !input.place(&mut ctx, pos, fl) {
                return Err(tr("commands.setblock.failed", vec![]));
            }
        }
        if !strict {
            update_neighbours_on_block_set(&mut ctx, pos, old);
        }
    }
    feedback(g, src, tr("commands.setblock.success", vec![t(pos.x.to_string()), t(pos.y.to_string()), t(pos.z.to_string())]), true);
    Ok(())
}

/// `/fill <from> <to> <block> [replace [<filter>]|keep|outline|hollow|destroy|strict]`
pub fn fill(g: &mut Game, src: Source, args: &[&str]) -> R {
    const U: &str = "/fill <from> <to> <block> [replace [<filter>]|keep|outline|hollow|destroy|strict]";
    if args.len() < 7 {
        return Err(usage(U));
    }
    let (origin, rot, li) = source_frame(g, src);
    let a = parse_block_pos(&args[..3], origin, rot)?;
    let b = parse_block_pos(&args[3..6], origin, rot)?;
    let input = parse_block_input(args[6])?;
    let mode = args.get(7).copied().unwrap_or("replace");
    let mut filter: Option<BlockPredicate> = None;
    let mut keep = false;
    match mode {
        "replace" => {
            if let Some(f) = args.get(8) {
                filter = Some(parse_block_predicate(f)?);
            }
            if args.len() > 9 {
                return Err(usage(U));
            }
        }
        "keep" => keep = true,
        "outline" | "hollow" | "destroy" | "strict" => {}
        _ => return Err(usage(U)),
    }
    if mode != "replace" && args.len() > 8 {
        return Err(usage(U));
    }
    let (min, max) = (BlockPos::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)), BlockPos::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)));
    let count = {
        let mut ctx = g.ctx(li);
        loaded_pos(&ctx, a)?;
        loaded_pos(&ctx, b)?;
        let area = (max.x - min.x + 1) as i64 * (max.y - min.y + 1) as i64 * (max.z - min.z + 1) as i64;
        let limit = ctx.rule_int("minecraft:max_block_modifications");
        if area > limit as i64 {
            return Err(tr("commands.fill.toobig", vec![t(limit.to_string()), t(area.to_string())]));
        }
        let strict = mode == "strict";
        let fl =
            flags::UPDATE_CLIENTS | if strict { flags::UPDATE_SKIP_ALL_SIDEEFFECTS } else { flags::UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS };
        let hollow_core = BlockInput { state: BlockState::AIR, defined: Vec::new(), nbt: None };
        let mut updated: Vec<(BlockPos, BlockState)> = Vec::new();
        let mut count = 0;
        // vanilla BlockPos.betweenClosed: x fastest, then y, then z
        for z in min.z..=max.z {
            for y in min.y..=max.y {
                for x in min.x..=max.x {
                    let pos = BlockPos::new(x, y, z);
                    let here = ctx.block_state(pos);
                    if let Some(f) = &filter
                        && !f.test(here)
                    {
                        continue;
                    }
                    if keep && !here.is_air() {
                        continue;
                    }
                    let old = here;
                    let affected = mode == "destroy" && ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
                    let edge = x == min.x || x == max.x || y == min.y || y == max.y || z == min.z || z == max.z;
                    let block = match mode {
                        "outline" if !edge => None,
                        "hollow" if !edge => Some(&hollow_core),
                        _ => Some(&input),
                    };
                    match block {
                        None => {
                            if affected {
                                count += 1;
                            }
                        }
                        Some(bi) => {
                            if !bi.place(&mut ctx, pos, fl) {
                                if affected {
                                    count += 1;
                                }
                            } else {
                                if !strict {
                                    updated.push((pos, old));
                                }
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
        for (pos, old) in updated {
            update_neighbours_on_block_set(&mut ctx, pos, old);
        }
        count
    };
    if count == 0 {
        return Err(tr("commands.fill.failed", vec![]));
    }
    feedback(g, src, tr("commands.fill.success", vec![t(count.to_string())]), true);
    Ok(())
}

fn ms1(nanos: f64) -> String {
    format!("{:.1}", (nanos / 1_000_000.0) as f32)
}

/// vanilla `TimeArgument` (ticks, `t`, `s` ×20, `d` ×24000; minimum 1)
fn parse_time(s: &str) -> Result<i32, Component> {
    let (num, mul) = match s.chars().last() {
        Some('t') => (&s[..s.len() - 1], 1.0),
        Some('s') => (&s[..s.len() - 1], 20.0),
        Some('d') => (&s[..s.len() - 1], 24000.0),
        _ => (s, 1.0),
    };
    let v: f32 = num.parse().map_err(|_| tr("argument.time.invalid_unit", vec![]))?;
    let ticks = (v * mul as f32).round() as i32;
    if ticks < 1 {
        return Err(tr("argument.time.tick_count_too_low", vec![t("1"), t(ticks.to_string())]));
    }
    Ok(ticks)
}

/// `/tick query|rate <rate>|step [<time>|stop]|sprint <time>|sprint stop|freeze|unfreeze`
pub fn tick(g: &mut Game, src: Source, args: &[&str]) -> R {
    const U: &str = "/tick query|rate <rate>|step [<time>|stop]|sprint <time>|sprint stop|freeze|unfreeze";
    match args {
        ["query"] => {
            let hist = g.shared.metrics.mspt_history(100);
            let avg_ns = if hist.is_empty() { 0.0 } else { hist.iter().sum::<f64>() / hist.len() as f64 * 1e6 };
            let m = &g.world.tick_rate;
            let rate = format!("{:.1}", m.tickrate);
            let busy = ms1(avg_ns);
            if m.is_sprinting() {
                feedback(g, src, tr("commands.tick.status.sprinting", vec![]), false);
                feedback(g, src, tr("commands.tick.query.rate.sprinting", vec![t(rate), t(busy)]), false);
            } else {
                let status = if m.is_frozen {
                    "commands.tick.status.frozen"
                } else if (m.nanoseconds_per_tick as f64) < avg_ns {
                    "commands.tick.status.lagging"
                } else {
                    "commands.tick.status.running"
                };
                let target = ms1(m.nanoseconds_per_tick as f64);
                feedback(g, src, tr(status, vec![]), false);
                feedback(g, src, tr("commands.tick.query.rate.running", vec![t(rate), t(busy), t(target)]), false);
            }
            let mut samples: Vec<f64> = hist.iter().map(|ms| ms * 1e6).collect();
            samples.sort_by(f64::total_cmp);
            if !samples.is_empty() {
                let n = samples.len();
                let (p50, p95, p99) = (samples[n / 2], samples[(n as f64 * 0.95) as usize], samples[(n as f64 * 0.99) as usize]);
                feedback(
                    g,
                    src,
                    tr("commands.tick.query.percentiles", vec![t(ms1(p50)), t(ms1(p95)), t(ms1(p99)), t(n.to_string())]),
                    false,
                );
            }
            Ok(())
        }
        ["rate", r] => {
            let rate: f32 = r.parse().map_err(|_| tr("parsing.float.invalid", vec![t(r.to_string())]))?;
            if !(1.0..=10000.0).contains(&rate) {
                return Err(tr("argument.float.low", vec![t("1.0"), t(r.to_string())]));
            }
            g.world.tick_rate.set_tick_rate(rate);
            let p = g.world.tick_rate.state_packet();
            g.broadcast(&p);
            feedback(g, src, tr("commands.tick.rate.success", vec![t(format!("{rate:.1}"))]), true);
            Ok(())
        }
        ["step"] | ["step", _] if args.get(1) != Some(&"stop") => {
            let n = match args.get(1) {
                Some(s) => parse_time(s)?,
                None => 1,
            };
            if !g.world.tick_rate.step_game_if_paused(n) {
                return Err(tr("commands.tick.step.fail", vec![]));
            }
            let p = g.world.tick_rate.step_packet();
            g.broadcast(&p);
            feedback(g, src, tr("commands.tick.step.success", vec![t(n.to_string())]), true);
            Ok(())
        }
        ["step", "stop"] => {
            if !g.world.tick_rate.stop_stepping() {
                return Err(tr("commands.tick.step.stop.fail", vec![]));
            }
            let p = g.world.tick_rate.step_packet();
            g.broadcast(&p);
            feedback(g, src, tr("commands.tick.step.stop.success", vec![]), true);
            Ok(())
        }
        ["sprint", "stop"] => {
            if g.world.tick_rate.remaining_sprint_ticks <= 0 {
                return Err(tr("commands.tick.sprint.stop.fail", vec![]));
            }
            let (tps, mspt) = g.world.tick_rate.finish_tick_sprint();
            sprint_finished(g, tps, mspt);
            feedback(g, src, tr("commands.tick.sprint.stop.success", vec![]), true);
            Ok(())
        }
        ["sprint", time] => {
            let n = parse_time(time)?;
            let interrupted = g.world.tick_rate.request_game_to_sprint(n);
            let p = g.world.tick_rate.state_packet();
            g.broadcast(&p);
            if interrupted {
                feedback(g, src, tr("commands.tick.sprint.stop.success", vec![]), true);
            }
            feedback(g, src, tr("commands.tick.status.sprinting", vec![]), true);
            Ok(())
        }
        ["freeze"] | ["unfreeze"] => {
            let freeze = args[0] == "freeze";
            if freeze {
                if g.world.tick_rate.is_sprinting() {
                    let (tps, mspt) = g.world.tick_rate.finish_tick_sprint();
                    sprint_finished(g, tps, mspt);
                }
                if g.world.tick_rate.is_stepping_forward() {
                    g.world.tick_rate.stop_stepping();
                    let p = g.world.tick_rate.step_packet();
                    g.broadcast(&p);
                }
            }
            g.world.tick_rate.is_frozen = freeze;
            let p = g.world.tick_rate.state_packet();
            g.broadcast(&p);
            feedback(g, src, tr(if freeze { "commands.tick.status.frozen" } else { "commands.tick.status.running" }, vec![]), true);
            Ok(())
        }
        _ => Err(usage(U)),
    }
}

/// vanilla `ServerTickRateManager.finishTickSprint` report + `setFrozen(previousIsFrozen)`
/// broadcast. Returns false (the sprint is over).
pub fn sprint_finished(g: &mut Game, tps: i32, mspt: String) -> bool {
    let p = g.world.tick_rate.state_packet();
    g.broadcast(&p);
    feedback(g, Source::Console, tr("commands.tick.sprint.report", vec![t(tps.to_string()), t(mspt)]), true);
    false
}

/// Report helper for callers outside a command (keeps `reply` imported for symmetry).
pub fn tell(g: &Game, src: Source, c: Component) {
    reply(g, src, c);
}

/// Behaviour check used by tests: a block state's behaviour class name.
pub fn class_of(s: BlockState) -> &'static str {
    let b: &dyn BlockBehaviour = behaviour(s.block());
    b.class_name()
}
