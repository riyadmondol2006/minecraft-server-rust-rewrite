//! Command implementations (vanilla `net.minecraft.server.commands.*`) over parsed contexts.
//!
//! Commands whose mechanics live in other agents' areas and are not exposed yet answer with an
//! explicit "not implemented yet in mcrs" error. Server-administration commands that already
//! existed in string form (`game/commands.rs`) are routed there with the raw argument text.
//!
//! OWNERSHIP: agent C.

use mc_nbt::Tag;
use mc_protocol::Component;

use super::args::Arg;
use super::exec::{
    self, Res, arg, boolean, entities, int, not_implemented, objective_name, opt_int, players, profiles, score_holders, source_player,
    string, success, t, tr,
};
use super::reader::CmdError;
use super::source::{CmdSource, Target};
use super::tree::ParsedContext;
use crate::config::properties::GameMode;
use crate::game::Game;
use crate::game::commands::Source;
use crate::game::player::{HOTBAR_START, OFFHAND_SLOT};
use crate::item::ItemStack;

/// Root commands routed to the string-based implementations in `game/commands.rs`.
const LEGACY: &[&str] = &[
    "stop",
    "time",
    "list",
    "op",
    "deop",
    "kick",
    "ban",
    "ban-ip",
    "pardon",
    "pardon-ip",
    "whitelist",
    "save-all",
    "save-on",
    "save-off",
    "difficulty",
    "gamerule",
    "setblock",
    "fill",
    "tick",
];

/// Run the final context of a chain.
pub fn dispatch(g: &mut Game, c: &ParsedContext, path: &[&'static str], s: &CmdSource, line: &str) -> Res {
    let Some(&root) = path.first() else { return Err(tr("command.unknown.command", vec![])) };
    if LEGACY.contains(&root) {
        let raw: String = line.chars().skip(c.start).collect();
        let src = match s.entity {
            Some(Target::Player(i)) => Source::Player(i),
            _ if s.output != Source::Console => s.output,
            _ => Source::Console,
        };
        // vanilla TeleportCommand teleports into the source's level; the string form only knows
        // the target's, so a level changed by `execute in` goes through the dimension hook
        return match crate::game::commands::legacy(g, src, &raw) {
            Ok(()) => Ok(1),
            Err(e) => Err(CmdError::new(e)),
        };
    }
    match root {
        "teleport" | "tp" => super::cmds_tp::teleport(g, c, s),
        "say" => say(g, c, s),
        "me" => me(g, c, s),
        "msg" | "tell" | "w" => msg(g, c, s),
        "teammsg" | "tm" => teammsg(g, c, s),
        "tellraw" => tellraw(g, c, s),
        "seed" => {
            let seed = g.world.seed;
            let c = Component::translatable("chat.square_brackets", vec![t(seed.to_string()).color("green")]);
            success(g, s, Component::translatable("commands.seed.success", vec![c]), false);
            Ok(seed as i32)
        }
        "help" => help(g, c, s),
        "gamemode" => gamemode(g, c, s),
        "defaultgamemode" => defaultgamemode(g, c, s),
        "give" => give(g, c, s),
        "clear" => clear(g, c, s),
        "experience" | "xp" => experience(g, c, path, s),
        "tag" => tag(g, c, path, s),
        "scoreboard" => super::cmds_score::scoreboard(g, c, path, s),
        "team" => super::cmds_score::team(g, c, path, s),
        "trigger" => super::cmds_score::trigger(g, c, path, s),
        "data" => super::cmds_data::data(g, c, path, s),
        "random" => super::cmds_data::random(g, c, path, s),
        "loot" => super::cmds_loot::loot(g, c, path, s),
        "recipe" => recipe(g, c, path, s),
        "weather" => weather(g, path, c, s),
        "enchant" => enchant(g, c, s),
        "function" => super::functions::function(g, c, path, s),
        "advancement" => super::cmds_misc::advancement(g, c, path, s),
        "title" => super::cmds_misc::title(g, c, path, s),
        "playsound" => super::cmds_misc::playsound(g, c, path, s),
        "reload" => super::cmds_misc::reload(g, s),
        // agent A: combat/commands.rs
        "kill" => crate::combat::commands::kill(g, c, s),
        "effect" => crate::combat::commands::effect(g, c, path, s),
        "summon" => crate::combat::commands::summon(g, c, s),
        "spawnpoint" => crate::combat::commands::spawnpoint(g, c, s),
        "damage" => crate::combat::commands::damage(g, c, path, s),
        "skin" => Err(not_implemented("/skin via the vanilla tree")),
        other => Err(not_implemented(&format!("/{other}"))),
    }
}

// ---- chat ------------------------------------------------------------------------------------

/// vanilla `MessageArgument.resolveChatMessage` (selectors replaced by entity names)
fn message_component(g: &mut Game, c: &ParsedContext, s: &CmdSource, name: &str) -> exec::Res2<Component> {
    let Arg::Message(text, parts) = arg(c, name)? else { return Ok(t("")) };
    if parts.is_empty() {
        return Ok(t(text.clone()));
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = t("");
    let mut pos = 0usize;
    for (start, end, sel) in parts {
        if *start > pos {
            out = out.append(t(chars[pos..*start].iter().collect::<String>()));
        }
        let found = sel.find_entities(g, s)?;
        let names: Vec<Component> = found.into_iter().map(|e| exec::display_name(g, e)).collect();
        let mut joined = t("");
        for (i, n) in names.into_iter().enumerate() {
            if i > 0 {
                joined = joined.append(t(", ").color("gray"));
            }
            joined = joined.append(n);
        }
        out = out.append(joined);
        pos = *end;
    }
    if pos < chars.len() {
        out = out.append(t(chars[pos..].iter().collect::<String>()));
    }
    Ok(out)
}

/// vanilla `ChatType.bind(type, source)` (+ `withTargetName`)
fn chat_bound(g: &Game, kind: &str, s: &CmdSource, target: Option<Component>) -> mc_protocol::packets::play::ChatTypeBound {
    let chat_type = g.shared.data.id("minecraft:chat_type", kind).unwrap_or(0);
    mc_protocol::packets::play::ChatTypeBound { chat_type, name: s.display.clone(), target }
}

/// vanilla `PlayerList.broadcastChatMessage` for an unsigned message (mcrs has no signed chat,
/// like player chat in `game/handlers.rs`): the server log gets the decorated text
fn broadcast_chat(g: &Game, s: &CmdSource, kind: &str, decorated: Component, m: Component) {
    tracing::info!("{}", decorated.to_plain());
    let pkt = mc_protocol::packets::play::DisguisedChat { message: m, chat_type: chat_bound(g, kind, s, None) };
    g.broadcast(&pkt);
}

/// vanilla `SayCommand` (`say_command` chat type)
fn say(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let m = message_component(g, c, s, "message")?;
    let decorated = Component::translatable("chat.type.announcement", vec![s.display.clone(), m.clone()]);
    broadcast_chat(g, s, "minecraft:say_command", decorated, m);
    Ok(1)
}

/// vanilla `EmoteCommands` (`emote_command` chat type)
fn me(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let m = message_component(g, c, s, "action")?;
    let decorated = Component::translatable("chat.type.emote", vec![s.display.clone(), m.clone()]);
    broadcast_chat(g, s, "minecraft:emote_command", decorated, m);
    Ok(1)
}

/// vanilla `MsgCommand.sendMessage`: the source gets `msg_command_outgoing` (a console or other
/// non-player source sees the decorated text), each target `msg_command_incoming`
fn msg(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets = players(g, c, s, "targets")?;
    let m = message_component(g, c, s, "message")?;
    let incoming = chat_bound(g, "minecraft:msg_command_incoming", s, None);
    for &i in &targets {
        let to = exec::display_name(g, Target::Player(i));
        match s.entity {
            Some(Target::Player(me)) => g.players[me].send(&mc_protocol::packets::play::DisguisedChat {
                message: m.clone(),
                chat_type: chat_bound(g, "minecraft:msg_command_outgoing", s, Some(to)),
            }),
            _ => {
                let outgoing = Component::translatable("commands.message.display.outgoing", vec![to, m.clone()]).color("gray").italic(true);
                crate::game::commands::reply(g, s.output, outgoing);
            }
        }
        g.players[i].send(&mc_protocol::packets::play::DisguisedChat { message: m.clone(), chat_type: incoming.clone() });
    }
    Ok(targets.len() as i32)
}

/// vanilla `TeamMsgCommand`
fn teammsg(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let me = exec::source_entity(s)?;
    let name = exec::score_name(g, me);
    let Some(team) = super::scoreboard::with(|sb| sb.team_of(&name)) else {
        return Err(tr("commands.teammsg.failed.noteam", vec![]));
    };
    let m = message_component(g, c, s, "message")?;
    let members: Vec<String> = super::scoreboard::with(|sb| sb.team(&team).map(|t| t.players.clone()).unwrap_or_default());
    let team_c = Component::translatable("chat.square_brackets", vec![t(team.clone())]);
    for p in &g.players {
        if members.contains(&p.profile.name) {
            let key = if p.profile.name == name { "chat.type.team.sent" } else { "chat.type.team.text" };
            p.system_message(Component::translatable(key, vec![team_c.clone(), s.display.clone(), m.clone()]));
        }
    }
    Ok(members.len() as i32)
}

/// vanilla `TellRawCommand`
fn tellraw(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets = players(g, c, s, "targets")?;
    let Arg::Component(tag) = arg(c, "message")? else { return Ok(0) };
    let comp = Component::from_nbt(tag).map_err(|e| tr("argument.component.invalid", vec![t(e.to_string())]))?;
    for &i in &targets {
        g.players[i].system_message(comp.clone());
    }
    Ok(targets.len() as i32)
}

/// vanilla `HelpCommand`: `/help` lists the smart usage of every visible root command.
fn help(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let roots: Vec<usize> = super::tree::nodes()[0].children.iter().map(|c| *c as usize).filter(|c| super::tree::can_use(*c, s)).collect();
    if c.has("command") {
        let cmd = string(c, "command")?;
        let p = super::tree::parse(&cmd, s);
        if p.reader.can_read() || p.context.nodes.is_empty() {
            return Err(tr("commands.help.failed", vec![]));
        }
        let last = p.context.nodes.last().map(|n| n.0).unwrap_or(0);
        let prefix = &cmd[..cmd.len()];
        for u in super::tree::smart_usage(last, s) {
            success(g, s, t(format!("/{prefix} {u}")), false);
        }
        return Ok(1);
    }
    for r in &roots {
        for u in super::tree::smart_usage_root(*r, s) {
            success(g, s, t(format!("/{u}")), false);
        }
    }
    Ok(roots.len() as i32)
}

// ---- players -----------------------------------------------------------------------------------

fn mode_component(m: GameMode) -> Component {
    Component::translatable(format!("gameMode.{}", m.name()), vec![])
}

/// vanilla `GameModeCommand`
fn gamemode(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let Arg::GameMode(mode) = arg(c, "gamemode")? else { return Ok(0) };
    let mode = *mode;
    let targets = if c.has("target") { players(g, c, s, "target")? } else { vec![source_player(s)?] };
    let mut n = 0;
    for i in targets {
        if !crate::game::commands::set_game_mode(g, i, mode) {
            continue;
        }
        n += 1;
        if s.entity == Some(Target::Player(i)) {
            success(g, s, Component::translatable("commands.gamemode.success.self", vec![mode_component(mode)]), true);
        } else {
            if g.world.rules.bool("minecraft:send_command_feedback") {
                g.players[i].system_message(Component::translatable("gameMode.changed", vec![mode_component(mode)]));
            }
            let name = t(g.players[i].profile.name.clone());
            success(g, s, Component::translatable("commands.gamemode.success.other", vec![name, mode_component(mode)]), true);
        }
    }
    Ok(n)
}

/// vanilla `DefaultGameModeCommands`
fn defaultgamemode(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let Arg::GameMode(mode) = arg(c, "gamemode")? else { return Ok(0) };
    let mode = *mode;
    g.world.default_game_mode = mode;
    let mut n = 0;
    if g.shared.props.read().force_gamemode {
        for i in 0..g.players.len() {
            if crate::game::commands::set_game_mode(g, i, mode) {
                n += 1;
            }
        }
    }
    success(g, s, Component::translatable("commands.defaultgamemode.success", vec![mode_component(mode)]), true);
    Ok(n)
}

/// Item display name (vanilla `ItemStack.getDisplayName`: the hover name in brackets).
pub fn item_display(stack: &ItemStack) -> Component {
    // vanilla ItemStack.getDisplayName: empty().append(getHoverName()) (italic when custom
    // named), wrapped in square brackets, coloured by rarity (+ show_item hover: not in
    // mc-protocol's text model yet). getHoverName = custom_name, else item_name (the block's
    // `block.minecraft.*` key for block items).
    let mut hover = t("").append(crate::menu::combiner::hover_name(stack));
    if stack.has_component("minecraft:custom_name") {
        hover = hover.italic(true);
    }
    let out = Component::translatable("chat.square_brackets", vec![hover]);
    if stack.is_empty() { out } else { out.color(rarity_color(stack)) }
}

/// vanilla `ItemStack.getRarity().color()` (enchanted items move up one rarity, up to rare / epic)
pub fn rarity_color(stack: &ItemStack) -> &'static str {
    let r = stack.component("minecraft:rarity").and_then(|t| t.as_str().map(str::to_owned)).unwrap_or_else(|| "common".into());
    let r = if stack.is_enchanted() {
        match r.as_str() {
            "common" | "uncommon" => "rare".to_owned(),
            "rare" => "epic".to_owned(),
            _ => r,
        }
    } else {
        r
    };
    match r.as_str() {
        "uncommon" => "yellow",
        "rare" => "aqua",
        "epic" => "light_purple",
        _ => "white",
    }
}

/// vanilla `GiveCommand.giveItem`
fn give(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let item = arg(c, "item")?.clone();
    let count = opt_int(c, "count", 1)?;
    let targets = players(g, c, s, "targets")?;
    let proto = super::item_predicate::create_stack(&item, 1).ok_or_else(|| tr("argument.item.id.invalid", vec![]))?;
    let max = proto.max_stack_size().max(1);
    if count > max * 100 {
        return Err(tr("commands.give.failed.toomanyitems", vec![t((max * 100).to_string()), item_display(&proto)]));
    }
    for &i in &targets {
        let mut remaining = count;
        while remaining > 0 {
            let size = remaining.min(max);
            remaining -= size;
            let mut copy = super::item_predicate::create_stack(&item, size).unwrap_or_default();
            let added = crate::menu::inventory::add(&mut g.players[i], &mut copy);
            if !(added && copy.is_empty()) && !copy.is_empty() {
                let li = g.players[i].level;
                let mut ctx = g.ctx(li);
                crate::entity::types::item::drop_from_player(&mut ctx, i, copy, false, false);
            }
        }
        crate::game::inventory::send_slot(&mut g.players[i], 0);
        // vanilla: containerMenu.broadcastChanges() inside giveItem fires INVENTORY_CHANGED (and
        // the advancement chat line) before the command feedback
        let li = g.players[i].level;
        let mut ctx = g.ctx(li);
        crate::advancement::progress::run_inventory_triggers(&mut ctx, i);
    }
    let msg = if targets.len() == 1 {
        let name = t(g.players[targets[0]].profile.name.clone());
        Component::translatable("commands.give.success.single", vec![t(count.to_string()), item_display(&proto), name])
    } else {
        Component::translatable(
            "commands.give.success.multiple",
            vec![t(count.to_string()), item_display(&proto), t(targets.len().to_string())],
        )
    };
    success(g, s, msg, true);
    Ok(targets.len() as i32)
}

/// Player storage index for a vanilla slot id (vanilla `Player.getSlot`).
fn player_storage_slot(p: &crate::game::player::Player, slot: i32) -> Option<usize> {
    Some(match slot {
        0..=8 => HOTBAR_START + slot as usize,
        9..=35 => slot as usize,
        98 => HOTBAR_START + p.selected,
        99 => OFFHAND_SLOT,
        100 => 8,
        101 => 7,
        102 => 6,
        103 => 5,
        500..=503 => (slot - 499) as usize,
        _ => return None,
    })
}

/// Items in the given vanilla slots of a target (players only; entities: unimplemented).
pub fn slot_items(g: &Game, tg: Target, slots: &[i32]) -> Vec<ItemStack> {
    match tg {
        Target::Player(i) => {
            let p = &g.players[i];
            slots.iter().filter_map(|s| player_storage_slot(p, *s)).map(|k| p.inventory[k].clone()).filter(|s| !s.is_empty()).collect()
        }
        Target::Entity { .. } => {
            crate::predicate::warn_once("unimplemented: entity equipment slots for commands");
            Vec::new()
        }
    }
}

/// vanilla `ClearInventoryCommands`
fn clear(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets = if c.has("targets") { players(g, c, s, "targets")? } else { vec![source_player(s)?] };
    let pred = match c.arg("item") {
        Some(Arg::ItemPredicate(p)) => Some(p.clone()),
        _ => None,
    };
    let max = opt_int(c, "maxCount", -1)?;
    let mut total = 0;
    for &i in &targets {
        let p = &mut g.players[i];
        let mut removed = 0;
        // vanilla Inventory.clearOrCountMatchingItems over all compartments + carried
        for k in 0..p.inventory.len() {
            if k == 0 {
                continue;
            }
            let st = &mut p.inventory[k];
            if st.is_empty() || !pred.as_ref().is_none_or(|pr| pr.test(st)) {
                continue;
            }
            // vanilla ContainerHelper.clearOrCountMatchingItems: maxCount 0 only counts
            if max == 0 {
                removed += st.count;
                continue;
            }
            let take = if max < 0 { st.count } else { st.count.min(max - removed) };
            removed += take;
            st.shrink(take);
            if max > 0 && removed >= max {
                break;
            }
        }
        if removed > 0 {
            crate::game::inventory::send_slot(p, 0);
        }
        total += removed;
    }
    if total == 0 {
        return Err(if targets.len() == 1 {
            tr("clear.failed.single", vec![t(g.players[targets[0]].profile.name.clone())])
        } else {
            tr("clear.failed.multiple", vec![t(targets.len().to_string())])
        });
    }
    let (single, multiple) = if max == 0 {
        ("commands.clear.test.single", "commands.clear.test.multiple")
    } else {
        ("commands.clear.success.single", "commands.clear.success.multiple")
    };
    let msg = if targets.len() == 1 {
        Component::translatable(single, vec![t(total.to_string()), t(g.players[targets[0]].profile.name.clone())])
    } else {
        Component::translatable(multiple, vec![t(total.to_string()), t(targets.len().to_string())])
    };
    success(g, s, msg, true);
    Ok(total)
}

/// vanilla `ExperienceCommand` (levels / points)
fn experience(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let levels = path.contains(&"levels");
    match path.get(1) {
        Some(&"query") => {
            let i = exec::player(g, c, s, "target")?;
            let p = &g.players[i];
            let v = if levels { p.experience_level } else { (p.experience_progress * xp_needed(p.experience_level) as f32) as i32 };
            let key = if levels { "commands.experience.query.levels" } else { "commands.experience.query.points" };
            success(g, s, Component::translatable(key, vec![t(p.profile.name.clone()), t(v.to_string())]), false);
            Ok(v)
        }
        Some(&op @ ("add" | "set")) => {
            let targets = players(g, c, s, "target")?;
            let amount = int(c, "amount")?;
            for &i in &targets {
                let p = &mut g.players[i];
                if levels {
                    p.experience_level = if op == "add" { (p.experience_level.wrapping_add(amount)).max(0) } else { amount };
                } else if op == "set" {
                    if amount > xp_needed(p.experience_level) {
                        return Err(tr("commands.experience.set.points.invalid", vec![]));
                    }
                    p.experience_progress = amount as f32 / xp_needed(p.experience_level) as f32;
                } else {
                    // agent A: vanilla Player.giveExperiencePoints (level-up logic)
                    p.give_experience_points(amount);
                }
                let pkt = mc_protocol::packets::play::SetExperience {
                    progress: p.experience_progress,
                    level: p.experience_level,
                    total: p.total_experience,
                };
                p.send(&pkt);
            }
            let kind = if levels { "levels" } else { "points" };
            let msg = if targets.len() == 1 {
                Component::translatable(
                    format!("commands.experience.{op}.{kind}.success.single"),
                    vec![t(amount.to_string()), t(g.players[targets[0]].profile.name.clone())],
                )
            } else {
                Component::translatable(
                    format!("commands.experience.{op}.{kind}.success.multiple"),
                    vec![t(amount.to_string()), t(targets.len().to_string())],
                )
            };
            success(g, s, msg, true);
            Ok(targets.len() as i32)
        }
        _ => Err(not_implemented("/experience")),
    }
}

/// vanilla `Player.getXpNeededForNextLevel`
fn xp_needed(level: i32) -> i32 {
    if level >= 30 {
        112 + (level - 30) * 9
    } else if level >= 15 {
        37 + (level - 15) * 5
    } else {
        7 + level * 2
    }
}

/// vanilla `TagCommand`
fn tag(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let targets = entities(g, c, s, "targets")?;
    let names: Vec<String> = targets.iter().map(|t| exec::score_name(g, *t)).collect();
    let single = |g: &Game| exec::display_name(g, targets[0]);
    match path.get(2) {
        Some(&"list") => {
            let mut all: Vec<String> = Vec::new();
            for tg in &targets {
                for x in entity_tags(g, *tg) {
                    if !all.contains(&x) {
                        all.push(x);
                    }
                }
            }
            all.sort();
            let list = t(all.join(", "));
            let msg = if targets.len() == 1 {
                if all.is_empty() {
                    Component::translatable("commands.tag.list.single.empty", vec![single(g)])
                } else {
                    Component::translatable("commands.tag.list.single.success", vec![single(g), t(all.len().to_string()), list])
                }
            } else if all.is_empty() {
                Component::translatable("commands.tag.list.multiple.empty", vec![t(targets.len().to_string())])
            } else {
                Component::translatable(
                    "commands.tag.list.multiple.success",
                    vec![t(targets.len().to_string()), t(all.len().to_string()), list],
                )
            };
            success(g, s, msg, false);
            Ok(all.len() as i32)
        }
        Some(&op @ ("add" | "remove")) => {
            let name = string(c, "name")?;
            let mut n = 0;
            for tg in &targets {
                let changed = if op == "add" { add_entity_tag(g, *tg, &name) } else { remove_entity_tag(g, *tg, &name) };
                n += changed as i32;
            }
            let _ = names;
            if n == 0 {
                return Err(tr(&format!("commands.tag.{op}.failed"), vec![]));
            }
            let msg = if targets.len() == 1 {
                Component::translatable(format!("commands.tag.{op}.success.single"), vec![t(name), single(g)])
            } else {
                Component::translatable(format!("commands.tag.{op}.success.multiple"), vec![t(name), t(targets.len().to_string())])
            };
            success(g, s, msg, true);
            Ok(n)
        }
        _ => Err(not_implemented("/tag")),
    }
}

fn entity_tags(g: &Game, tg: Target) -> Vec<String> {
    match tg {
        Target::Player(i) => super::player_tags(&g.players[i].profile.id),
        Target::Entity { level, id } => {
            let l = &g.levels[level];
            l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)).map(|e| e.base.tags.clone()).unwrap_or_default()
        }
    }
}

/// vanilla `Entity.addTag` (at most 1024 tags)
fn add_entity_tag(g: &mut Game, tg: Target, name: &str) -> bool {
    match tg {
        Target::Player(i) => super::with_player_tags(&g.players[i].profile.id, |v| {
            if v.len() >= 1024 || v.iter().any(|x| x == name) {
                return false;
            }
            v.push(name.to_owned());
            true
        }),
        Target::Entity { level, id } => {
            let l = &mut g.levels[level];
            let Some(e) = l.entities.handle_of_id(id).and_then(|h| l.entities.get_mut(h)) else { return false };
            if e.base.tags.len() >= 1024 || e.base.tags.iter().any(|x| x == name) {
                return false;
            }
            e.base.tags.push(name.to_owned());
            true
        }
    }
}

fn remove_entity_tag(g: &mut Game, tg: Target, name: &str) -> bool {
    match tg {
        Target::Player(i) => super::with_player_tags(&g.players[i].profile.id, |v| {
            let before = v.len();
            v.retain(|x| x != name);
            v.len() != before
        }),
        Target::Entity { level, id } => {
            let l = &mut g.levels[level];
            let Some(e) = l.entities.handle_of_id(id).and_then(|h| l.entities.get_mut(h)) else { return false };
            let before = e.base.tags.len();
            e.base.tags.retain(|x| x != name);
            e.base.tags.len() != before
        }
    }
}

/// vanilla `WeatherCommand` (`ServerLevel.setWeatherParameters`; `-1` samples the vanilla
/// `RAIN_DELAY` / `RAIN_DURATION` / `THUNDER_DURATION` uniform ints with the overworld random)
fn weather(g: &mut Game, path: &[&str], c: &ParsedContext, s: &CmdSource) -> Res {
    let dur = opt_int(c, "duration", -1)?;
    let mut sample = |lo: i32, hi: i32| -> i32 { if dur == -1 { g.levels[0].random.next_int_bound(hi - lo + 1) + lo } else { dur } };
    let (clear, rain, raining, thundering, key) = match path.get(1) {
        Some(&"clear") => (sample(12000, 180000), 0, false, false, "commands.weather.set.clear"),
        Some(&"rain") => (0, sample(12000, 24000), true, false, "commands.weather.set.rain"),
        Some(&"thunder") => (0, sample(3600, 15600), true, true, "commands.weather.set.thunder"),
        _ => return Err(not_implemented("/weather")),
    };
    let w = &mut g.world.weather;
    w.clear_weather_time = clear;
    w.rain_time = rain;
    w.thunder_time = rain;
    w.raining = raining;
    w.thundering = thundering;
    success(g, s, Component::translatable(key, vec![]), true);
    Ok(clear.max(rain))
}

/// vanilla `EnchantCommand`
fn enchant(g: &mut Game, c: &ParsedContext, s: &CmdSource) -> Res {
    let targets = entities(g, c, s, "targets")?;
    let ench_id = exec::id(c, "enchantment")?;
    let res = crate::item::resources::get();
    let Some(ench) = res.enchantments.get(&ench_id) else {
        return Err(tr("argument.resource.not_found", vec![t(ench_id), t("minecraft:enchantment")]));
    };
    let level = opt_int(c, "level", 1)?;
    if level > ench.max_level {
        return Err(tr("commands.enchant.failed.level", vec![t(level.to_string()), t(ench.max_level.to_string())]));
    }
    let mut n = 0;
    let name = Component::translatable(format!("enchantment.{}", ench_id.replace(':', ".")), vec![]);
    for tg in &targets {
        let Target::Player(i) = *tg else {
            if targets.len() == 1 {
                return Err(tr("commands.enchant.failed.entity", vec![exec::display_name(g, *tg)]));
            }
            continue;
        };
        let slot = HOTBAR_START + g.players[i].selected;
        let item = g.players[i].inventory[slot].clone();
        if item.is_empty() {
            if targets.len() == 1 {
                return Err(tr("commands.enchant.failed.itemless", vec![t(g.players[i].profile.name.clone())]));
            }
            continue;
        }
        let existing = crate::predicate::enchantment_levels(item.component("minecraft:enchantments").as_deref());
        let compatible = existing.iter().all(|(e, _)| res.enchantments.get(e).is_none_or(|o| crate::enchant::are_compatible(o, ench)));
        if !ench.can_enchant(&item) || !compatible {
            if targets.len() == 1 {
                return Err(tr("commands.enchant.failed.incompatible", vec![item_display(&item)]));
            }
            continue;
        }
        let mut it = item;
        crate::enchant::enchant(&mut it, &ench_id, level);
        g.players[i].inventory[slot] = it;
        crate::game::inventory::send_slot(&mut g.players[i], slot);
        n += 1;
    }
    if n == 0 {
        return Err(tr("commands.enchant.failed", vec![]));
    }
    let full = Component::translatable("enchantment.level.".to_owned() + &level.to_string(), vec![]);
    let label = if ench.max_level == 1 { name } else { name.append(t(" ")).append(full) };
    let msg = if targets.len() == 1 {
        Component::translatable("commands.enchant.success.single", vec![label, exec::display_name(g, targets[0])])
    } else {
        Component::translatable("commands.enchant.success.multiple", vec![label, t(targets.len().to_string())])
    };
    success(g, s, msg, true);
    Ok(n)
}

/// vanilla `RecipeCommand` (`awardRecipes` / `resetRecipes`: counts are display entries)
fn recipe(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let give = path.get(1) == Some(&"give");
    let targets = players(g, c, s, "targets")?;
    let res = crate::item::resources::get();
    let recipes: Vec<String> = if c.has("recipe") {
        let id = exec::id(c, "recipe")?;
        if res.recipes.by_id(&id).is_none() {
            return Err(tr("recipe.notFound", vec![t(id)]));
        }
        vec![id]
    } else {
        // vanilla getLearnableRecipes: every non-special recipe
        res.recipes.iter().filter(|r| !r.is_special()).map(|r| r.id.clone()).collect()
    };
    let mut total = 0usize;
    for &i in &targets {
        total += if give {
            let li = g.players[i].level;
            let mut ctx = g.ctx(li);
            crate::advancement::recipe_book::award_recipes(&mut ctx, i, &recipes)
        } else {
            crate::advancement::recipe_book::take_recipes(&g.players[i], &recipes)
        };
    }
    let op = if give { "give" } else { "take" };
    if total == 0 {
        return Err(tr(&format!("commands.recipe.{op}.failed"), vec![]));
    }
    let msg = if targets.len() == 1 {
        Component::translatable(
            format!("commands.recipe.{op}.success.single"),
            vec![t(total.to_string()), t(g.players[targets[0]].profile.name.clone())],
        )
    } else {
        Component::translatable(format!("commands.recipe.{op}.success.multiple"), vec![t(total.to_string()), t(targets.len().to_string())])
    };
    success(g, s, msg, true);
    Ok(total as i32)
}

/// `true` when `b` is set.
pub fn flag(c: &ParsedContext, name: &str) -> bool {
    boolean(c, name).unwrap_or(false)
}

/// Resolve `profiles` for commands that take game profiles (unused helper kept for whitelist-like
/// commands implemented here later).
pub fn profile_names(g: &mut Game, c: &ParsedContext, s: &CmdSource, name: &str) -> exec::Res2<Vec<String>> {
    Ok(profiles(g, c, s, name)?.into_iter().map(|(_, n)| n).collect())
}

/// Score holder names (re-export for the score commands).
pub fn holders(g: &mut Game, c: &ParsedContext, s: &CmdSource, name: &str) -> exec::Res2<Vec<String>> {
    score_holders(g, c, s, name)
}

/// An existing objective's name.
pub fn objective(c: &ParsedContext, name: &str) -> exec::Res2<String> {
    objective_name(c, name)
}

/// Item stacks as NBT (for `data get` of players etc.).
pub fn stack_tag(s: &ItemStack) -> Tag {
    s.to_nbt().map(Tag::Compound).unwrap_or(Tag::Compound(Default::default()))
}
