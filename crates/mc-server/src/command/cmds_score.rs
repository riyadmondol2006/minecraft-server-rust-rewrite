//! `/scoreboard`, `/team`, `/trigger` (vanilla `ScoreboardCommand`, `TeamCommand`,
//! `TriggerCommand`). The scoreboard is server-side state saved in `data/scoreboard.dat`; the
//! scoreboard/team packets are not in mc-protocol yet, so clients do not display it.
//!
//! OWNERSHIP: agent C.

use mc_nbt::Tag;
use mc_protocol::Component;

use super::args::Arg;
use super::exec::{Res, arg, int, not_implemented, source_player, string, success, t, tr};
use super::scoreboard::{Objective, Score, Scoreboard, Team};
use super::source::CmdSource;
use super::tree::ParsedContext;
use crate::game::Game;

fn text_of(tag: &Tag) -> Component {
    Component::from_nbt(tag).unwrap_or_else(|_| t(super::text::tag_plain(tag)))
}

/// vanilla `Objective.getFormattedDisplayName`
fn formatted(o: &Objective) -> Component {
    Component::translatable("chat.square_brackets", vec![text_of(&o.display_name)])
}

/// vanilla `PlayerTeam.getFormattedDisplayName`
fn team_formatted(tm: &Team) -> Component {
    Component::translatable("chat.square_brackets", vec![text_of(&tm.display_name)])
}

fn list(items: Vec<Component>) -> Component {
    let mut out = t("");
    for (i, c) in items.into_iter().enumerate() {
        if i > 0 {
            out = out.append(t(", "));
        }
        out = out.append(c);
    }
    out
}

/// vanilla `ObjectiveCriteria` read-only built-ins
fn criteria_read_only(c: &str) -> bool {
    matches!(c, "health" | "xp" | "level" | "food" | "air" | "armor")
}

/// vanilla `ObjectiveCriteria.byName` (built-ins, team kills and stat criteria)
pub fn valid_criteria(c: &str) -> bool {
    if matches!(
        c,
        "dummy" | "trigger" | "deathCount" | "playerKillCount" | "totalKillCount" | "health" | "xp" | "level" | "food" | "air" | "armor"
    ) {
        return true;
    }
    if let Some(color) = c.strip_prefix("teamkill.").or_else(|| c.strip_prefix("killedByTeam.")) {
        return super::text::is_named_color(color);
    }
    // `<stat type>:<value>` with '.' for ':' in both ids (vanilla Stat.buildName)
    let Some((ty, val)) = c.split_once(':') else { return false };
    let ty = ty.replacen('.', ":", 1);
    let val = val.replacen('.', ":", 1);
    let Some(reg) = (match ty.as_str() {
        "minecraft:mined" => Some("minecraft:block"),
        "minecraft:crafted" | "minecraft:used" | "minecraft:broken" | "minecraft:picked_up" | "minecraft:dropped" => Some("minecraft:item"),
        "minecraft:killed" | "minecraft:killed_by" => Some("minecraft:entity_type"),
        "minecraft:custom" => Some("minecraft:custom_stat"),
        _ => None,
    }) else {
        return false;
    };
    mc_data::registry::by_name(reg).is_some_and(|r| r.id_of(&val).is_some())
}

fn obj<'s>(sb: &'s Scoreboard, name: &str) -> &'s Objective {
    sb.objective(name).expect("objective checked by objective_name")
}

/// vanilla `ScoreboardCommand`
pub fn scoreboard(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    match &path[1..] {
        ["objectives", "list"] => {
            let (n, names) = super::scoreboard::with(|sb| (sb.objectives.len(), sb.objectives.iter().map(formatted).collect::<Vec<_>>()));
            if n == 0 {
                success(g, s, Component::translatable("commands.scoreboard.objectives.list.empty", vec![]), false);
            } else {
                success(
                    g,
                    s,
                    Component::translatable("commands.scoreboard.objectives.list.success", vec![t(n.to_string()), list(names)]),
                    false,
                );
            }
            Ok(n as i32)
        }
        ["objectives", "add", ..] => {
            let name = string(c, "objective")?;
            let criteria = string(c, "criteria")?;
            if !valid_criteria(&criteria) {
                return Err(tr("argument.criteria.invalid", vec![t(criteria)]));
            }
            let display = match c.arg("displayName") {
                Some(Arg::Component(tag)) => tag.clone(),
                _ => Tag::String(name.clone()),
            };
            let f = super::scoreboard::with(|sb| {
                if sb.has_objective(&name) {
                    return None;
                }
                let o = Objective {
                    name: name.clone(),
                    render_type: if criteria == "health" { "hearts".into() } else { "integer".into() },
                    criteria,
                    display_name: display,
                    display_auto_update: false,
                    number_format: None,
                };
                let f = formatted(&o);
                sb.objectives.push(o);
                sb.dirty = true;
                Some(f)
            });
            let Some(f) = f else { return Err(tr("commands.scoreboard.objectives.add.duplicate", vec![])) };
            success(g, s, Component::translatable("commands.scoreboard.objectives.add.success", vec![f]), true);
            Ok(super::scoreboard::with(|sb| sb.objectives.len() as i32))
        }
        ["objectives", "remove", ..] => {
            let name = super::exec::objective_name(c, "objective")?;
            let f = super::scoreboard::with(|sb| {
                let f = formatted(obj(sb, &name));
                sb.objectives.retain(|o| o.name != name);
                for m in sb.scores.values_mut() {
                    m.remove(&name);
                }
                sb.scores.retain(|_, m| !m.is_empty());
                sb.display_slots.retain(|_, o| *o != name);
                sb.dirty = true;
                f
            });
            success(g, s, Component::translatable("commands.scoreboard.objectives.remove.success", vec![f]), true);
            Ok(super::scoreboard::with(|sb| sb.objectives.len() as i32))
        }
        ["objectives", "setdisplay", ..] => {
            let slot = string(c, "slot")?;
            if !c.has("objective") {
                let ok = super::scoreboard::with(|sb| {
                    sb.dirty = true;
                    sb.display_slots.remove(&slot).is_some()
                });
                if !ok {
                    return Err(tr("commands.scoreboard.objectives.display.alreadyEmpty", vec![]));
                }
                success(g, s, Component::translatable("commands.scoreboard.objectives.display.cleared", vec![t(slot)]), true);
                return Ok(0);
            }
            let name = super::exec::objective_name(c, "objective")?;
            let f = super::scoreboard::with(|sb| {
                if sb.display_slots.get(&slot) == Some(&name) {
                    return None;
                }
                sb.display_slots.insert(slot.clone(), name.clone());
                sb.dirty = true;
                Some(formatted(obj(sb, &name)))
            });
            let Some(f) = f else { return Err(tr("commands.scoreboard.objectives.display.alreadySet", vec![])) };
            success(g, s, Component::translatable("commands.scoreboard.objectives.display.set", vec![t(slot), f]), true);
            Ok(0)
        }
        ["objectives", "modify", _, what, ..] => {
            let name = super::exec::objective_name(c, "objective")?;
            let (key, f) = super::scoreboard::with(|sb| {
                let o = sb.objectives.iter_mut().find(|o| o.name == name).expect("checked");
                let key = match *what {
                    "displayname" => {
                        if let Some(Arg::Component(tag)) = c.arg("displayName") {
                            o.display_name = tag.clone();
                        }
                        "commands.scoreboard.objectives.modify.displayname"
                    }
                    "rendertype" => {
                        o.render_type = if c.path().contains(&"hearts") { "hearts".into() } else { "integer".into() };
                        "commands.scoreboard.objectives.modify.rendertype"
                    }
                    "displayautoupdate" => {
                        o.display_auto_update = c.arg("value").is_some_and(|v| matches!(v, Arg::Bool(true)));
                        if o.display_auto_update {
                            "commands.scoreboard.objectives.modify.displayAutoUpdate.enable"
                        } else {
                            "commands.scoreboard.objectives.modify.displayAutoUpdate.disable"
                        }
                    }
                    _ => "",
                };
                let f = formatted(o);
                sb.dirty = true;
                (key, f)
            });
            if key.is_empty() {
                return Err(not_implemented("scoreboard objectives modify numberformat"));
            }
            let args = if key.ends_with("displayname") { vec![t(name), f] } else { vec![f] };
            success(g, s, Component::translatable(key, args), true);
            Ok(0)
        }
        ["players", "list"] => {
            let names: Vec<String> = super::scoreboard::with(|sb| sb.scores.keys().filter(|k| !k.starts_with('#')).cloned().collect());
            if names.is_empty() {
                success(g, s, Component::translatable("commands.scoreboard.players.list.empty", vec![]), false);
            } else {
                success(
                    g,
                    s,
                    Component::translatable(
                        "commands.scoreboard.players.list.success",
                        vec![t(names.len().to_string()), t(names.join(", "))],
                    ),
                    false,
                );
            }
            Ok(names.len() as i32)
        }
        ["players", "list", ..] => {
            let holder = super::exec::score_holders(g, c, s, "target")?.into_iter().next().unwrap_or_default();
            let entries: Vec<(Component, i32)> = super::scoreboard::with(|sb| {
                let Some(m) = sb.scores.get(&holder) else { return Vec::new() };
                m.iter().filter_map(|(o, sc)| sb.objective(o).map(|ob| (formatted(ob), sc.value))).collect()
            });
            if entries.is_empty() {
                success(g, s, Component::translatable("commands.scoreboard.players.list.entity.empty", vec![t(holder)]), false);
            } else {
                success(
                    g,
                    s,
                    Component::translatable(
                        "commands.scoreboard.players.list.entity.success",
                        vec![t(holder), t(entries.len().to_string())],
                    ),
                    false,
                );
                for (f, v) in &entries {
                    success(
                        g,
                        s,
                        Component::translatable("commands.scoreboard.players.list.entity.entry", vec![f.clone(), t(v.to_string())]),
                        false,
                    );
                }
            }
            Ok(entries.len() as i32)
        }
        ["players", op @ ("set" | "add" | "remove"), ..] => {
            let holders = super::exec::score_holders(g, c, s, "targets")?;
            let name = super::exec::objective_name(c, "objective")?;
            let amount = int(c, "score")?;
            let (f, ro, last) = super::scoreboard::with(|sb| {
                let o = obj(sb, &name);
                let f = formatted(o);
                if criteria_read_only(&o.criteria) {
                    return (f, true, 0);
                }
                let mut last = 0;
                for h in &holders {
                    let sc = sb.scores.entry(h.clone()).or_default().entry(name.clone()).or_insert_with(Score::default);
                    sc.value = match *op {
                        "set" => amount,
                        "add" => sc.value.wrapping_add(amount),
                        _ => sc.value.wrapping_sub(amount),
                    };
                    last = sc.value;
                }
                sb.dirty = true;
                (f, false, last)
            });
            if ro {
                return Err(tr("commands.scoreboard.objectives.readonly", vec![f]));
            }
            let msg = if holders.len() == 1 {
                if *op == "set" {
                    Component::translatable(
                        "commands.scoreboard.players.set.success.single",
                        vec![f, t(holders[0].clone()), t(amount.to_string())],
                    )
                } else {
                    Component::translatable(
                        format!("commands.scoreboard.players.{op}.success.single"),
                        vec![t(amount.to_string()), f, t(holders[0].clone()), t(last.to_string())],
                    )
                }
            } else if *op == "set" {
                Component::translatable(
                    "commands.scoreboard.players.set.success.multiple",
                    vec![f, t(holders.len().to_string()), t(amount.to_string())],
                )
            } else {
                Component::translatable(
                    format!("commands.scoreboard.players.{op}.success.multiple"),
                    vec![t(amount.to_string()), f, t(holders.len().to_string())],
                )
            };
            success(g, s, msg, true);
            Ok(if holders.len() == 1 { last } else { amount.wrapping_mul(holders.len() as i32) })
        }
        ["players", "reset", ..] => {
            let holders = super::exec::score_holders(g, c, s, "targets")?;
            if c.has("objective") {
                let name = super::exec::objective_name(c, "objective")?;
                let f = super::scoreboard::with(|sb| {
                    for h in &holders {
                        if let Some(m) = sb.scores.get_mut(h) {
                            m.remove(&name);
                        }
                    }
                    sb.scores.retain(|_, m| !m.is_empty());
                    sb.dirty = true;
                    formatted(obj(sb, &name))
                });
                let msg = if holders.len() == 1 {
                    Component::translatable("commands.scoreboard.players.reset.specific.single", vec![f, t(holders[0].clone())])
                } else {
                    Component::translatable("commands.scoreboard.players.reset.specific.multiple", vec![f, t(holders.len().to_string())])
                };
                success(g, s, msg, true);
            } else {
                super::scoreboard::with(|sb| {
                    for h in &holders {
                        sb.scores.remove(h);
                    }
                    sb.dirty = true;
                });
                let msg = if holders.len() == 1 {
                    Component::translatable("commands.scoreboard.players.reset.all.single", vec![t(holders[0].clone())])
                } else {
                    Component::translatable("commands.scoreboard.players.reset.all.multiple", vec![t(holders.len().to_string())])
                };
                success(g, s, msg, true);
            }
            Ok(holders.len() as i32)
        }
        ["players", "get", ..] => {
            let holder = super::exec::score_holders(g, c, s, "target")?.into_iter().next().unwrap_or_default();
            let name = super::exec::objective_name(c, "objective")?;
            let r = super::scoreboard::with(|sb| sb.get_score(&holder, &name).map(|v| (v, formatted(obj(sb, &name)))));
            let Some((v, f)) = r else {
                return Err(tr("commands.scoreboard.players.get.null", vec![t(name), t(holder)]));
            };
            success(g, s, Component::translatable("commands.scoreboard.players.get.success", vec![t(holder), t(v.to_string()), f]), false);
            Ok(v)
        }
        ["players", "enable", ..] => {
            let holders = super::exec::score_holders(g, c, s, "targets")?;
            let name = super::exec::objective_name(c, "objective")?;
            let (f, trig, n) = super::scoreboard::with(|sb| {
                let o = obj(sb, &name);
                let f = formatted(o);
                if o.criteria != "trigger" {
                    return (f, false, 0);
                }
                let mut n = 0;
                for h in &holders {
                    let sc = sb
                        .scores
                        .entry(h.clone())
                        .or_default()
                        .entry(name.clone())
                        .or_insert_with(|| Score { locked: true, ..Default::default() });
                    if sc.locked {
                        sc.locked = false;
                        n += 1;
                    }
                }
                sb.dirty = true;
                (f, true, n)
            });
            if !trig {
                return Err(tr("commands.scoreboard.players.enable.invalid", vec![]));
            }
            if n == 0 {
                return Err(tr("commands.scoreboard.players.enable.failed", vec![]));
            }
            let msg = if holders.len() == 1 {
                Component::translatable("commands.scoreboard.players.enable.success.single", vec![f, t(holders[0].clone())])
            } else {
                Component::translatable("commands.scoreboard.players.enable.success.multiple", vec![f, t(holders.len().to_string())])
            };
            success(g, s, msg, true);
            Ok(n)
        }
        ["players", "operation", ..] => {
            let targets = super::exec::score_holders(g, c, s, "targets")?;
            let tobj = super::exec::objective_name(c, "targetObjective")?;
            let op = string(c, "operation")?;
            let sources = super::exec::score_holders(g, c, s, "source")?;
            let sobj = super::exec::objective_name(c, "sourceObjective")?;
            let r = super::scoreboard::with(|sb| {
                let f = formatted(obj(sb, &tobj));
                if criteria_read_only(&obj(sb, &tobj).criteria) {
                    return Err(tr("commands.scoreboard.objectives.readonly", vec![f]));
                }
                let mut total = 0i32;
                for tgt in &targets {
                    for src in &sources {
                        let b = sb.scores.entry(src.clone()).or_default().entry(sobj.clone()).or_insert_with(Score::default).value;
                        let a_ref = sb.scores.entry(tgt.clone()).or_default().entry(tobj.clone()).or_insert_with(Score::default);
                        let a = a_ref.value;
                        // vanilla OperationArgument
                        let (na, nb) = match op.as_str() {
                            "+=" => (a.wrapping_add(b), b),
                            "-=" => (a.wrapping_sub(b), b),
                            "*=" => (a.wrapping_mul(b), b),
                            "/=" => {
                                if b == 0 {
                                    return Err(tr("arguments.operation.div0", vec![]));
                                }
                                (java_floor_div(a, b), b)
                            }
                            "%=" => {
                                if b == 0 {
                                    return Err(tr("arguments.operation.div0", vec![]));
                                }
                                (java_floor_mod(a, b), b)
                            }
                            "=" => (b, b),
                            "<" => (a.min(b), b),
                            ">" => (a.max(b), b),
                            "><" => (b, a),
                            _ => (a, b),
                        };
                        a_ref.value = na;
                        if op == "><" {
                            sb.scores.entry(src.clone()).or_default().entry(sobj.clone()).or_insert_with(Score::default).value = nb;
                        }
                        total = total.wrapping_add(na);
                    }
                }
                sb.dirty = true;
                let last = targets.first().and_then(|h| sb.get_score(h, &tobj)).unwrap_or(0);
                Ok((f, total, last))
            });
            let (f, total, last) = r?;
            let msg = if targets.len() == 1 {
                Component::translatable(
                    "commands.scoreboard.players.operation.success.single",
                    vec![f, t(targets[0].clone()), t(last.to_string())],
                )
            } else {
                Component::translatable("commands.scoreboard.players.operation.success.multiple", vec![f, t(targets.len().to_string())])
            };
            success(g, s, msg, true);
            Ok(total)
        }
        ["players", "display", ..] => Err(not_implemented("scoreboard players display (score display names / number formats)")),
        _ => Err(not_implemented(&format!("scoreboard {}", path[1..].join(" ")))),
    }
}

fn java_floor_div(a: i32, b: i32) -> i32 {
    let q = a.wrapping_div(b);
    if (a % b != 0) && ((a < 0) != (b < 0)) { q - 1 } else { q }
}

fn java_floor_mod(a: i32, b: i32) -> i32 {
    a.wrapping_sub(java_floor_div(a, b).wrapping_mul(b))
}

/// vanilla `TeamCommand`
pub fn team(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let team_name = || string(c, "team");
    let need_team = |sb: &Scoreboard, n: &str| -> Result<(), super::reader::CmdError> {
        if sb.team(n).is_none() {
            return Err(tr("team.notFound", vec![t(n.to_owned())]));
        }
        Ok(())
    };
    match &path[1..] {
        ["add", ..] => {
            let name = team_name()?;
            let r = super::scoreboard::with(|sb| {
                if sb.team(&name).is_some() {
                    return None;
                }
                let mut tm = Team::new(&name);
                if let Some(Arg::Component(tag)) = c.arg("displayName") {
                    tm.display_name = tag.clone();
                }
                let f = team_formatted(&tm);
                sb.teams.push(tm);
                sb.dirty = true;
                Some(f)
            });
            let Some(f) = r else { return Err(tr("commands.team.add.duplicate", vec![])) };
            success(g, s, Component::translatable("commands.team.add.success", vec![f]), true);
            Ok(super::scoreboard::with(|sb| sb.teams.len() as i32))
        }
        ["remove", ..] => {
            let name = team_name()?;
            let f = super::scoreboard::with(|sb| {
                need_team(sb, &name)?;
                let f = team_formatted(sb.team(&name).unwrap());
                sb.teams.retain(|tm| tm.name != name);
                sb.dirty = true;
                Ok::<_, super::reader::CmdError>(f)
            })?;
            success(g, s, Component::translatable("commands.team.remove.success", vec![f]), true);
            Ok(super::scoreboard::with(|sb| sb.teams.len() as i32))
        }
        ["empty", ..] => {
            let name = team_name()?;
            let (f, n) = super::scoreboard::with(|sb| {
                need_team(sb, &name)?;
                let tm = sb.team_mut(&name).unwrap();
                let n = tm.players.len();
                tm.players.clear();
                let f = team_formatted(tm);
                sb.dirty = true;
                Ok::<_, super::reader::CmdError>((f, n))
            })?;
            if n == 0 {
                return Err(tr("commands.team.empty.unchanged", vec![]));
            }
            success(g, s, Component::translatable("commands.team.empty.success", vec![t(n.to_string()), f]), true);
            Ok(n as i32)
        }
        ["join", ..] => {
            let name = team_name()?;
            let members = if c.has("members") {
                super::exec::score_holders(g, c, s, "members")?
            } else {
                vec![super::exec::score_name(g, super::exec::source_entity(s)?)]
            };
            let f = super::scoreboard::with(|sb| {
                need_team(sb, &name)?;
                for m in &members {
                    for tm in sb.teams.iter_mut() {
                        tm.players.retain(|p| p != m);
                    }
                    sb.team_mut(&name).unwrap().players.push(m.clone());
                }
                sb.dirty = true;
                Ok::<_, super::reader::CmdError>(team_formatted(sb.team(&name).unwrap()))
            })?;
            let msg = if members.len() == 1 {
                Component::translatable("commands.team.join.success.single", vec![t(members[0].clone()), f])
            } else {
                Component::translatable("commands.team.join.success.multiple", vec![t(members.len().to_string()), f])
            };
            success(g, s, msg, true);
            Ok(members.len() as i32)
        }
        ["leave", ..] => {
            let members = super::exec::score_holders(g, c, s, "members")?;
            let removed = super::scoreboard::with(|sb| {
                let mut n = 0;
                for m in &members {
                    for tm in sb.teams.iter_mut() {
                        let before = tm.players.len();
                        tm.players.retain(|p| p != m);
                        n += (before != tm.players.len()) as usize;
                    }
                }
                sb.dirty = true;
                n
            });
            if removed == 0 {
                return Err(tr("commands.team.leave.failed", vec![]));
            }
            let msg = if members.len() == 1 {
                Component::translatable("commands.team.leave.success.single", vec![t(members[0].clone())])
            } else {
                Component::translatable("commands.team.leave.success.multiple", vec![t(members.len().to_string())])
            };
            success(g, s, msg, true);
            Ok(members.len() as i32)
        }
        ["list"] => {
            let teams: Vec<Component> = super::scoreboard::with(|sb| sb.teams.iter().map(team_formatted).collect());
            if teams.is_empty() {
                success(g, s, Component::translatable("commands.team.list.teams.empty", vec![]), false);
            } else {
                success(
                    g,
                    s,
                    Component::translatable("commands.team.list.teams.success", vec![t(teams.len().to_string()), list(teams.clone())]),
                    false,
                );
            }
            Ok(teams.len() as i32)
        }
        ["list", ..] => {
            let name = team_name()?;
            let (f, players) = super::scoreboard::with(|sb| {
                need_team(sb, &name)?;
                let tm = sb.team(&name).unwrap();
                Ok::<_, super::reader::CmdError>((team_formatted(tm), tm.players.clone()))
            })?;
            if players.is_empty() {
                success(g, s, Component::translatable("commands.team.list.members.empty", vec![f]), false);
            } else {
                success(
                    g,
                    s,
                    Component::translatable(
                        "commands.team.list.members.success",
                        vec![f, t(players.len().to_string()), t(players.join(", "))],
                    ),
                    false,
                );
            }
            Ok(players.len() as i32)
        }
        ["modify", _, option, ..] => {
            let name = team_name()?;
            let option = option.to_string();
            let path_all = c.path();
            let r = super::scoreboard::with(|sb| {
                need_team(sb, &name)?;
                let tm = sb.team_mut(&name).unwrap();
                let f = team_formatted(tm);
                let (key, changed, extra): (&str, bool, Vec<Component>) = match option.as_str() {
                    "color" => {
                        let v = string(c, "value")?;
                        let ch = tm.color.as_deref() != Some(v.as_str());
                        tm.color = Some(v.clone());
                        ("commands.team.option.color", ch, vec![t(v)])
                    }
                    "friendlyFire" => {
                        let v = matches!(arg(c, "allowed")?, Arg::Bool(true));
                        let ch = tm.friendly_fire != v;
                        tm.friendly_fire = v;
                        (
                            if v { "commands.team.option.friendlyfire.enabled" } else { "commands.team.option.friendlyfire.disabled" },
                            ch,
                            vec![],
                        )
                    }
                    "seeFriendlyInvisibles" => {
                        let v = matches!(arg(c, "allowed")?, Arg::Bool(true));
                        let ch = tm.see_friendly_invisibles != v;
                        tm.see_friendly_invisibles = v;
                        (
                            if v {
                                "commands.team.option.seeFriendlyInvisibles.enabled"
                            } else {
                                "commands.team.option.seeFriendlyInvisibles.disabled"
                            },
                            ch,
                            vec![],
                        )
                    }
                    "nametagVisibility" | "deathMessageVisibility" | "collisionRule" => {
                        let v = path_all.last().map(|s| s.to_string()).unwrap_or_default();
                        let field = match option.as_str() {
                            "nametagVisibility" => &mut tm.name_tag_visibility,
                            "deathMessageVisibility" => &mut tm.death_message_visibility,
                            _ => &mut tm.collision_rule,
                        };
                        let ch = *field != v;
                        *field = v.clone();
                        let key = match option.as_str() {
                            "nametagVisibility" => "commands.team.option.nametagVisibility.success",
                            "deathMessageVisibility" => "commands.team.option.deathMessageVisibility.success",
                            _ => "commands.team.option.collisionRule.success",
                        };
                        (
                            key,
                            ch,
                            vec![Component::translatable(
                                format!("team.{}.{v}", if option == "collisionRule" { "collision" } else { "visibility" }),
                                vec![],
                            )],
                        )
                    }
                    "displayName" | "prefix" | "suffix" => {
                        let tag = match c.arg("displayName").or_else(|| c.arg("prefix")).or_else(|| c.arg("suffix")) {
                            Some(Arg::Component(tag)) => tag.clone(),
                            _ => Tag::String(String::new()),
                        };
                        let field = match option.as_str() {
                            "displayName" => &mut tm.display_name,
                            "prefix" => &mut tm.prefix,
                            _ => &mut tm.suffix,
                        };
                        let ch = *field != tag;
                        *field = tag.clone();
                        let key = match option.as_str() {
                            "displayName" => "commands.team.option.name.success",
                            "prefix" => "commands.team.option.prefix.success",
                            _ => "commands.team.option.suffix.success",
                        };
                        (key, ch, vec![text_of(&tag)])
                    }
                    _ => return Err(not_implemented(&format!("team modify {option}"))),
                };
                sb.dirty = true;
                Ok((key, changed, f, extra))
            })?;
            let (key, changed, f, extra) = r;
            if !changed {
                let unchanged = match option.as_str() {
                    "color" => "commands.team.option.color.unchanged",
                    "friendlyFire" => {
                        if extra.is_empty() && key.ends_with("enabled") {
                            "commands.team.option.friendlyfire.alreadyEnabled"
                        } else {
                            "commands.team.option.friendlyfire.alreadyDisabled"
                        }
                    }
                    "seeFriendlyInvisibles" => {
                        if key.ends_with("enabled") {
                            "commands.team.option.seeFriendlyInvisibles.alreadyEnabled"
                        } else {
                            "commands.team.option.seeFriendlyInvisibles.alreadyDisabled"
                        }
                    }
                    "nametagVisibility" => "commands.team.option.nametagVisibility.unchanged",
                    "deathMessageVisibility" => "commands.team.option.deathMessageVisibility.unchanged",
                    "collisionRule" => "commands.team.option.collisionRule.unchanged",
                    "displayName" => "commands.team.option.name.unchanged",
                    _ => "",
                };
                if !unchanged.is_empty() {
                    return Err(tr(unchanged, vec![]));
                }
            }
            let mut args = vec![f];
            args.extend(extra);
            success(g, s, Component::translatable(key, args), true);
            Ok(0)
        }
        _ => Err(not_implemented(&format!("team {}", path[1..].join(" ")))),
    }
}

/// vanilla `TriggerCommand`
pub fn trigger(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let i = source_player(s)?;
    let holder = g.players[i].profile.name.clone();
    let name = string(c, "objective")?;
    let mode = path.get(2).copied().unwrap_or("");
    let value = if mode.is_empty() { 1 } else { int(c, "value")? };
    let r = super::scoreboard::with(|sb| {
        let Some(o) = sb.objective(&name) else { return Err(tr("arguments.objective.notFound", vec![t(name.clone())])) };
        let f = formatted(o);
        if o.criteria != "trigger" {
            return Err(tr("commands.trigger.failed.invalid", vec![]));
        }
        let Some(sc) = sb.scores.get_mut(&holder).and_then(|m| m.get_mut(&name)) else {
            return Err(tr("commands.trigger.failed.unprimed", vec![]));
        };
        if sc.locked {
            return Err(tr("commands.trigger.failed.unprimed", vec![]));
        }
        sc.value = if mode == "set" { value } else { sc.value.wrapping_add(value) };
        sc.locked = true;
        let v = sc.value;
        sb.dirty = true;
        Ok((f, v))
    });
    let (f, v) = r?;
    let msg = match mode {
        "set" => Component::translatable("commands.trigger.set.success", vec![f, t(value.to_string())]),
        "add" => Component::translatable("commands.trigger.add.success", vec![f, t(value.to_string())]),
        _ => Component::translatable("commands.trigger.simple.success", vec![f]),
    };
    success(g, s, msg, true);
    Ok(v)
}
