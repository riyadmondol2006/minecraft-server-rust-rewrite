//! Commands (subset of vanilla `net.minecraft.server.commands`), with vanilla permission levels
//! and a matching Brigadier tree sent in `ClientboundCommandsPacket`.
// Command errors are chat components (as in vanilla), which are large; that is fine here.
#![allow(clippy::result_large_err)]

use mc_protocol::Component;
use mc_protocol::codec::WriteExt;
use mc_protocol::packets::play::{self, CommandNode, Commands, info_action, node_flags};
use mc_protocol::types::Vec3;
use tracing::info;
use uuid::Uuid;

use super::Game;
use super::player::Abilities;
use super::world::RuleValue;
use crate::config::lists::{IpBan, PlayerBan, now_string};
use crate::config::properties::{Difficulty, GameMode};

/// vanilla Commands levels
pub const ALL: i32 = 0;
pub const GAMEMASTERS: i32 = 2;
pub const ADMINS: i32 = 3;
pub const OWNERS: i32 = 4;

#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Console,
    Player(usize),
}

struct Ctx<'a> {
    g: &'a mut Game,
    src: Source,
}

impl Ctx<'_> {
    fn level(&self) -> i32 {
        match self.src {
            Source::Console => 4,
            Source::Player(i) => self.g.players[i].op_level,
        }
    }
    fn name(&self) -> String {
        match self.src {
            Source::Console => "Server".into(),
            Source::Player(i) => self.g.players[i].profile.name.clone(),
        }
    }
    fn reply(&self, c: Component) {
        reply(self.g, self.src, c);
    }
    /// vanilla: CommandSourceStack.sendSuccess(..., allowLogging) — also informs other ops.
    fn ok(&self, c: Component, broadcast: bool) {
        feedback(self.g, self.src, c, broadcast);
    }
    fn err(&self, c: Component) {
        self.reply(c.color("red"));
    }
}

/// Send a message to a command source (console: log line).
pub fn reply(g: &Game, src: Source, c: Component) {
    match src {
        Source::Console => info!("{}", c.to_plain()),
        Source::Player(i) => g.players[i].system_message(c),
    }
}

/// vanilla: CommandSourceStack.sendSuccess(..., allowLogging) — also informs other ops.
pub fn feedback(g: &Game, src: Source, c: Component, broadcast: bool) {
    reply(g, src, c.clone());
    if broadcast && g.world.rules.bool("minecraft:send_command_feedback") {
        let name = match src {
            Source::Console => "Server".to_owned(),
            Source::Player(i) => g.players[i].profile.name.clone(),
        };
        let admin = Component::translatable("chat.type.admin", vec![Component::text(name.clone()), c.clone()])
            .color("gray")
            .italic(true);
        for (j, p) in g.players.iter().enumerate() {
            if Source::Player(j) != src && p.op_level >= GAMEMASTERS {
                p.system_message(admin.clone());
            }
        }
        if src != Source::Console {
            info!("[{name}: {}]", c.to_plain());
        }
    }
}

fn tr(key: &str, args: Vec<Component>) -> Component {
    Component::translatable(key, args)
}
fn t(s: impl Into<String>) -> Component {
    Component::text(s)
}

pub fn execute_player(g: &mut Game, i: usize, line: &str) {
    dispatch(&mut Ctx { g, src: Source::Player(i) }, line);
}

pub fn execute_console(g: &mut Game, line: &str) {
    let line = line.trim().trim_start_matches('/');
    if line.is_empty() {
        return;
    }
    dispatch(&mut Ctx { g, src: Source::Console }, line);
}

struct Def {
    name: &'static str,
    aliases: &'static [&'static str],
    level: i32,
}

const DEFS: &[Def] = &[
    Def { name: "stop", aliases: &[], level: OWNERS },
    Def { name: "say", aliases: &[], level: GAMEMASTERS },
    Def { name: "teleport", aliases: &["tp"], level: GAMEMASTERS },
    Def { name: "gamemode", aliases: &[], level: GAMEMASTERS },
    Def { name: "time", aliases: &[], level: GAMEMASTERS },
    Def { name: "list", aliases: &[], level: ALL },
    Def { name: "op", aliases: &[], level: ADMINS },
    Def { name: "deop", aliases: &[], level: ADMINS },
    Def { name: "kick", aliases: &[], level: ADMINS },
    Def { name: "ban", aliases: &[], level: ADMINS },
    Def { name: "ban-ip", aliases: &[], level: ADMINS },
    Def { name: "pardon", aliases: &[], level: ADMINS },
    Def { name: "pardon-ip", aliases: &[], level: ADMINS },
    Def { name: "whitelist", aliases: &[], level: ADMINS },
    Def { name: "save-all", aliases: &[], level: OWNERS },
    Def { name: "save-on", aliases: &[], level: OWNERS },
    Def { name: "save-off", aliases: &[], level: OWNERS },
    Def { name: "difficulty", aliases: &[], level: GAMEMASTERS },
    Def { name: "seed", aliases: &[], level: GAMEMASTERS },
    Def { name: "give", aliases: &[], level: GAMEMASTERS },
    Def { name: "msg", aliases: &["tell", "w"], level: ALL },
    Def { name: "me", aliases: &[], level: ALL },
    Def { name: "help", aliases: &[], level: ALL },
    Def { name: "gamerule", aliases: &[], level: GAMEMASTERS },
    Def { name: "clear", aliases: &[], level: GAMEMASTERS },
    Def { name: "effect", aliases: &[], level: GAMEMASTERS },
    Def { name: "kill", aliases: &[], level: GAMEMASTERS },
    Def { name: "experience", aliases: &["xp"], level: GAMEMASTERS },
    Def { name: "spawnpoint", aliases: &[], level: GAMEMASTERS },
    // gameplay-architecture hook: `execute in <dimension> run tp` (game/dimension.rs)
    Def { name: "execute", aliases: &[], level: GAMEMASTERS },
    // real permission checks come from the [skins] config (mc-skins SkinCommand::authorize)
    Def { name: "skin", aliases: &[], level: ALL },
];

fn dispatch(ctx: &mut Ctx<'_>, line: &str) {
    let line = line.trim();
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    let name = name.to_lowercase();
    let name = name.strip_prefix("minecraft:").unwrap_or(&name).to_owned();
    let Some(def) = DEFS.iter().find(|d| d.name == name || d.aliases.contains(&name.as_str())) else {
        ctx.err(tr("command.unknown.command", vec![]));
        return;
    };
    if ctx.level() < def.level {
        // vanilla reports permission failures as unknown commands
        ctx.err(tr("command.unknown.command", vec![]));
        return;
    }
    let args: Vec<&str> = rest.split_whitespace().collect();
    let r = match def.name {
        "stop" => {
            ctx.ok(tr("commands.stop.stopping", vec![]), true);
            ctx.g.stopping = true;
            Ok(())
        }
        "say" => cmd_say(ctx, rest),
        "teleport" => cmd_tp(ctx, &args),
        "gamemode" => cmd_gamemode(ctx, &args),
        "time" => cmd_time(ctx, &args),
        "list" => cmd_list(ctx, &args),
        "op" => cmd_op(ctx, &args, true),
        "deop" => cmd_op(ctx, &args, false),
        "kick" => cmd_kick(ctx, &args, rest),
        "ban" => cmd_ban(ctx, &args, rest),
        "ban-ip" => cmd_ban_ip(ctx, &args, rest),
        "pardon" => cmd_pardon(ctx, &args),
        "pardon-ip" => cmd_pardon_ip(ctx, &args),
        "whitelist" => cmd_whitelist(ctx, &args),
        "save-all" => {
            ctx.ok(tr("commands.save.saving", vec![]), false);
            let flush = args.first() == Some(&"flush");
            ctx.g.save_all(flush, false);
            ctx.ok(tr("commands.save.success", vec![]), true);
            Ok(())
        }
        "save-on" => {
            ctx.g.autosave_enabled = true;
            ctx.ok(tr("commands.save.enabled", vec![]), true);
            Ok(())
        }
        "save-off" => {
            ctx.g.autosave_enabled = false;
            ctx.ok(tr("commands.save.disabled", vec![]), true);
            Ok(())
        }
        "difficulty" => cmd_difficulty(ctx, &args),
        "seed" => {
            let seed = ctx.g.world.seed;
            ctx.ok(tr("commands.seed.success", vec![t(seed.to_string())]), false);
            Ok(())
        }
        "give" => cmd_give(ctx, &args),
        "msg" => cmd_msg(ctx, &args, rest),
        "me" => cmd_me(ctx, rest),
        "help" => {
            let lvl = ctx.level();
            let names: Vec<&str> = DEFS.iter().filter(|d| d.level <= lvl).map(|d| d.name).collect();
            for n in names {
                ctx.reply(t(format!("/{n}")));
            }
            Ok(())
        }
        "gamerule" => cmd_gamerule(ctx, &args),
        "clear" => cmd_clear(ctx, &args),
        "effect" => Err(not_implemented("/effect: mob effects")),
        "kill" => Err(not_implemented("/kill: player death and respawn")),
        "experience" => Err(not_implemented("/xp: player experience")),
        "spawnpoint" => Err(not_implemented("/spawnpoint: player respawn points")),
        "execute" => super::dimension::execute_command(ctx.g, ctx.src, rest),
        "skin" => {
            let level = ctx.level();
            super::skins::execute(ctx.g, ctx.src, level, rest)
        }
        _ => Err(tr("command.unknown.command", vec![])),
    };
    if let Err(e) = r {
        ctx.err(e);
    }
}

type R = Result<(), Component>;

/// Explicit refusal for vanilla commands whose game mechanics mcrs does not have yet.
fn not_implemented(what: &str) -> Component {
    t(format!("not implemented yet in mcrs: {what}"))
}

fn usage(s: &str) -> Component {
    tr("command.unknown.argument", vec![]).append(t(format!(" (usage: {s})")))
}

/// Resolve an entity/player argument: name, UUID, @s, @a, @p, @r (no selector arguments).
fn targets(ctx: &Ctx<'_>, arg: &str) -> Result<Vec<usize>, Component> {
    let g = &*ctx.g;
    let all: Vec<usize> = (0..g.players.len()).collect();
    let r = match arg {
        "@a" | "@e" => all,
        "@s" => match ctx.src {
            Source::Player(i) => vec![i],
            Source::Console => vec![],
        },
        "@p" => match ctx.src {
            Source::Player(i) => vec![i],
            Source::Console => all.into_iter().take(1).collect(),
        },
        "@r" => {
            use rand::seq::SliceRandom;
            all.choose(&mut rand::thread_rng()).copied().into_iter().collect()
        }
        s if s.starts_with('@') => return Err(tr("argument.entity.selector.unknown", vec![t(s.to_owned())])),
        s => {
            if let Ok(u) = Uuid::parse_str(s) {
                g.players.iter().position(|p| p.profile.id == u).into_iter().collect()
            } else {
                g.find_player(s).into_iter().collect()
            }
        }
    };
    if r.is_empty() {
        return Err(tr("argument.entity.notfound.player", vec![]));
    }
    Ok(r)
}

/// Resolve a game profile argument (online player, or user cache entry, or offline UUID).
fn profile_arg(ctx: &Ctx<'_>, arg: &str) -> Result<Vec<(Uuid, String)>, Component> {
    if arg.starts_with('@') {
        return Ok(targets(ctx, arg)?.into_iter().map(|i| (ctx.g.players[i].profile.id, ctx.g.players[i].profile.name.clone())).collect());
    }
    if let Some(i) = ctx.g.find_player(arg) {
        return Ok(vec![(ctx.g.players[i].profile.id, ctx.g.players[i].profile.name.clone())]);
    }
    if let Some(e) = ctx.g.shared.lists.lock().usercache.by_name(arg) {
        return Ok(vec![e]);
    }
    if !ctx.g.shared.props.read().online_mode && mc_protocol::profile::is_valid_player_name(arg) {
        return Ok(vec![(mc_protocol::profile::offline_uuid(arg), arg.to_owned())]);
    }
    Err(tr("argument.player.unknown", vec![]))
}

fn cmd_say(ctx: &mut Ctx<'_>, msg: &str) -> R {
    if msg.is_empty() {
        return Err(usage("/say <message>"));
    }
    let chat_type = ctx.g.shared.data.id("minecraft:chat_type", "minecraft:say_command").unwrap_or(0);
    info!("[{}] {msg}", ctx.name());
    ctx.g.broadcast(&play::DisguisedChat {
        message: t(msg.to_owned()),
        chat_type: play::ChatTypeBound { chat_type, name: t(ctx.name()), target: None },
    });
    Ok(())
}

fn cmd_me(ctx: &mut Ctx<'_>, msg: &str) -> R {
    let chat_type = ctx.g.shared.data.id("minecraft:chat_type", "minecraft:emote_command").unwrap_or(0);
    info!("* {} {msg}", ctx.name());
    ctx.g.broadcast(&play::DisguisedChat {
        message: t(msg.to_owned()),
        chat_type: play::ChatTypeBound { chat_type, name: t(ctx.name()), target: None },
    });
    Ok(())
}

fn cmd_msg(ctx: &mut Ctx<'_>, args: &[&str], rest: &str) -> R {
    let Some(target) = args.first() else { return Err(usage("/msg <targets> <message>")) };
    let msg = rest.trim_start().strip_prefix(target).unwrap_or("").trim();
    if msg.is_empty() {
        return Err(usage("/msg <targets> <message>"));
    }
    let ids = targets(ctx, target)?;
    let incoming = ctx.g.shared.data.id("minecraft:chat_type", "minecraft:msg_command_incoming").unwrap_or(0);
    let outgoing = ctx.g.shared.data.id("minecraft:chat_type", "minecraft:msg_command_outgoing").unwrap_or(0);
    for i in ids {
        let to = ctx.g.players[i].profile.name.clone();
        ctx.g.players[i].send(&play::DisguisedChat {
            message: t(msg.to_owned()),
            chat_type: play::ChatTypeBound { chat_type: incoming, name: t(ctx.name()), target: None },
        });
        match ctx.src {
            Source::Player(s) => ctx.g.players[s].send(&play::DisguisedChat {
                message: t(msg.to_owned()),
                chat_type: play::ChatTypeBound { chat_type: outgoing, name: t(ctx.name()), target: Some(t(to)) },
            }),
            Source::Console => info!("You whisper to {to}: {msg}"),
        }
    }
    Ok(())
}

fn parse_coord(s: &str, base: f64, center: bool) -> Result<f64, Component> {
    if let Some(rel) = s.strip_prefix('~') {
        let off = if rel.is_empty() { 0.0 } else { rel.parse::<f64>().map_err(|_| tr("argument.pos.missing.double", vec![]))? };
        return Ok(base + off);
    }
    let v: f64 = s.parse().map_err(|_| tr("argument.pos.missing.double", vec![]))?;
    // vanilla WorldCoordinate: integer block coords are centred (x/z +0.5)
    Ok(if center && !s.contains('.') { v + 0.5 } else { v })
}

fn cmd_tp(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let me = match ctx.src {
        Source::Player(i) => Some(i),
        Source::Console => None,
    };
    let (who, dest): (Vec<usize>, &[&str]) = match args.len() {
        1 => (me.into_iter().collect(), args),
        3 => (me.into_iter().collect(), args),
        2 | 4 | 5 | 6 => (targets(ctx, args[0])?, &args[1..]),
        _ => return Err(usage("/tp <destination> | <x y z> | <targets> <destination|x y z>")),
    };
    if who.is_empty() {
        return Err(tr("permissions.requires.player", vec![]));
    }
    let tick = ctx.g.tick;
    if dest.len() == 1 {
        let to = targets(ctx, dest[0])?;
        let t0 = to[0];
        let (pos, yr, xr) = (ctx.g.players[t0].pos, ctx.g.players[t0].y_rot, ctx.g.players[t0].x_rot);
        let to_name = ctx.g.players[t0].profile.name.clone();
        for &i in &who {
            ctx.g.players[i].teleport(tick, pos, yr, xr);
            ctx.g.update_view(i);
        }
        let n = who.len();
        let msg = if n == 1 {
            tr("commands.teleport.success.entity.single", vec![t(ctx.g.players[who[0]].profile.name.clone()), t(to_name)])
        } else {
            tr("commands.teleport.success.entity.multiple", vec![t(n.to_string()), t(to_name)])
        };
        ctx.ok(msg, true);
        return Ok(());
    }
    if dest.len() < 3 {
        return Err(usage("/tp <x y z>"));
    }
    for &i in &who {
        let p = &ctx.g.players[i];
        let x = parse_coord(dest[0], p.pos.x, true)?;
        let y = parse_coord(dest[1], p.pos.y, false)?;
        let z = parse_coord(dest[2], p.pos.z, true)?;
        if !(x.abs() <= 3.0E7 && y.abs() <= 2.0E7 && z.abs() <= 3.0E7) {
            return Err(tr("commands.teleport.invalidPosition", vec![]));
        }
        let yr = dest.get(3).and_then(|s| s.parse::<f32>().ok()).unwrap_or(p.y_rot);
        let xr = dest.get(4).and_then(|s| s.parse::<f32>().ok()).unwrap_or(p.x_rot);
        ctx.g.players[i].teleport(tick, Vec3::new(x, y, z), yr, xr);
        ctx.g.update_view(i);
        let name = ctx.g.players[i].profile.name.clone();
        ctx.ok(
            tr(
                "commands.teleport.success.location.single",
                vec![t(name), t(format!("{x:.2}")), t(format!("{y:.2}")), t(format!("{z:.2}"))],
            ),
            true,
        );
    }
    Ok(())
}

/// vanilla: ServerPlayer.setGameMode + GameModeCommand.logGamemodeChange
pub fn set_game_mode(g: &mut Game, i: usize, mode: GameMode) -> bool {
    let p = &mut g.players[i];
    if p.game_mode == mode {
        return false;
    }
    p.previous_game_mode = Some(p.game_mode);
    p.game_mode = mode;
    p.abilities = Abilities::for_mode(mode, p.abilities.flying);
    p.send(&play::GameEvent { event: play::game_event::CHANGE_GAME_MODE, param: mode as i32 as f32 });
    p.send(&p.abilities.packet());
    let entry = p.info_entry(true);
    g.broadcast(&play::PlayerInfoUpdate { actions: info_action::UPDATE_GAME_MODE, entries: vec![entry] });
    true
}

fn cmd_gamemode(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let Some(mode) = args.first().and_then(|m| GameMode::parse(m)).filter(|_| args[0].parse::<i32>().is_err()) else {
        return Err(usage("/gamemode <survival|creative|adventure|spectator> [targets]"));
    };
    let who = match args.get(1) {
        Some(a) => targets(ctx, a)?,
        None => match ctx.src {
            Source::Player(i) => vec![i],
            Source::Console => return Err(tr("permissions.requires.player", vec![])),
        },
    };
    let mode_c = tr(&format!("gameMode.{}", mode.name()), vec![]);
    for i in who {
        if set_game_mode(ctx.g, i, mode) {
            if ctx.src == Source::Player(i) {
                ctx.ok(tr("commands.gamemode.success.self", vec![mode_c.clone()]), true);
            } else {
                ctx.g.players[i].system_message(tr("gameMode.changed", vec![mode_c.clone()]));
                let name = ctx.g.players[i].profile.name.clone();
                ctx.ok(tr("commands.gamemode.success.other", vec![t(name), mode_c.clone()]), true);
            }
        }
    }
    Ok(())
}

/// vanilla TimeArgument: number with optional unit suffix (d = 24000, s = 20, t = 1).
fn parse_time(s: &str) -> Option<i64> {
    let (num, mul) = match s.chars().last()? {
        'd' => (&s[..s.len() - 1], 24000.0),
        's' => (&s[..s.len() - 1], 20.0),
        't' => (&s[..s.len() - 1], 1.0),
        _ => (s, 1.0),
    };
    let v: f64 = num.parse().ok()?;
    Some((v * mul).round() as i64)
}

fn cmd_time(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let clock = "minecraft:overworld";
    let cur = ctx.g.world.clock_ticks(clock);
    match args {
        ["set", v] => {
            // vanilla 26.3: numbers set the clock's total ticks; names are time markers.
            let marker = match *v {
                "day" => Some(1000),
                "noon" => Some(6000),
                "night" => Some(13000),
                "midnight" => Some(18000),
                _ => None,
            };
            let new = match marker {
                Some(m) => {
                    let mut n = cur.div_euclid(24000) * 24000 + m;
                    if n <= cur {
                        n += 24000;
                    }
                    n
                }
                None => parse_time(v).ok_or_else(|| usage("/time set <time|day|noon|night|midnight>"))?,
            };
            ctx.g.world.set_clock(clock, new);
            let p = ctx.g.time_packet();
            ctx.g.broadcast(&p);
            ctx.ok(tr("commands.time.set.absolute", vec![t(clock), t(new.to_string())]), true);
            Ok(())
        }
        ["add", v] => {
            let d = parse_time(v).ok_or_else(|| usage("/time add <time>"))?;
            let new = cur + d;
            ctx.g.world.set_clock(clock, new);
            let p = ctx.g.time_packet();
            ctx.g.broadcast(&p);
            ctx.ok(tr("commands.time.set.absolute", vec![t(clock), t(new.to_string())]), true);
            Ok(())
        }
        ["query", "gametime"] => {
            ctx.ok(tr("commands.time.query.gametime", vec![t(ctx.g.world.game_time.to_string())]), false);
            Ok(())
        }
        ["query", "time"] | ["query", "daytime"] => {
            ctx.ok(tr("commands.time.query", vec![t(cur.to_string())]), false);
            Ok(())
        }
        ["query", "day"] => {
            ctx.ok(tr("commands.time.query", vec![t(cur.div_euclid(24000).to_string())]), false);
            Ok(())
        }
        _ => Err(usage("/time <set|add|query> ...")),
    }
}

fn cmd_list(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let max = ctx.g.shared.props.read().max_players;
    let names: Vec<String> = ctx
        .g
        .players
        .iter()
        .map(|p| if args.first() == Some(&"uuids") { format!("{} ({})", p.profile.name, p.profile.id) } else { p.profile.name.clone() })
        .collect();
    ctx.ok(
        tr(
            "commands.list.players",
            vec![t(names.len().to_string()), t(max.to_string()), t(names.join(", "))],
        ),
        false,
    );
    Ok(())
}

fn cmd_op(ctx: &mut Ctx<'_>, args: &[&str], add: bool) -> R {
    let Some(a) = args.first() else { return Err(usage(if add { "/op <targets>" } else { "/deop <targets>" })) };
    let profiles = profile_arg(ctx, a)?;
    let op_level = ctx.g.shared.props.read().op_permission_level;
    let mut changed = 0;
    for (id, name) in profiles {
        let did = {
            let mut lists = ctx.g.shared.lists.lock();
            let was = lists.ops.get(&id).is_some();
            if add && !was {
                lists.ops.add(&id, &name, op_level, false);
            } else if !add && was {
                lists.ops.remove(&id);
            }
            let _ = lists.ops.save();
            was != add
        };
        if did {
            changed += 1;
            ctx.ok(tr(if add { "commands.op.success" } else { "commands.deop.success" }, vec![t(name.clone())]), true);
            ctx.g.shared.notify(
                if add { "minecraft:notification/operators/added" } else { "minecraft:notification/operators/removed" },
                serde_json::json!({ "player": { "id": id.to_string(), "name": name } }),
            );
            if let Some(i) = ctx.g.players.iter().position(|p| p.profile.id == id) {
                let lvl = if add { op_level } else { 0 };
                refresh_permissions(ctx.g, i, lvl);
            }
        }
    }
    if changed == 0 {
        return Err(tr(if add { "commands.op.failed" } else { "commands.deop.failed" }, vec![]));
    }
    Ok(())
}

/// vanilla: PlayerList.sendPlayerPermissionLevel (entity event + commands tree)
pub fn refresh_permissions(g: &mut Game, i: usize, level: i32) {
    let p = &mut g.players[i];
    p.op_level = level;
    p.send(&play::EntityEvent { entity_id: p.entity_id, event: (24 + level.clamp(0, 4)) as i8 });
    let pkt = commands_packet_for(&g.shared, level);
    g.players[i].send(&pkt);
}

fn reason_after(rest: &str, first: &str) -> Option<String> {
    let r = rest.trim_start().strip_prefix(first)?.trim();
    (!r.is_empty()).then(|| r.to_owned())
}

fn cmd_kick(ctx: &mut Ctx<'_>, args: &[&str], rest: &str) -> R {
    let Some(a) = args.first() else { return Err(usage("/kick <targets> [reason]")) };
    let reason = reason_after(rest, a)
        .map(Component::text)
        .unwrap_or_else(|| tr("multiplayer.disconnect.kicked", vec![]));
    let mut who = targets(ctx, a)?;
    who.sort_unstable();
    for i in who.into_iter().rev() {
        let name = ctx.g.players[i].profile.name.clone();
        ctx.g.players[i].out.disconnect(reason.clone());
        ctx.g.remove_player(i, &format!("Kicked: {}", reason.to_plain()));
        ctx.ok(tr("commands.kick.success", vec![t(name), reason.clone()]), true);
    }
    Ok(())
}

fn cmd_ban(ctx: &mut Ctx<'_>, args: &[&str], rest: &str) -> R {
    let Some(a) = args.first() else { return Err(usage("/ban <targets> [reason]")) };
    let reason = reason_after(rest, a).unwrap_or_else(|| "Banned by an operator.".into());
    let profiles = profile_arg(ctx, a)?;
    let source = ctx.name();
    for (id, name) in profiles {
        ctx.g.shared.lists.lock().banned_players.add(PlayerBan {
            uuid: id.to_string(),
            name: name.clone(),
            created: now_string(),
            source: source.clone(),
            expires: "forever".into(),
            reason: reason.clone(),
        });
        let _ = ctx.g.shared.lists.lock().banned_players.save();
        ctx.g.shared.notify(
            "minecraft:notification/bans/added",
            serde_json::json!({ "player": { "id": id.to_string(), "name": name } }),
        );
        ctx.ok(tr("commands.ban.success", vec![t(name.clone()), t(reason.clone())]), true);
        if let Some(i) = ctx.g.players.iter().position(|p| p.profile.id == id) {
            ctx.g.players[i].out.disconnect(tr("multiplayer.disconnect.banned", vec![]));
            ctx.g.remove_player(i, "banned");
        }
    }
    Ok(())
}

fn cmd_ban_ip(ctx: &mut Ctx<'_>, args: &[&str], rest: &str) -> R {
    let Some(a) = args.first() else { return Err(usage("/ban-ip <target|ip> [reason]")) };
    let reason = reason_after(rest, a).unwrap_or_else(|| "Banned by an operator.".into());
    let ip = if a.parse::<std::net::IpAddr>().is_ok() {
        a.to_string()
    } else {
        let i = targets(ctx, a)?[0];
        ctx.g.players[i].addr.ip().to_string()
    };
    ctx.g.shared.lists.lock().banned_ips.add(IpBan {
        ip: ip.clone(),
        created: now_string(),
        source: ctx.name(),
        expires: "forever".into(),
        reason: reason.clone(),
    });
    let _ = ctx.g.shared.lists.lock().banned_ips.save();
    let mut victims: Vec<usize> =
        ctx.g.players.iter().enumerate().filter(|(_, p)| p.addr.ip().to_string() == ip).map(|(i, _)| i).collect();
    ctx.ok(tr("commands.banip.success", vec![t(ip.clone()), t(reason)]), true);
    victims.sort_unstable();
    for i in victims.into_iter().rev() {
        ctx.g.players[i].out.disconnect(tr("multiplayer.disconnect.ip_banned", vec![]));
        ctx.g.remove_player(i, "ip banned");
    }
    ctx.g.shared.notify("minecraft:notification/ip_bans/added", serde_json::json!({ "player": { "ip": ip } }));
    Ok(())
}

fn cmd_pardon(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let Some(a) = args.first() else { return Err(usage("/pardon <targets>")) };
    let profiles = profile_arg(ctx, a)?;
    for (id, name) in profiles {
        let removed = ctx.g.shared.lists.lock().banned_players.remove(&id);
        if !removed {
            return Err(tr("commands.pardon.failed", vec![]));
        }
        let _ = ctx.g.shared.lists.lock().banned_players.save();
        ctx.ok(tr("commands.pardon.success", vec![t(name)]), true);
    }
    Ok(())
}

fn cmd_pardon_ip(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let Some(ip) = args.first() else { return Err(usage("/pardon-ip <ip>")) };
    if ip.parse::<std::net::IpAddr>().is_err() {
        return Err(tr("commands.pardonip.invalid", vec![]));
    }
    if !ctx.g.shared.lists.lock().banned_ips.remove(ip) {
        return Err(tr("commands.pardonip.failed", vec![]));
    }
    let _ = ctx.g.shared.lists.lock().banned_ips.save();
    ctx.ok(tr("commands.pardonip.success", vec![t(ip.to_string())]), true);
    Ok(())
}

fn cmd_whitelist(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    match args {
        ["on"] | ["off"] => {
            let on = args[0] == "on";
            let mut props = ctx.g.shared.props.write();
            if props.white_list == on {
                return Err(tr(if on { "commands.whitelist.alreadyOn" } else { "commands.whitelist.alreadyOff" }, vec![]));
            }
            props.set("white-list", if on { "true" } else { "false" });
            let _ = props.store(&ctx.g.shared.dir.join("server.properties"));
            drop(props);
            ctx.ok(tr(if on { "commands.whitelist.enabled" } else { "commands.whitelist.disabled" }, vec![]), true);
            Ok(())
        }
        ["list"] => {
            let names: Vec<String> = ctx.g.shared.lists.lock().whitelist.entries.iter().map(|e| e.name.clone()).collect();
            if names.is_empty() {
                ctx.ok(tr("commands.whitelist.none", vec![]), false);
            } else {
                ctx.ok(tr("commands.whitelist.list", vec![t(names.len().to_string()), t(names.join(", "))]), false);
            }
            Ok(())
        }
        ["add", who] | ["remove", who] => {
            let add = args[0] == "add";
            for (id, name) in profile_arg(ctx, who)? {
                let changed = {
                    let mut l = ctx.g.shared.lists.lock();
                    let c = if add { l.whitelist.add(&id, &name) } else { l.whitelist.remove(&id) };
                    let _ = l.whitelist.save();
                    c
                };
                if !changed {
                    return Err(tr(if add { "commands.whitelist.add.failed" } else { "commands.whitelist.remove.failed" }, vec![]));
                }
                ctx.g.shared.notify(
                    if add { "minecraft:notification/allowlist/added" } else { "minecraft:notification/allowlist/removed" },
                    serde_json::json!({ "player": { "id": id.to_string(), "name": name } }),
                );
                ctx.ok(tr(if add { "commands.whitelist.add.success" } else { "commands.whitelist.remove.success" }, vec![t(name)]), true);
            }
            Ok(())
        }
        ["reload"] => {
            let dir = ctx.g.shared.dir.clone();
            let mut l = ctx.g.shared.lists.lock();
            if let Ok(w) = crate::config::lists::UserList::load(&dir.join("whitelist.json")) {
                l.whitelist = w;
            }
            drop(l);
            ctx.ok(tr("commands.whitelist.reloaded", vec![]), true);
            Ok(())
        }
        _ => Err(usage("/whitelist <on|off|list|add|remove|reload>")),
    }
}

fn cmd_difficulty(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    match args.first() {
        None => {
            let d = ctx.g.world.difficulty;
            ctx.ok(tr("commands.difficulty.query", vec![tr(&format!("options.difficulty.{}", d.name()), vec![])]), false);
            Ok(())
        }
        Some(s) => {
            let d = ["peaceful", "easy", "normal", "hard"]
                .iter()
                .position(|n| n == s)
                .and_then(|i| Difficulty::from_id(i as i32))
                .ok_or_else(|| usage("/difficulty [peaceful|easy|normal|hard]"))?;
            if ctx.g.world.difficulty == d {
                return Err(tr("commands.difficulty.failure", vec![t(d.name())]));
            }
            ctx.g.world.difficulty = d;
            let locked = ctx.g.world.difficulty_locked;
            ctx.g.broadcast(&play::ChangeDifficulty { difficulty: d as i32, locked });
            ctx.ok(tr("commands.difficulty.success", vec![tr(&format!("options.difficulty.{}", d.name()), vec![])]), true);
            Ok(())
        }
    }
}

/// vanilla: GiveCommand (`/give <targets> <item> [count]`, count 1..=maxStack*100).
fn cmd_give(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let (Some(who), Some(item)) = (args.first(), args.get(1)) else { return Err(usage("/give <targets> <item> [count]")) };
    let base = item.split('[').next().unwrap_or(item);
    if base.len() != item.len() {
        return Err(not_implemented("item components in /give"));
    }
    let name = mc_registry::qualified(base);
    let id = mc_data::registries::ITEM
        .id_of(&name)
        .filter(|_| name != "minecraft:air")
        .ok_or_else(|| tr("argument.item.id.invalid", vec![t(item.to_string())]))? as i32;
    let count: i32 = match args.get(2) {
        None => 1,
        Some(c) => c.parse::<i32>().ok().filter(|c| *c >= 1).ok_or_else(|| usage("/give <targets> <item> [count]"))?,
    };
    let max = mc_data::properties::Item::from_id(id as u32).map(|i| i.max_stack_size() as i32).unwrap_or(64).max(1);
    let display = tr(&format!("item.{}", name.replace(':', ".")), vec![]);
    if count > max * 100 {
        return Err(tr("commands.give.failed.toomanyitems", vec![t((max * 100).to_string()), display]));
    }
    let who = targets(ctx, who)?;
    // vanilla drops what does not fit as an item entity; mcrs has no item entities yet.
    if who.iter().any(|&i| super::admin::capacity(&ctx.g.players[i], id) < count as i64) {
        return Err(not_implemented("/give: dropping items that do not fit into the inventory"));
    }
    for &i in &who {
        super::admin::add_items(&mut ctx.g.players[i], id, count);
    }
    let msg = if who.len() == 1 {
        let name = ctx.g.players[who[0]].profile.name.clone();
        tr("commands.give.success.single", vec![t(count.to_string()), display, t(name)])
    } else {
        tr("commands.give.success.multiple", vec![t(count.to_string()), display, t(who.len().to_string())])
    };
    ctx.ok(msg, true);
    Ok(())
}

/// vanilla: ClearInventoryCommands (`/clear [targets] [item] [maxCount]`).
fn cmd_clear(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let who = match args.first() {
        Some(a) => targets(ctx, a)?,
        None => match ctx.src {
            Source::Player(i) => vec![i],
            Source::Console => return Err(tr("permissions.requires.player", vec![])),
        },
    };
    let item = match args.get(1) {
        None | Some(&"*") => None,
        Some(s) if s.starts_with('#') || s.contains('[') => return Err(not_implemented("/clear: item tags and component predicates")),
        Some(s) => Some(
            mc_data::registries::ITEM
                .id_of(&mc_registry::qualified(s))
                .ok_or_else(|| tr("argument.item.id.invalid", vec![t(s.to_string())]))? as i32,
        ),
    };
    let max = match args.get(2) {
        None => -1,
        Some(m) => m.parse::<i32>().ok().filter(|m| *m >= 0).ok_or_else(|| usage("/clear [targets] [item] [maxCount]"))?,
    };
    let mut total = 0;
    let mut hit = Vec::new();
    for &i in &who {
        let n = super::admin::clear_items(&mut ctx.g.players[i], item, max);
        total += n;
        if n > 0 {
            hit.push(i);
        }
    }
    if total == 0 {
        let name = |i: usize| t(ctx.g.players[i].profile.name.clone());
        return Err(if who.len() == 1 {
            tr("clear.failed.single", vec![name(who[0])])
        } else {
            tr("clear.failed.multiple", vec![t(who.len().to_string())])
        });
    }
    let (single, multiple) =
        if max == 0 { ("commands.clear.test.single", "commands.clear.test.multiple") } else { ("commands.clear.success.single", "commands.clear.success.multiple") };
    let msg = if hit.len() == 1 {
        tr(single, vec![t(total.to_string()), t(ctx.g.players[hit[0]].profile.name.clone())])
    } else {
        tr(multiple, vec![t(total.to_string()), t(hit.len().to_string())])
    };
    ctx.ok(msg, true);
    Ok(())
}

fn cmd_gamerule(ctx: &mut Ctx<'_>, args: &[&str]) -> R {
    let Some(key) = args.first() else { return Err(usage("/gamerule <rule> [value]")) };
    let key = mc_registry::qualified(key);
    let Some(cur) = ctx.g.world.rules.get(&key).cloned() else {
        return Err(tr("commands.gamerule.unknown", vec![t(key)]));
    };
    match args.get(1) {
        None => {
            let v = match cur {
                RuleValue::Bool(b) => b.to_string(),
                RuleValue::Int(i) => i.to_string(),
            };
            ctx.ok(tr("commands.gamerule.query", vec![t(key), t(v)]), false);
        }
        Some(v) => {
            let val = match cur {
                RuleValue::Bool(_) => RuleValue::Bool(v.parse::<bool>().map_err(|_| usage("true|false"))?),
                RuleValue::Int(_) => RuleValue::Int(v.parse::<i32>().map_err(|_| usage("<integer>"))?),
            };
            ctx.g.world.rules.set(&key, val).map_err(Component::text)?;
            ctx.g.shared.notify(
                "minecraft:notification/gamerules/updated",
                serde_json::json!({ "gamerule": super::rpc::rule_json(&key, ctx.g.world.rules.get(&key).unwrap()) }),
            );
            ctx.ok(tr("commands.gamerule.set", vec![t(key), t(v.to_string())]), true);
        }
    }
    Ok(())
}

// ---- command tree ---------------------------------------------------------------------------

/// Brigadier parser with its network properties (vanilla `ArgumentTypeInfo.serializeToNetwork`).
#[derive(Clone)]
enum Parser {
    /// StringArgumentType: 0 single word, 1 quotable phrase, 2 greedy phrase
    String(i32),
    /// IntegerArgumentType with optional min/max
    Int(Option<i32>, Option<i32>),
    /// EntityArgument (single, players only)
    Entity(bool, bool),
    GameProfile,
    Vec3,
    Message,
    GameMode,
    /// TimeArgument min ticks
    Time(i32),
    ItemStack,
    ItemPredicate,
    Bool,
}

impl Parser {
    fn encode(&self) -> (i32, Vec<u8>) {
        let reg = &mc_data::registries::COMMAND_ARGUMENT_TYPE;
        let id = |n: &str| reg.id_of(n).unwrap_or(0) as i32;
        let mut props = Vec::new();
        let pid = match self {
            Parser::String(mode) => {
                props.put_varint(*mode);
                id("brigadier:string")
            }
            Parser::Int(min, max) => {
                let flags = (min.is_some() as u8) | ((max.is_some() as u8) << 1);
                props.put_u8(flags);
                if let Some(m) = min {
                    props.put_i32(*m);
                }
                if let Some(m) = max {
                    props.put_i32(*m);
                }
                id("brigadier:integer")
            }
            Parser::Entity(single, players) => {
                props.put_u8((*single as u8) | ((*players as u8) << 1));
                id("minecraft:entity")
            }
            Parser::GameProfile => id("minecraft:game_profile"),
            Parser::Vec3 => id("minecraft:vec3"),
            Parser::Message => id("minecraft:message"),
            Parser::GameMode => id("minecraft:gamemode"),
            Parser::Time(min) => {
                props.put_i32(*min);
                id("minecraft:time")
            }
            Parser::ItemStack => id("minecraft:item_stack"),
            Parser::ItemPredicate => id("minecraft:item_predicate"),
            Parser::Bool => id("brigadier:bool"),
        };
        (pid, props)
    }
}

struct TreeBuilder {
    nodes: Vec<CommandNode>,
}

impl TreeBuilder {
    fn add(&mut self, parent: usize, mut node: CommandNode) -> usize {
        let i = self.nodes.len();
        node.children.clear();
        self.nodes.push(node);
        self.nodes[parent].children.push(i as i32);
        i
    }
    fn lit(&mut self, parent: usize, name: &str, exec: bool, restricted: bool) -> usize {
        let mut flags = node_flags::LITERAL;
        if exec {
            flags |= node_flags::EXECUTABLE;
        }
        if restricted {
            flags |= node_flags::RESTRICTED;
        }
        self.add(parent, CommandNode { flags, children: vec![], redirect: 0, name: name.into(), parser: None, suggestions: None })
    }
    fn arg(&mut self, parent: usize, name: &str, p: Parser, exec: bool, restricted: bool) -> usize {
        let mut flags = node_flags::ARGUMENT;
        if exec {
            flags |= node_flags::EXECUTABLE;
        }
        if restricted {
            flags |= node_flags::RESTRICTED;
        }
        self.add(
            parent,
            CommandNode { flags, children: vec![], redirect: 0, name: name.into(), parser: Some(p.encode()), suggestions: None },
        )
    }
    fn redirect(&mut self, parent: usize, name: &str, to: usize, restricted: bool) {
        let mut flags = node_flags::LITERAL | node_flags::REDIRECT;
        if restricted {
            flags |= node_flags::RESTRICTED;
        }
        self.add(parent, CommandNode { flags, children: vec![], redirect: to as i32, name: name.into(), parser: None, suggestions: None });
    }
}

/// Commands packet including `/skin` (shown per the live `[skins]` config, like the mod's
/// `requires(canUseSkinCommand || canUseConfigCommand)`).
pub fn commands_packet_for(shared: &crate::shared::Shared, level: i32) -> Commands {
    let mut c = commands_packet(level);
    if let (Some(cfg), Some(syntax)) = (super::skins::command_visible(shared, level), super::skins::command_syntax(shared)) {
        add_skin_tree(&mut c, &cfg, &syntax, level);
    }
    c
}

/// `/skin` nodes (SkinCommand.register): set <provider> [variant] <arg> [targets], clear/reset
/// [targets], refresh, config reload.
fn add_skin_tree(c: &mut Commands, cfg: &mc_skins::SkinsConfig, syntax: &mc_skins::CommandSyntax, level: i32) {
    use Parser::*;
    let mut b = TreeBuilder { nodes: std::mem::take(&mut c.nodes) };
    let use_skin = cfg.command.enabled && level >= cfg.command.permission_level;
    let targets = level >= cfg.command.targets_permission_level;
    let skin = b.lit(0, "skin", false, cfg.command.permission_level > ALL);
    if use_skin {
        for name in ["clear", "reset"] {
            let n = b.lit(skin, name, true, false);
            if targets {
                b.arg(n, "targets", GameProfile, true, false);
            }
        }
        b.lit(skin, "refresh", true, false);
        if !syntax.providers.is_empty() {
            let set = b.lit(skin, "set", false, false);
            for p in &syntax.providers {
                let pn = b.lit(set, &p.name, false, false);
                let mut parents = vec![pn];
                if p.has_variant {
                    for v in ["classic", "slim"] {
                        parents.push(b.lit(pn, v, false, false));
                    }
                }
                for parent in parents {
                    let a = b.arg(parent, &p.argument_name, String(1), true, false);
                    if targets {
                        b.arg(a, "targets", GameProfile, true, false);
                    }
                }
            }
        }
    }
    if level >= OWNERS {
        let cfgn = b.lit(skin, "config", false, true);
        b.lit(cfgn, "reload", true, true);
    }
    c.nodes = b.nodes;
}

/// Commands packet for a player with `level` permissions (only usable commands are sent).
pub fn commands_packet(level: i32) -> Commands {
    let mut b = TreeBuilder {
        nodes: vec![CommandNode { flags: node_flags::ROOT, children: vec![], redirect: 0, name: std::string::String::new(), parser: None, suggestions: None }],
    };
    let ok = |l: i32| level >= l;
    let r = |l: i32| l > ALL;
    use Parser::*;
    if ok(OWNERS) {
        b.lit(0, "stop", true, true);
        let s = b.lit(0, "save-all", true, true);
        b.lit(s, "flush", true, true);
        b.lit(0, "save-on", true, true);
        b.lit(0, "save-off", true, true);
    }
    if ok(GAMEMASTERS) {
        let s = b.lit(0, "say", false, true);
        b.arg(s, "message", Message, true, true);
        let tp = b.lit(0, "teleport", false, true);
        b.arg(tp, "location", Vec3, true, true);
        let dest = b.arg(tp, "destination", Entity(true, false), true, true);
        let _ = dest;
        let targets = b.arg(tp, "targets", Entity(false, false), false, true);
        b.arg(targets, "location", Vec3, true, true);
        b.arg(targets, "destination", Entity(true, false), true, true);
        b.redirect(0, "tp", tp, true);
        let gm = b.lit(0, "gamemode", false, true);
        let gma = b.arg(gm, "gamemode", GameMode, true, true);
        b.arg(gma, "target", Entity(false, true), true, true);
        let time = b.lit(0, "time", false, true);
        let set = b.lit(time, "set", false, true);
        for m in ["day", "noon", "night", "midnight"] {
            b.lit(set, m, true, true);
        }
        b.arg(set, "time", Time(0), true, true);
        let add = b.lit(time, "add", false, true);
        b.arg(add, "time", Time(i32::MIN), true, true);
        let q = b.lit(time, "query", false, true);
        for m in ["daytime", "gametime", "day", "time"] {
            b.lit(q, m, true, true);
        }
        let d = b.lit(0, "difficulty", true, true);
        for m in ["peaceful", "easy", "normal", "hard"] {
            b.lit(d, m, true, true);
        }
        b.lit(0, "seed", true, true);
        let give = b.lit(0, "give", false, true);
        let gt = b.arg(give, "targets", Entity(false, true), false, true);
        let gi = b.arg(gt, "item", ItemStack, true, true);
        b.arg(gi, "count", Int(Some(1), None), true, true);
        let clear = b.lit(0, "clear", true, true);
        let ct = b.arg(clear, "targets", Entity(false, true), true, true);
        let ci = b.arg(ct, "item", ItemPredicate, true, true);
        b.arg(ci, "maxCount", Int(Some(0), None), true, true);
        let gr = b.lit(0, "gamerule", false, true);
        for (k, v) in super::world::DEFAULT_RULES {
            let short = k.strip_prefix("minecraft:").unwrap_or(k);
            let n = b.lit(gr, short, true, true);
            match v {
                RuleValue::Bool(_) => b.arg(n, "value", Bool, true, true),
                RuleValue::Int(_) => b.arg(n, "value", Int(None, None), true, true),
            };
        }
    }
    if ok(ADMINS) {
        for name in ["op", "deop", "pardon"] {
            let n = b.lit(0, name, false, true);
            b.arg(n, "targets", GameProfile, true, true);
        }
        let k = b.lit(0, "kick", false, true);
        let kt = b.arg(k, "targets", Entity(false, true), true, true);
        b.arg(kt, "reason", Message, true, true);
        let ban = b.lit(0, "ban", false, true);
        let bt = b.arg(ban, "targets", GameProfile, true, true);
        b.arg(bt, "reason", Message, true, true);
        let bi = b.lit(0, "ban-ip", false, true);
        let bit = b.arg(bi, "target", String(0), true, true);
        b.arg(bit, "reason", Message, true, true);
        let pi = b.lit(0, "pardon-ip", false, true);
        b.arg(pi, "target", String(0), true, true);
        let wl = b.lit(0, "whitelist", false, true);
        for m in ["on", "off", "list", "reload"] {
            b.lit(wl, m, true, true);
        }
        for m in ["add", "remove"] {
            let n = b.lit(wl, m, false, true);
            b.arg(n, "targets", GameProfile, true, true);
        }
    }
    let l = b.lit(0, "list", true, r(ALL));
    b.lit(l, "uuids", true, false);
    let msg = b.lit(0, "msg", false, false);
    let mt = b.arg(msg, "targets", Entity(false, true), false, false);
    b.arg(mt, "message", Message, true, false);
    b.redirect(0, "tell", msg, false);
    b.redirect(0, "w", msg, false);
    let me = b.lit(0, "me", false, false);
    b.arg(me, "action", String(2), true, false);
    b.lit(0, "help", true, false);
    Commands { nodes: b.nodes, root: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_shapes() {
        let all = commands_packet(4);
        let none = commands_packet(0);
        assert!(all.nodes.len() > none.nodes.len());
        // every child index is valid
        for n in &all.nodes {
            for c in &n.children {
                assert!((*c as usize) < all.nodes.len());
            }
        }
        let mut w = Vec::new();
        mc_protocol::Encode::encode(&all, &mut w);
        assert!(!w.is_empty());
        // non-ops get no /stop
        assert!(!none.nodes.iter().any(|n| n.name == "stop"));
    }

    #[test]
    fn parser_names_exist() {
        let reg = &mc_data::registries::COMMAND_ARGUMENT_TYPE;
        for n in [
            "brigadier:string", "brigadier:integer", "brigadier:bool", "minecraft:entity", "minecraft:game_profile",
            "minecraft:vec3", "minecraft:message", "minecraft:gamemode", "minecraft:time", "minecraft:item_stack",
            "minecraft:item_predicate",
        ] {
            assert!(reg.id_of(n).is_some(), "{n} missing from command_argument_type");
        }
    }

    /// Re-parse our tree the way the vanilla client does (ClientboundCommandsPacket.readNode +
    /// each parser's deserializeFromNetwork) and require exact consumption.
    #[test]
    fn tree_parses_like_the_client() {
        use mc_protocol::Reader;
        let reg = &mc_data::registries::COMMAND_ARGUMENT_TYPE;
        let name_of = |id: i32| reg.name_of(id as u32).unwrap();
        let mut w = Vec::new();
        let mut tree = commands_packet(4);
        add_skin_tree(&mut tree, &mc_skins::SkinsConfig::default(), &skin_syntax(), 4);
        mc_protocol::Encode::encode(&tree, &mut w);
        let mut r = Reader::new(&w);
        let n = r.varint().unwrap();
        for _ in 0..n {
            let flags = r.u8().unwrap();
            let kids = r.varint().unwrap();
            for _ in 0..kids {
                let c = r.varint().unwrap();
                assert!(c >= 0 && c < n);
            }
            if flags & 8 != 0 {
                r.varint().unwrap();
            }
            match flags & 3 {
                1 => {
                    r.string(32767).unwrap();
                }
                2 => {
                    r.string(32767).unwrap();
                    let pid = r.varint().unwrap();
                    match name_of(pid) {
                        "brigadier:integer" => {
                            let f = r.u8().unwrap();
                            if f & 1 != 0 {
                                r.i32().unwrap();
                            }
                            if f & 2 != 0 {
                                r.i32().unwrap();
                            }
                        }
                        "brigadier:string" => assert!((0..3).contains(&r.varint().unwrap())),
                        "minecraft:entity" => assert!(r.u8().unwrap() < 4),
                        "minecraft:time" => {
                            r.i32().unwrap();
                        }
                        "brigadier:bool" | "minecraft:game_profile" | "minecraft:vec3" | "minecraft:message"
                        | "minecraft:gamemode" | "minecraft:item_stack" | "minecraft:item_predicate" => {}
                        other => panic!("unexpected parser {other}"),
                    }
                    if flags & 16 != 0 {
                        r.string(32767).unwrap();
                    }
                }
                _ => {}
            }
        }
        let root = r.varint().unwrap();
        assert_eq!(root, 0);
        assert!(r.is_empty(), "{} trailing bytes", r.remaining());
    }

    fn names(c: &Commands) -> Vec<&str> {
        c.nodes.iter().map(|n| n.name.as_str()).collect()
    }

    fn skin_syntax() -> mc_skins::CommandSyntax {
        use mc_skins::command::ProviderSyntax;
        let p = |name: &str, arg: &str, has_variant| ProviderSyntax {
            name: name.into(),
            parameter: mc_skins::ParameterType::Username,
            argument_name: arg.into(),
            has_variant,
        };
        mc_skins::CommandSyntax { providers: vec![p("mojang", "username", false), p("web", "url", true)] }
    }

    #[test]
    fn skin_tree_follows_permissions() {
        let cfg = mc_skins::SkinsConfig::default();
        let mut c = commands_packet(0);
        let base_targets = names(&c).iter().filter(|x| **x == "targets").count();
        add_skin_tree(&mut c, &cfg, &skin_syntax(), 0);
        let n = names(&c);
        for want in ["skin", "set", "mojang", "username", "web", "classic", "slim", "url", "clear", "reset", "refresh"] {
            assert!(n.contains(&want), "{want} missing");
        }
        assert_eq!(n.iter().filter(|x| **x == "targets").count(), base_targets, "level 0 cannot target others");
        assert!(!n.contains(&"config"), "config reload needs level 4");
        let mut c4 = commands_packet(4);
        add_skin_tree(&mut c4, &cfg, &skin_syntax(), 4);
        let n4 = names(&c4);
        assert!(n4.contains(&"config") && n4.contains(&"reload"));
        assert!(n4.iter().filter(|x| **x == "targets").count() >= 5);
        // still a valid tree for the client
        for node in &c4.nodes {
            for ch in &node.children {
                assert!((*ch as usize) < c4.nodes.len());
            }
        }
        let mut w = Vec::new();
        mc_protocol::Encode::encode(&c4, &mut w);
        assert!(!w.is_empty());
    }

    #[test]
    fn time_units() {
        assert_eq!(parse_time("1d"), Some(24000));
        assert_eq!(parse_time("5s"), Some(100));
        assert_eq!(parse_time("13000"), Some(13000));
        assert_eq!(parse_time("x"), None);
    }
}
