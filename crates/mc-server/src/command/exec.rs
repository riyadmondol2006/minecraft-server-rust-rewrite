//! Command execution (vanilla `Commands.performCommand`, Brigadier `ContextChain`, the
//! `/execute` modifiers of `ExecuteCommand`) and argument accessors used by the command
//! implementations in `cmds.rs`.
//!
//! A parsed line is a chain of contexts (redirects): every context but the last is a modifier
//! that maps each source to zero or more sources (`execute as/at/if/...`, `run`); the last one
//! runs the command once per source. Errors are reported unless the chain has forked (vanilla
//! `handleError(..., forked)`).
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, Tag};
use mc_protocol::Component;
use mc_protocol::types::{BlockPos, Vec3};

use super::args::{Arg, Coordinates, ScoreHolder};
use super::reader::{CResult, CmdError};
use super::selector::Selector;
use super::source::{CmdSource, Target};
use super::tree::{self, ParsedContext};
use crate::game::Game;

pub type Res = CResult<i32>;
pub type Res2<T> = CResult<T>;

pub fn tr(key: &str, args: Vec<Component>) -> CmdError {
    CmdError::tr(key, args)
}
pub fn t(s: impl Into<String>) -> Component {
    Component::text(s)
}
/// Explicit refusal for vanilla commands whose game mechanics mcrs does not have yet.
pub fn not_implemented(what: &str) -> CmdError {
    CmdError::new(t(format!("not implemented yet in mcrs: {what}")))
}

// ---- output ------------------------------------------------------------------------------------

/// vanilla `CommandSourceStack.sendSuccess(message, broadcast)`
pub fn success(g: &Game, src: &CmdSource, c: Component, broadcast: bool) {
    if src.silent {
        return;
    }
    crate::game::commands::feedback(g, src.output, c, broadcast);
}

/// vanilla `sendFailure` (red)
pub fn failure(g: &Game, src: &CmdSource, c: Component) {
    if src.silent {
        return;
    }
    crate::game::commands::reply(g, src.output, c.color("red"));
}

/// vanilla `sendFailure(fromMessage(e))` + context line for syntax errors
pub fn report(g: &Game, src: &CmdSource, e: &CmdError) {
    if src.silent {
        return;
    }
    for line in tree::failure_lines(e) {
        crate::game::commands::reply(g, src.output, line);
    }
}

// ---- argument accessors -----------------------------------------------------------------------

pub fn arg<'c>(c: &'c ParsedContext, name: &str) -> CResult<&'c Arg> {
    c.arg(name).ok_or_else(|| CmdError::new(t(format!("missing argument {name}"))))
}
pub fn int(c: &ParsedContext, name: &str) -> CResult<i32> {
    match arg(c, name)? {
        Arg::Int(v) => Ok(*v),
        Arg::Time(v) => Ok(*v),
        _ => Err(CmdError::new(t(format!("argument {name} is not an integer")))),
    }
}
pub fn opt_int(c: &ParsedContext, name: &str, default: i32) -> CResult<i32> {
    if c.has(name) { int(c, name) } else { Ok(default) }
}
pub fn float(c: &ParsedContext, name: &str) -> CResult<f32> {
    match arg(c, name)? {
        Arg::Float(v) => Ok(*v),
        Arg::Double(v) => Ok(*v as f32),
        Arg::Int(v) => Ok(*v as f32),
        _ => Err(CmdError::new(t(format!("argument {name} is not a number")))),
    }
}
pub fn double(c: &ParsedContext, name: &str) -> CResult<f64> {
    match arg(c, name)? {
        Arg::Double(v) => Ok(*v),
        Arg::Float(v) => Ok(*v as f64),
        Arg::Int(v) => Ok(*v as f64),
        _ => Err(CmdError::new(t(format!("argument {name} is not a number")))),
    }
}
pub fn boolean(c: &ParsedContext, name: &str) -> CResult<bool> {
    match arg(c, name)? {
        Arg::Bool(v) => Ok(*v),
        _ => Err(CmdError::new(t(format!("argument {name} is not a boolean")))),
    }
}
pub fn string(c: &ParsedContext, name: &str) -> CResult<String> {
    match arg(c, name)? {
        Arg::Str(s) | Arg::Name(s) | Arg::Id(s) => Ok(s.clone()),
        Arg::Message(s, _) => Ok(s.clone()),
        _ => Err(CmdError::new(t(format!("argument {name} is not a string")))),
    }
}
pub fn id(c: &ParsedContext, name: &str) -> CResult<String> {
    match arg(c, name)? {
        Arg::Id(s) | Arg::TagId(s) => Ok(s.clone()),
        _ => Err(CmdError::new(t(format!("argument {name} is not an id")))),
    }
}
pub fn compound(c: &ParsedContext, name: &str) -> CResult<Compound> {
    match arg(c, name)? {
        Arg::Compound(v) => Ok(v.clone()),
        _ => Err(CmdError::new(t(format!("argument {name} is not a compound")))),
    }
}
pub fn selector<'c>(c: &'c ParsedContext, name: &str) -> CResult<&'c Selector> {
    match arg(c, name)? {
        Arg::Entity(s) | Arg::Profile(s) => Ok(s),
        _ => Err(CmdError::new(t(format!("argument {name} is not a selector")))),
    }
}

/// vanilla `EntityArgument.getEntities` (non-empty)
pub fn entities(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Vec<Target>> {
    let v = selector(c, name)?.find_entities(g, src)?;
    if v.is_empty() {
        return Err(tr("argument.entity.notfound.entity", vec![]));
    }
    Ok(v)
}
/// vanilla `EntityArgument.getOptionalEntities`
pub fn optional_entities(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Vec<Target>> {
    selector(c, name)?.find_entities(g, src)
}
/// vanilla `EntityArgument.getEntity`
pub fn entity(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Target> {
    selector(c, name)?.find_single_entity(g, src)
}
/// vanilla `EntityArgument.getPlayers` (non-empty)
pub fn players(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Vec<usize>> {
    let v = selector(c, name)?.find_players(g, src)?;
    if v.is_empty() {
        return Err(tr("argument.entity.notfound.player", vec![]));
    }
    Ok(v)
}
/// vanilla `EntityArgument.getPlayer`
pub fn player(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<usize> {
    selector(c, name)?.find_single_player(g, src)
}
/// vanilla `CommandSourceStack.getPlayerOrException`
pub fn source_player(src: &CmdSource) -> CResult<usize> {
    match src.entity {
        Some(Target::Player(i)) => Ok(i),
        _ => Err(tr("permissions.requires.player", vec![])),
    }
}
/// vanilla `CommandSourceStack.getEntityOrException`
pub fn source_entity(src: &CmdSource) -> CResult<Target> {
    src.entity.ok_or_else(|| tr("permissions.requires.entity", vec![]))
}

/// vanilla `GameProfileArgument.getGameProfiles`: online players by selector, or a name looked up
/// among online players / the user cache.
pub fn profiles(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Vec<(uuid::Uuid, String)>> {
    let sel = selector(c, name)?;
    if sel.uses_selector {
        let v = sel.find_players(g, src)?;
        if v.is_empty() {
            return Err(tr("argument.entity.notfound.player", vec![]));
        }
        return Ok(v.into_iter().map(|i| (g.players[i].profile.id, g.players[i].profile.name.clone())).collect());
    }
    let n = sel.player_name.clone().unwrap_or_default();
    if let Some(i) = g.find_player(&n) {
        return Ok(vec![(g.players[i].profile.id, g.players[i].profile.name.clone())]);
    }
    match g.shared.lists.lock().usercache.by_name(&n) {
        Some(e) => Ok(vec![e]),
        None => Err(tr("argument.player.unknown", vec![])),
    }
}

/// Score holder names (vanilla `ScoreHolderArgument.getNames`; `*` = all tracked holders).
pub fn score_holders(g: &mut Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Vec<String>> {
    match arg(c, name)? {
        Arg::ScoreHolder(ScoreHolder::All) => {
            let v: Vec<String> = super::scoreboard::with(|sb| sb.scores.keys().cloned().collect());
            if v.is_empty() {
                return Err(tr("argument.scoreHolder.empty", vec![]));
            }
            Ok(v)
        }
        Arg::ScoreHolder(ScoreHolder::Name(n)) => Ok(vec![n.clone()]),
        Arg::ScoreHolder(ScoreHolder::Selector(s)) => {
            let v = s.find_entities(g, src)?;
            if v.is_empty() {
                return Err(tr("argument.entity.notfound.entity", vec![]));
            }
            Ok(v.into_iter().map(|t| score_name(g, t)).collect())
        }
        _ => Err(CmdError::new(t(format!("argument {name} is not a score holder")))),
    }
}

/// vanilla `Entity.getScoreboardName`: player name, else the UUID string.
pub fn score_name(g: &Game, t: Target) -> String {
    match t {
        Target::Player(i) => g.players[i].profile.name.clone(),
        Target::Entity { level, id } => {
            let l = &g.levels[level];
            l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)).map(|e| e.base.uuid.to_string()).unwrap_or_default()
        }
    }
}

/// Display name component of a target (vanilla `getDisplayName`, simplified to the plain name).
pub fn display_name(g: &Game, tg: Target) -> Component {
    match tg {
        Target::Player(i) => t_name(&g.players[i].profile.name),
        Target::Entity { level, id } => {
            let l = &g.levels[level];
            let Some(e) = l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)) else { return t("") };
            match e.base.raw.get("CustomName") {
                Some(n) => t(super::text::tag_plain(n)),
                None => {
                    let ty = mc_data::registries::ENTITY_TYPE.name_of(e.base.kind.0 as u32).unwrap_or("minecraft:pig");
                    let key = format!("entity.{}", ty.replace(':', "."));
                    Component::translatable(key, vec![])
                }
            }
        }
    }
}

fn t_name(n: &str) -> Component {
    t(n.to_owned())
}

/// Position/level/rotation of a target.
pub fn target_pos(g: &Game, t: Target) -> Option<(usize, Vec3, f32, f32)> {
    match t {
        Target::Player(i) => g.players.get(i).map(|p| (p.level, p.pos, p.y_rot, p.x_rot)),
        Target::Entity { level, id } => {
            let l = g.levels.get(level)?;
            let e = l.entities.get(l.entities.handle_of_id(id)?)?;
            Some((level, e.base.pos, e.base.y_rot, e.base.x_rot))
        }
    }
}

/// vanilla `Coordinates.getPosition`
pub fn position(g: &Game, c: &Coordinates, src: &CmdSource) -> Vec3 {
    match *c {
        Coordinates::World(x, y, z) => Vec3::new(x.get(src.pos.x), y.get(src.pos.y), z.get(src.pos.z)),
        Coordinates::Local(left, up, forwards) => {
            use crate::physics::{mth_cos, mth_sin};
            let pos = src.anchor_pos(g);
            let (rx, ry) = src.rot;
            let k = 0.017453292f32;
            let y_cos = mth_cos(((ry + 90.0) * k) as f64);
            let y_sin = mth_sin(((ry + 90.0) * k) as f64);
            let x_cos = mth_cos((-rx * k) as f64);
            let x_sin = mth_sin((-rx * k) as f64);
            let x_cos_up = mth_cos(((-rx + 90.0) * k) as f64);
            let x_sin_up = mth_sin(((-rx + 90.0) * k) as f64);
            let fw = [(y_cos * x_cos) as f64, x_sin as f64, (y_sin * x_cos) as f64];
            let upv = [(y_cos * x_cos_up) as f64, x_sin_up as f64, (y_sin * x_cos_up) as f64];
            // left = forwards × up, scaled by -1
            let cross = [fw[1] * upv[2] - fw[2] * upv[1], fw[2] * upv[0] - fw[0] * upv[2], fw[0] * upv[1] - fw[1] * upv[0]];
            let lv = [-cross[0], -cross[1], -cross[2]];
            Vec3::new(
                pos.x + (fw[0] * forwards + upv[0] * up + lv[0] * left),
                pos.y + (fw[1] * forwards + upv[1] * up + lv[1] * left),
                pos.z + (fw[2] * forwards + upv[2] * up + lv[2] * left),
            )
        }
    }
}

pub fn vec3(g: &Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<Vec3> {
    match arg(c, name)? {
        Arg::Coords(co) => Ok(position(g, co, src)),
        _ => Err(CmdError::new(t(format!("argument {name} is not a position")))),
    }
}

/// vanilla `BlockPosArgument.getBlockPos` (no loaded check)
pub fn block_pos(g: &Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<BlockPos> {
    let v = vec3(g, c, src, name)?;
    Ok(crate::predicate::block::block_pos_containing(v.x, v.y, v.z))
}

/// vanilla `BlockPosArgument.getLoadedBlockPos`
pub fn loaded_block_pos(g: &Game, c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<BlockPos> {
    let p = block_pos(g, c, src, name)?;
    let l = &g.levels[src.level];
    if !l.is_loaded(mc_world::ChunkPos::new(p.x >> 4, p.z >> 4)) {
        return Err(tr("argument.pos.unloaded", vec![]));
    }
    let (min, h) = (l.dim.min_y, l.dim.height as i32);
    if p.y < min || p.y >= min + h {
        return Err(tr("argument.pos.outofworld", vec![]));
    }
    Ok(p)
}

/// vanilla `RotationArgument.getRotation` → (xRot, yRot)
pub fn rotation(c: &ParsedContext, src: &CmdSource, name: &str) -> CResult<(f32, f32)> {
    match arg(c, name)? {
        Arg::Coords(Coordinates::World(yaw, _, pitch)) => Ok((pitch.get(src.rot.0 as f64) as f32, yaw.get(src.rot.1 as f64) as f32)),
        Arg::Coords(Coordinates::Local(..)) => Ok((0.0, 0.0)),
        _ => Err(CmdError::new(t(format!("argument {name} is not a rotation")))),
    }
}

/// vanilla `DimensionArgument.getDimension`
pub fn dimension(g: &Game, c: &ParsedContext, name: &str) -> CResult<usize> {
    let d = id(c, name)?;
    g.level_index(&d).ok_or_else(|| tr("argument.dimension.invalid", vec![t(d)]))
}

// ---- the result store (`execute store`) ------------------------------------------------------

#[derive(Clone, Debug)]
pub enum StoreKind {
    Score { holders: Vec<String>, objective: String },
    Storage { id: String, path: super::nbt_path::NbtPath, ty: String, scale: f64 },
    Block { pos: BlockPos, path: super::nbt_path::NbtPath, ty: String, scale: f64 },
    Entity { target: Target, path: super::nbt_path::NbtPath, ty: String, scale: f64 },
    Bossbar { id: String, max: bool },
}

#[derive(Clone, Debug)]
pub struct Store {
    /// `store result` (else `store success`)
    pub result: bool,
    pub kind: StoreKind,
}

/// vanilla `ExecuteCommand.storeValue` numeric conversions
fn numeric_tag(ty: &str, v: f64) -> Tag {
    use crate::loot::java_d2i;
    match ty {
        "byte" => Tag::Byte(java_d2i(v) as i8),
        "short" => Tag::Short(java_d2i(v) as i16),
        "int" => Tag::Int(java_d2i(v)),
        "long" => Tag::Long(java_d2l(v)),
        "float" => Tag::Float(v as f32),
        _ => Tag::Double(v),
    }
}

/// Java `(long) d`
pub fn java_d2l(v: f64) -> i64 {
    if v.is_nan() { 0 } else { v as i64 }
}

fn apply_store(g: &mut Game, s: &Store, success: bool, result: i32) {
    let value = if s.result { result } else { success as i32 };
    match &s.kind {
        StoreKind::Score { holders, objective } => super::scoreboard::with(|sb| {
            for h in holders {
                sb.set_score(h, objective, value);
            }
        }),
        StoreKind::Storage { id, path, ty, scale } => {
            let mut root = Tag::Compound(super::storage::get(id).unwrap_or_default());
            if path.set(&mut root, numeric_tag(ty, value as f64 * scale)).is_ok()
                && let Tag::Compound(c) = root
            {
                super::storage::set(id, c);
            }
        }
        StoreKind::Bossbar { .. } | StoreKind::Block { .. } | StoreKind::Entity { .. } => {
            let _ = g;
            crate::predicate::warn_once("unimplemented: execute store into block/entity NBT or bossbars");
        }
    }
}

// ---- the chain ---------------------------------------------------------------------------------

/// Parse and run one command line for `src` (vanilla `Commands.performPrefixedCommand`).
/// Returns the summed result of all executions.
pub fn run_line(g: &mut Game, src: CmdSource, line: &str) -> i32 {
    let line = line.strip_prefix('/').unwrap_or(line);
    let p = tree::parse(line, &src);
    if let Err(e) = tree::check(&p) {
        report(g, &src, &e);
        return 0;
    }
    let mut chain: Vec<&ParsedContext> = vec![&p.context];
    while let Some(c) = &chain.last().unwrap().child {
        chain.push(c);
    }
    run_chain(g, &chain, vec![src], line)
}

fn run_chain(g: &mut Game, chain: &[&ParsedContext], mut sources: Vec<CmdSource>, line: &str) -> i32 {
    let mut forked = false;
    let last = chain.len() - 1;
    for (i, ctx) in chain.iter().enumerate() {
        if i == last {
            break;
        }
        let path = stage_path(ctx);
        if is_fork(&path) {
            forked = true;
        }
        let mut next = Vec::new();
        for s in sources {
            match modify(g, ctx, &path, &s) {
                Ok(v) => next.extend(v),
                Err(e) => {
                    if !forked {
                        report(g, &s, &e);
                        return 0;
                    }
                }
            }
        }
        sources = next;
        if sources.is_empty() {
            return 0;
        }
    }
    let ctx = chain[last];
    // vanilla alias literals redirect to their target node: the final context's path starts
    // below the target, so the target's name is put back in front
    let alias = if last >= 1 { alias_target(&chain[last - 1].path()) } else { None };
    let mut total = 0i32;
    for s in sources {
        match run_command(g, ctx, &s, line, alias) {
            Ok(r) => {
                total = total.wrapping_add(r);
                for st in &s.store_callbacks {
                    apply_store(g, st, true, r);
                }
            }
            Err(e) => {
                for st in &s.store_callbacks {
                    apply_store(g, st, false, 0);
                }
                if !forked {
                    report(g, &s, &e);
                }
            }
        }
    }
    total
}

/// The node names of a context, without a leading `execute`.
fn stage_path(c: &ParsedContext) -> Vec<&'static str> {
    let mut p = c.path();
    if p.first() == Some(&"execute") {
        p.remove(0);
    }
    p
}

fn is_fork(path: &[&str]) -> bool {
    matches!(path.first(), Some(&"as" | &"at" | &"if" | &"unless" | &"on"))
        || matches!(path, ["positioned" | "rotated", "as", ..] | ["facing", "entity", ..])
}

/// One `/execute` stage applied to a source.
fn modify(g: &mut Game, c: &ParsedContext, path: &[&str], s: &CmdSource) -> CResult<Vec<CmdSource>> {
    let one = |x: CmdSource| Ok(vec![x]);
    match path {
        ["run"] | [] => one(s.clone()),
        // vanilla alias literals (`.redirect(node)` without a modifier): the source passes through
        ["xp"] | ["tp"] | ["tell"] | ["w"] | ["tm"] => one(s.clone()),
        ["as", ..] => {
            let v = optional_entities(g, c, s, "targets")?;
            Ok(v.into_iter().map(|t| CmdSource { entity: Some(t), ..s.clone() }).collect())
        }
        ["at", ..] => {
            let v = optional_entities(g, c, s, "targets")?;
            Ok(v.into_iter()
                .filter_map(|t| target_pos(g, t))
                .map(|(level, pos, yr, xr)| CmdSource { level, pos, rot: (xr, yr), ..s.clone() })
                .collect())
        }
        ["positioned", "as", ..] => {
            let v = optional_entities(g, c, s, "targets")?;
            Ok(v.into_iter().filter_map(|t| target_pos(g, t)).map(|(_, pos, _, _)| CmdSource { pos, ..s.clone() }).collect())
        }
        ["positioned", "over", ..] => Err(not_implemented("execute positioned over <heightmap>")),
        ["positioned", ..] => {
            let pos = vec3(g, c, s, "pos")?;
            one(CmdSource { pos, anchor_eyes: false, ..s.clone() })
        }
        ["rotated", "as", ..] => {
            let v = optional_entities(g, c, s, "targets")?;
            Ok(v.into_iter().filter_map(|t| target_pos(g, t)).map(|(_, _, yr, xr)| CmdSource { rot: (xr, yr), ..s.clone() }).collect())
        }
        ["rotated", ..] => {
            let rot = rotation(c, s, "rot")?;
            one(CmdSource { rot, ..s.clone() })
        }
        ["facing", "entity", ..] => {
            let eyes = matches!(arg(c, "anchor")?, Arg::Anchor(true));
            let v = optional_entities(g, c, s, "targets")?;
            let mut out = Vec::new();
            for t in v {
                if let Some((_, p, _, _)) = target_pos(g, t) {
                    let y = if eyes { p.y + super::source::target_eye_height(g, t) as f64 } else { p.y };
                    out.push(facing(g, s, Vec3::new(p.x, y, p.z)));
                }
            }
            Ok(out)
        }
        ["facing", ..] => {
            let p = vec3(g, c, s, "pos")?;
            one(facing(g, s, p))
        }
        ["align", ..] => {
            let Arg::Swizzle(axes) = arg(c, "axes")? else { return one(s.clone()) };
            let mut p = s.pos;
            for a in axes {
                match a {
                    'x' => p.x = p.x.floor(),
                    'y' => p.y = p.y.floor(),
                    _ => p.z = p.z.floor(),
                }
            }
            one(CmdSource { pos: p, ..s.clone() })
        }
        ["anchored", ..] => {
            let eyes = matches!(arg(c, "anchor")?, Arg::Anchor(true));
            one(CmdSource { anchor_eyes: eyes, ..s.clone() })
        }
        ["in", ..] => {
            let level = dimension(g, c, "dimension")?;
            one(CmdSource { level, ..s.clone() })
        }
        ["summon", ..] => Err(not_implemented("execute summon (entity spawning API)")),
        ["on", rel] => on_relation(g, s, rel),
        ["if", rest @ ..] | ["unless", rest @ ..] => {
            let expect = path[0] == "if";
            let n = condition(g, c, rest, s)?;
            Ok(if (n > 0) == expect { vec![s.clone()] } else { Vec::new() })
        }
        ["store", kind, rest @ ..] => {
            let result = *kind == "result";
            let k = store_kind(g, c, rest, s)?;
            let mut out = s.clone();
            out.store_callbacks.push(Store { result, kind: k });
            one(out)
        }
        _ => Err(not_implemented(&format!("execute {}", path.join(" ")))),
    }
}

/// vanilla `CommandSourceStack.facing(Vec3)`
fn facing(g: &Game, s: &CmdSource, target: Vec3) -> CmdSource {
    let from = s.anchor_pos(g);
    let (dx, dy, dz) = (target.x - from.x, target.y - from.y, target.z - from.z);
    let sd = (dx * dx + dz * dz).sqrt();
    let x_rot = crate::physics::wrap_degrees((-(dy.atan2(sd) * 57.2957763671875)) as f32);
    let y_rot = crate::physics::wrap_degrees((dz.atan2(dx) * 57.2957763671875) as f32 - 90.0);
    CmdSource { rot: (x_rot, y_rot), ..s.clone() }
}

fn on_relation(g: &Game, s: &CmdSource, rel: &str) -> CResult<Vec<CmdSource>> {
    let Some(Target::Entity { level, id }) = s.entity else {
        // players: only vehicle/passengers are modelled, and players ride nothing in mcrs
        return Ok(Vec::new());
    };
    let l = &g.levels[level];
    let Some(e) = l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)) else { return Ok(Vec::new()) };
    let ids: Vec<i32> = match rel {
        "vehicle" | "controller" => e.base.vehicle.into_iter().collect(),
        "passengers" => e.base.passengers.clone(),
        _ => return Err(not_implemented(&format!("execute on {rel}"))),
    };
    Ok(ids.into_iter().map(|i| CmdSource { entity: Some(Target::Entity { level, id: i }), ..s.clone() }).collect())
}

fn store_kind(g: &mut Game, c: &ParsedContext, rest: &[&str], s: &CmdSource) -> CResult<StoreKind> {
    let path = || -> CResult<super::nbt_path::NbtPath> {
        match arg(c, "path")? {
            Arg::Path(p) => Ok(p.clone()),
            _ => Err(CmdError::new(t("missing path"))),
        }
    };
    let ty =
        rest.iter().find(|n| matches!(**n, "byte" | "short" | "int" | "long" | "float" | "double")).copied().unwrap_or("int").to_owned();
    Ok(match rest.first() {
        Some(&"score") => StoreKind::Score { holders: score_holders(g, c, s, "targets")?, objective: objective_name(c, "objective")? },
        Some(&"storage") => StoreKind::Storage { id: id(c, "target")?, path: path()?, ty, scale: double(c, "scale")? },
        Some(&"block") => StoreKind::Block { pos: block_pos(g, c, s, "targetPos")?, path: path()?, ty, scale: double(c, "scale")? },
        Some(&"entity") => StoreKind::Entity { target: entity(g, c, s, "target")?, path: path()?, ty, scale: double(c, "scale")? },
        Some(&"bossbar") => StoreKind::Bossbar { id: id(c, "id")?, max: rest.contains(&"max") },
        _ => return Err(not_implemented("execute store target")),
    })
}

/// An objective argument that must exist (vanilla `ObjectiveArgument.getObjective`).
pub fn objective_name(c: &ParsedContext, name: &str) -> CResult<String> {
    let n = string(c, name)?;
    if !super::scoreboard::with(|sb| sb.has_objective(&n)) {
        return Err(tr("arguments.objective.notFound", vec![t(n)]));
    }
    Ok(n)
}

/// `execute if|unless <rest...>` test: the count (vanilla `checkCustomPredicate`/counts).
fn condition(g: &mut Game, c: &ParsedContext, rest: &[&str], s: &CmdSource) -> CResult<i32> {
    match rest.first() {
        Some(&"entity") => Ok(optional_entities(g, c, s, "entities")?.len() as i32),
        Some(&"score") => {
            let target = score_holders(g, c, s, "target")?.into_iter().next().unwrap_or_default();
            let obj = objective_name(c, "targetObjective")?;
            let Some(v) = super::scoreboard::with(|sb| sb.get_score(&target, &obj)) else { return Ok(0) };
            // rest = [score, target, targetObjective, <op>, ...]
            if rest.get(3) == Some(&"matches") {
                let Arg::IntRange(r) = arg(c, "range")? else { return Ok(0) };
                return Ok(r.matches(v) as i32);
            }
            let source = score_holders(g, c, s, "source")?.into_iter().next().unwrap_or_default();
            let sobj = objective_name(c, "sourceObjective")?;
            let Some(w) = super::scoreboard::with(|sb| sb.get_score(&source, &sobj)) else { return Ok(0) };
            let ok = match rest.get(3) {
                Some(&"<") => v < w,
                Some(&"<=") => v <= w,
                Some(&"=") => v == w,
                Some(&">") => v > w,
                Some(&">=") => v >= w,
                _ => false,
            };
            Ok(ok as i32)
        }
        Some(&"block") => {
            let pos = loaded_block_pos(g, c, s, "pos")?;
            let pred = arg(c, "block")?;
            let level = &g.levels[s.level];
            let state = level.get_block(pos.x, pos.y, pos.z).unwrap_or(mc_data::BlockState::AIR);
            let be = block_entity_nbt(g, s.level, pos);
            Ok(super::blocks::test_block_predicate(pred, state, be.as_ref()) as i32)
        }
        Some(&"blocks") => {
            let a = loaded_block_pos(g, c, s, "start")?;
            let b = loaded_block_pos(g, c, s, "end")?;
            let d = loaded_block_pos(g, c, s, "destination")?;
            let masked = rest.contains(&"masked");
            blocks_match(g, s.level, a, b, d, masked)
        }
        Some(&"dimension") => Ok((dimension(g, c, "dimension")? == s.level) as i32),
        Some(&"loaded") => {
            let p = block_pos(g, c, s, "pos")?;
            Ok(g.levels[s.level].is_loaded(mc_world::ChunkPos::new(p.x >> 4, p.z >> 4)) as i32)
        }
        Some(&"predicate") => {
            let ids: Vec<String> = match arg(c, "predicate")? {
                Arg::Id(i) => vec![i.clone()],
                _ => return Err(not_implemented("inline predicates in execute if predicate")),
            };
            let mut ok = true;
            for i in ids {
                ok &= test_predicate_at(g, s, &i)?;
            }
            Ok(ok as i32)
        }
        Some(&"data") => {
            let Arg::Path(p) = arg(c, "path")? else { return Ok(0) };
            let root = data_root(g, c, rest.get(1).copied().unwrap_or(""), s)?;
            Ok(p.count_matching(&Tag::Compound(root)))
        }
        Some(&"items") => {
            let pred = match arg(c, "item_predicate")? {
                Arg::ItemPredicate(p) => p.clone(),
                _ => return Ok(0),
            };
            let Arg::Slots(slots) = arg(c, "slots")? else { return Ok(0) };
            let items = match rest.get(1) {
                Some(&"entity") => {
                    let mut v = Vec::new();
                    for tg in optional_entities(g, c, s, "entities")? {
                        v.extend(super::cmds::slot_items(g, tg, slots));
                    }
                    v
                }
                _ => return Err(not_implemented("execute if items block (block entity containers)")),
            };
            Ok(items.iter().filter(|it| pred.test(it)).map(|it| it.get_count()).sum())
        }
        Some(&"biome") => {
            let p = block_pos(g, c, s, "pos")?;
            let biome = {
                use crate::predicate::WorldView;
                let ctx = g.ctx(s.level);
                crate::loot::world::CtxWorld { ctx: &ctx }.biome(p)
            };
            let Some(biome) = biome else { return Ok(0) };
            match arg(c, "biome")? {
                Arg::Id(i) => Ok((biome == *i) as i32),
                Arg::TagId(tag) => {
                    let res = crate::item::resources::get();
                    let id = res.registry_names.get("minecraft:worldgen/biome").and_then(|v| v.iter().position(|n| *n == biome));
                    Ok(id.is_some_and(|i| res.tag_ids("minecraft:worldgen/biome", tag).is_some_and(|v| v.contains(&(i as u32)))) as i32)
                }
                _ => Ok(0),
            }
        }
        Some(other) => Err(not_implemented(&format!("execute if {other}"))),
        None => Ok(0),
    }
}

fn blocks_match(g: &Game, li: usize, a: BlockPos, b: BlockPos, d: BlockPos, masked: bool) -> CResult<i32> {
    let (x0, y0, z0) = (a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
    let (x1, y1, z1) = (a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
    let vol = (x1 - x0 + 1) as i64 * (y1 - y0 + 1) as i64 * (z1 - z0 + 1) as i64;
    if vol > 32768 {
        return Err(tr("commands.execute.blocks.toobig", vec![t("32768"), t(vol.to_string())]));
    }
    let l = &g.levels[li];
    let mut count = 0;
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let s = l.get_block(x, y, z).unwrap_or(mc_data::BlockState::AIR);
                if masked && s.is_air() {
                    continue;
                }
                let o = l.get_block(d.x + x - x0, d.y + y - y0, d.z + z - z0).unwrap_or(mc_data::BlockState::AIR);
                if s != o {
                    return Ok(0);
                }
                count += 1;
            }
        }
    }
    Ok(count)
}

/// NBT of the block entity at `pos` (vanilla `saveWithFullMetadata`), if any.
pub fn block_entity_nbt(g: &Game, li: usize, pos: BlockPos) -> Option<Compound> {
    g.levels.get(li)?.block_entity(pos).map(|be| be.save_full())
}

/// `data` targets: `block <pos>`, `entity <target>`, `storage <id>` (vanilla `DataAccessor`s).
pub fn data_root(g: &mut Game, c: &ParsedContext, kind: &str, s: &CmdSource) -> CResult<Compound> {
    match kind {
        "storage" => Ok(super::storage::get(&id(c, "source").or_else(|_| id(c, "target"))?).unwrap_or_default()),
        "entity" => {
            let tg = entity(g, c, s, "source").or_else(|_| entity(g, c, s, "target"))?;
            super::selector::target_nbt(g, tg).ok_or_else(|| not_implemented("NBT of this entity"))
        }
        "block" => {
            let p = loaded_block_pos(g, c, s, "sourcePos").or_else(|_| loaded_block_pos(g, c, s, "targetPos"))?;
            block_entity_nbt(g, s.level, p).ok_or_else(|| tr("commands.data.block.invalid", vec![]))
        }
        _ => Err(not_implemented("data source")),
    }
}

/// vanilla `execute if predicate` / selector `predicate=`: a loot condition from the
/// `predicate` registry, tested at the source (origin + this entity).
fn test_predicate_at(g: &mut Game, s: &CmdSource, id: &str) -> CResult<bool> {
    let res = crate::item::resources::get();
    let Some(cond) = res.loot.predicates.get(id).cloned() else {
        return Err(tr("argument.resource_or_id.failed_to_parse", vec![t(id.to_owned())]));
    };
    let snapshot = s.entity.and_then(|tg| snapshot_of(g, tg));
    let mut ctx = g.ctx(s.level);
    let mut params = crate::loot::LootParams { origin: Some(s.pos), ..Default::default() };
    params.this_entity = snapshot.map(std::sync::Arc::new);
    Ok(crate::loot::world::test_condition(&mut ctx, &cond, &params))
}

/// Selector `predicate=<id>` on a target.
pub fn test_predicate_on(g: &mut Game, tg: Target, id: &str) -> Option<bool> {
    let (level, pos, _, _) = target_pos(g, tg)?;
    let res = crate::item::resources::get();
    let cond = res.loot.predicates.get(id).cloned()?;
    let sn = snapshot_of(g, tg)?;
    let mut ctx = g.ctx(level);
    let mut params = crate::loot::LootParams { origin: Some(pos), ..Default::default() };
    params.this_entity = Some(std::sync::Arc::new(sn));
    Some(crate::loot::world::test_condition(&mut ctx, &cond, &params))
}

fn snapshot_of(g: &Game, tg: Target) -> Option<crate::predicate::entity::EntitySnapshot> {
    match tg {
        Target::Player(i) => {
            let p = g.players.get(i)?;
            let dim = g.levels.get(p.level).map(|l| l.name.clone()).unwrap_or_default();
            Some(crate::loot::world::player_snapshot(p, &dim))
        }
        Target::Entity { level, id } => {
            let l = g.levels.get(level)?;
            let e = l.entities.get(l.entities.handle_of_id(id)?)?;
            Some(crate::loot::world::entity_snapshot(e))
        }
    }
}

/// Run the last context of a chain for one source.
/// The command an alias literal redirects to (`/xp` → `experience`, ...).
fn alias_target(path: &[&'static str]) -> Option<&'static str> {
    Some(match path {
        ["xp"] => "experience",
        ["tp"] => "teleport",
        ["tell"] | ["w"] => "msg",
        ["tm"] => "teammsg",
        _ => return None,
    })
}

fn run_command(g: &mut Game, c: &ParsedContext, s: &CmdSource, line: &str, alias: Option<&'static str>) -> Res {
    if let Some(target) = alias {
        let mut path = vec![target];
        path.extend(c.path());
        let raw: String = line.chars().skip(c.start).collect();
        let full = format!("{target} {raw}");
        // the dispatcher reads the raw text from `c.start`; give it the full command line
        let mut c2 = c.clone();
        c2.start = 0;
        return super::cmds::dispatch(g, &c2, &path, s, &full);
    }
    let path = c.path();
    // a conditional as the final stage (vanilla `ExecuteCommand.addConditional` executes)
    let p = stage_path(c);
    if (c.path().first() == Some(&"execute") || matches!(p.first(), Some(&"if" | &"unless")))
        && let Some(&kind) = p.first()
        && (kind == "if" || kind == "unless")
    {
        {
            let expect = kind == "if";
            let n = condition(g, c, &p[1..], s)?;
            let pass = (n > 0) == expect;
            // vanilla: counted variants report the count, the others just pass/fail
            let counted = matches!(p.get(1), Some(&"entity" | &"blocks" | &"data" | &"items")) && expect;
            if pass {
                if counted {
                    success(g, s, Component::translatable("commands.execute.conditional.pass_count", vec![t(n.to_string())]), false);
                    return Ok(n);
                }
                success(g, s, Component::translatable("commands.execute.conditional.pass", vec![]), false);
                return Ok(1);
            }
            if counted {
                return Err(tr("commands.execute.conditional.fail_count", vec![t(n.to_string())]));
            }
            return Err(tr("commands.execute.conditional.fail", vec![]));
        }
    }
    super::cmds::dispatch(g, c, &path, s, line)
}
