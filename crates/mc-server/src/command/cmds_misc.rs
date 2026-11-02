//! `/advancement`, `/title`, `/playsound` (vanilla `AdvancementCommands`, `TitleCommand`,
//! `PlaySoundCommand`).
//!
//! OWNERSHIP: agent C.

use mc_data::packets::play::clientbound as cb;
use mc_protocol::{Component, WriteExt, packet};

use super::args::Arg;
use super::exec::{self, Res, arg, players, success, t, tr};
use super::source::CmdSource;
use super::source::Target;
use super::tree::ParsedContext;
use crate::game::Game;

packet! {
    /// vanilla ClientboundClearTitlesPacket
    ClearTitles = cb::CLEAR_TITLES, "clear_titles" { reset_times: bool }
}
packet! {
    /// vanilla ClientboundSetSubtitleTextPacket
    SetSubtitleText = cb::SET_SUBTITLE_TEXT, "set_subtitle_text" { text: Component }
}
packet! {
    /// vanilla ClientboundSetTitlesAnimationPacket (ticks)
    SetTitlesAnimation = cb::SET_TITLES_ANIMATION, "set_titles_animation" { fade_in: i32, stay: i32, fade_out: i32 }
}

fn player_name(g: &Game, i: usize) -> Component {
    exec::display_name(g, Target::Player(i))
}

// ---- /advancement ------------------------------------------------------------------------------

/// vanilla `Advancement.name(holder)`: the title in brackets (frame colour), else the id
fn advancement_name(a: &crate::advancement::tree::Advancement) -> Component {
    match &a.display {
        Some(d) => {
            Component::translatable("chat.square_brackets", vec![d.title.clone()]).color(if d.frame == 1 { "dark_purple" } else { "green" })
        }
        None => t(a.id.clone()),
    }
}

/// vanilla `AdvancementCommands.getAdvancements(advancement, mode)`
fn selection(m: &crate::advancement::tree::Manager, adv: usize, mode: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut parents = Vec::new();
    if mode == "until" || mode == "through" {
        let mut p = m.parent[adv];
        while let Some(i) = p {
            parents.push(i);
            p = m.parent[i];
        }
        parents.reverse();
        out.extend(parents);
    }
    fn descendants(m: &crate::advancement::tree::Manager, i: usize, out: &mut Vec<usize>) {
        out.push(i);
        for &c in &m.children[i] {
            descendants(m, c, out);
        }
    }
    if mode == "from" || mode == "through" {
        descendants(m, adv, &mut out);
    } else {
        out.push(adv);
    }
    out
}

pub fn advancement(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let grant = path.get(1) == Some(&"grant");
    let action = if grant { "grant" } else { "revoke" };
    let targets = players(g, c, s, "targets")?;
    let res = crate::item::resources::get();
    let m = &res.advancements;
    let mode = path.get(3).copied().unwrap_or("everything");
    let list: Vec<usize> = if mode == "everything" {
        (0..m.list.len()).collect()
    } else {
        let id = mc_registry::qualified(&exec::id(c, "advancement")?);
        let Some(i) = m.get(&id) else { return Err(tr("advancement.advancementNotFound", vec![t(id)])) };
        if mode == "only" && c.has("criterion") {
            let crit = exec::string(c, "criterion")?;
            if !m.list[i].requirements.iter().flatten().any(|x| *x == crit) {
                return Err(tr("commands.advancement.criterionNotFound", vec![advancement_name(&m.list[i]), t(crit)]));
            }
            let mut n = 0;
            for &p in &targets {
                let mut ctx = g.ctx(g.players[p].level);
                let changed = if grant {
                    crate::advancement::progress::award(&mut ctx, p, i, &crit)
                } else {
                    crate::advancement::progress::revoke(&mut ctx, p, i, &crit)
                };
                n += changed as i32;
            }
            let to = if grant { "to" } else { "from" };
            let who = if targets.len() == 1 { player_name(g, targets[0]) } else { t(targets.len().to_string()) };
            let one = if targets.len() == 1 { "one" } else { "many" };
            if n == 0 {
                return Err(tr(
                    &format!("commands.advancement.{action}.criterion.{to}.{one}.failure"),
                    vec![t(crit), advancement_name(&m.list[i]), who],
                ));
            }
            success(
                g,
                s,
                Component::translatable(
                    format!("commands.advancement.{action}.criterion.{to}.{one}.success"),
                    vec![t(crit), advancement_name(&m.list[i]), who],
                ),
                true,
            );
            return Ok(n);
        }
        selection(m, i, mode)
    };
    let mut n = 0;
    for &p in &targets {
        for &a in &list {
            let mut ctx = g.ctx(g.players[p].level);
            // vanilla Action.perform: grant only unfinished, revoke only started
            let uuid = ctx.players[p].profile.id;
            let prog = crate::advancement::progress::progress_of(&uuid, &m.list[a].id);
            let done = prog.as_ref().is_some_and(|pr| pr.is_done(&m.list[a].requirements));
            let started = prog.as_ref().is_some_and(|pr| pr.has_progress());
            if (grant && done) || (!grant && !started) {
                continue;
            }
            if crate::advancement::progress::set_all(&mut ctx, p, a, grant) {
                n += 1;
            }
        }
    }
    let to = if grant { "to" } else { "from" };
    let (what_key, what) = if list.len() == 1 { ("one", advancement_name(&m.list[list[0]])) } else { ("many", t(list.len().to_string())) };
    let (who_key, who) = if targets.len() == 1 { ("one", player_name(g, targets[0])) } else { ("many", t(targets.len().to_string())) };
    if n == 0 {
        return Err(tr(&format!("commands.advancement.{action}.{what_key}.{to}.{who_key}.failure"), vec![what, who]));
    }
    success(
        g,
        s,
        Component::translatable(format!("commands.advancement.{action}.{what_key}.{to}.{who_key}.success"), vec![what, who]),
        true,
    );
    Ok(n)
}

// ---- /title -----------------------------------------------------------------------------------------

fn component_arg(c: &ParsedContext, name: &str) -> Component {
    match arg(c, name) {
        Ok(Arg::Component(tag)) => Component::from_nbt(tag).unwrap_or_else(|_| t("")),
        _ => t(""),
    }
}

/// vanilla `TitleCommand` (components are not resolved for selectors / scores yet)
pub fn title(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let targets = players(g, c, s, "targets")?;
    let kind = path.get(2).copied().unwrap_or("");
    let n = targets.len();
    let msg = |single: &str, multi: &str, g: &Game| {
        if n == 1 {
            Component::translatable(single.to_owned(), vec![player_name(g, targets[0])])
        } else {
            Component::translatable(multi.to_owned(), vec![t(n.to_string())])
        }
    };
    match kind {
        "clear" | "reset" => {
            for &p in &targets {
                g.players[p].send(&ClearTitles { reset_times: kind == "reset" });
            }
            let m = if kind == "clear" {
                msg("commands.title.cleared.single", "commands.title.cleared.multiple", g)
            } else {
                msg("commands.title.reset.single", "commands.title.reset.multiple", g)
            };
            success(g, s, m, true);
        }
        "title" | "subtitle" | "actionbar" => {
            let text = component_arg(c, "title");
            for &p in &targets {
                match kind {
                    "title" => g.players[p].send(&mc_protocol::packets::play::SetTitleText { text: text.clone() }),
                    "subtitle" => g.players[p].send(&SetSubtitleText { text: text.clone() }),
                    _ => g.players[p].send(&mc_protocol::packets::play::SetActionBarText { text: text.clone() }),
                }
            }
            let m = msg(&format!("commands.title.show.{kind}.single"), &format!("commands.title.show.{kind}.multiple"), g);
            success(g, s, m, true);
        }
        "times" => {
            let time = |name: &str| match arg(c, name) {
                Ok(Arg::Time(v)) => *v,
                _ => 0,
            };
            let (fi, st, fo) = (time("fadeIn"), time("stay"), time("fadeOut"));
            for &p in &targets {
                g.players[p].send(&SetTitlesAnimation { fade_in: fi, stay: st, fade_out: fo });
            }
            let m = msg("commands.title.times.single", "commands.title.times.multiple", g);
            success(g, s, m, true);
        }
        _ => return Err(exec::not_implemented("/title")),
    }
    Ok(n as i32)
}

// ---- /playsound ------------------------------------------------------------------------------------

fn source_id(name: &str) -> i32 {
    match name {
        "music" => 1,
        "record" => 2,
        "weather" => 3,
        "block" => 4,
        "hostile" => 5,
        "neutral" => 6,
        "player" => 7,
        "ambient" => 8,
        "voice" => 9,
        "ui" => 10,
        _ => 0,
    }
}

/// vanilla `PlaySoundCommand.playSound` (a direct variable-range sound event)
pub fn playsound(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> Res {
    let sound = mc_registry::qualified(&exec::id(c, "sound")?);
    let source = path.get(2).map(|n| source_id(n)).unwrap_or(0);
    let targets = if c.has("targets") { players(g, c, s, "targets")? } else { vec![exec::source_player(s)?] };
    let pos = if c.has("pos") { exec::vec3(g, c, s, "pos")? } else { s.pos };
    let volume = if c.has("volume") { exec::float(c, "volume")? } else { 1.0 };
    let pitch = if c.has("pitch") { exec::float(c, "pitch")? } else { 1.0 };
    let min_volume = if c.has("minVolume") { exec::float(c, "minVolume")? } else { 0.0 };
    // vanilla SoundEvent.getRange: 16 × volume above 1
    let range = if volume > 1.0 { 16.0 * volume } else { 16.0 } as f64;
    let max_dist_sqr = range * range;
    let seed = g.levels[s.level].random.next_long();
    let mut count = 0;
    for &p in &targets {
        let pl = &g.players[p];
        if pl.level != s.level {
            continue;
        }
        let (dx, dy, dz) = (pos.x - pl.pos.x, pos.y - pl.pos.y, pos.z - pl.pos.z);
        let dist_sqr = dx * dx + dy * dy + dz * dz;
        let (mut at, mut vol) = (pos, volume);
        if dist_sqr > max_dist_sqr {
            if min_volume <= 0.0 {
                continue;
            }
            let d = dist_sqr.sqrt();
            at = mc_protocol::types::Vec3::new(pl.pos.x + dx / d * 2.0, pl.pos.y + dy / d * 2.0, pl.pos.z + dz / d * 2.0);
            vol = min_volume;
        }
        let mut w = Vec::new();
        w.put_varint(cb::SOUND);
        // Holder.direct(SoundEvent.createVariableRangeEvent(id)): holder id 0, id, no fixed range
        w.put_varint(0);
        w.put_str(&sound);
        w.put_bool(false);
        w.put_varint(source);
        w.put_i32((at.x * 8.0) as i32);
        w.put_i32((at.y * 8.0) as i32);
        w.put_i32((at.z * 8.0) as i32);
        w.put_f32(vol);
        w.put_f32(pitch);
        w.put_i64(seed);
        pl.out.send_payload(w);
        count += 1;
    }
    if count == 0 {
        return Err(tr("commands.playsound.failed", vec![]));
    }
    let m = if targets.len() == 1 {
        Component::translatable("commands.playsound.success.single", vec![t(sound), player_name(g, targets[0])])
    } else {
        Component::translatable("commands.playsound.success.multiple", vec![t(sound), t(targets.len().to_string())])
    };
    success(g, s, m, true);
    Ok(count)
}

// ---- /reload ------------------------------------------------------------------------------------

/// vanilla `ReloadCommand` for agent C's reloadable resources (loot tables, predicates, item
/// modifiers, recipes, advancements, functions; world data packs rediscovered). Registries and
/// tags are not reloaded (they come from the startup data).
pub fn reload(g: &mut Game, s: &CmdSource) -> Res {
    success(g, s, Component::translatable("commands.reload.success", vec![]), true);
    let problems = crate::item::resources::reload();
    if problems > 0 {
        tracing::warn!("reload: {problems} data pack problems (see the log above)");
    }
    // vanilla PlayerList.reloadResources: recipes and the recipe book are resent
    for p in &g.players {
        crate::advancement::recipe_book::send_on_join(p);
    }
    Ok(0)
}
