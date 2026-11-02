//! Dimensions: the vanilla level set (overworld, the_nether, the_end) and moving players
//! between them (vanilla `ServerPlayer.teleport(TeleportTransition)` for another level).
//!
//! OWNERSHIP: architect (core). Portals are not implemented (`Portal` blocks are agent B's,
//! `Entity.handlePortal` agent A's); `/execute in <dimension> run tp` is the way in for now.

use mc_protocol::Component;
use mc_protocol::packets::play;
use mc_protocol::types::{BlockPos, Vec3};

use super::Game;
use super::commands::Source;
use super::player::{floor, view_positions};

/// vanilla `ClientboundRespawnPacket.KEEP_ALL_DATA` (attributes + entity data)
const KEEP_ALL_DATA: u8 = 3;

impl Game {
    /// Index of a loaded level by dimension name (`minecraft:` optional).
    pub fn level_index(&self, name: &str) -> Option<usize> {
        let n = if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") };
        self.levels.iter().position(|l| l.name == n)
    }

    /// vanilla `ServerPlayer.teleport(TeleportTransition)`; same level = plain teleport.
    pub fn change_dimension(&mut self, i: usize, to: usize, pos: Vec3, y_rot: f32, x_rot: f32) {
        let from = self.players[i].level;
        let tick = self.tick;
        if from == to {
            self.players[i].teleport(tick, pos, y_rot, x_rot);
            self.players[i].tracking_dirty = true;
            self.update_view(i);
            return;
        }
        // mcrs: an open container is closed in its own level first (vanilla closes it on the
        // next tick when stillValid fails; the block entity it points to belongs to the old level)
        if self.players[i].container_menu.is_some() {
            let mut ctx = self.ctx(from);
            crate::menu::chest::close_container(&mut ctx, i);
        }
        let spawn = {
            let p = &self.players[i];
            let mut info = self.spawn_info(p);
            let l = &self.levels[to];
            info.dimension_type = l.dim.id;
            info.dimension = l.name.clone();
            info.sea_level = l.sea_level;
            info
        };
        let p = &self.players[i];
        p.send(&play::Respawn { spawn, data_to_keep: KEEP_ALL_DATA });
        p.send(&play::ChangeDifficulty { difficulty: self.world.difficulty as i32, locked: self.world.difficulty_locked });
        // vanilla sendPlayerPermissionLevel → entity event 24..=28
        p.send(&play::EntityEvent { entity_id: p.entity_id, event: (24 + p.op_level.clamp(0, 4)) as i8 });
        // vanilla oldLevel.removePlayerImmediately(CHANGED_DIMENSION)
        self.remove_player_from_level(i);
        // vanilla setServerLevel + connection.teleport + resetPosition + addDuringTeleport
        let p = &mut self.players[i];
        p.level = to;
        p.teleport(tick, pos, y_rot, x_rot);
        p.first_good = pos;
        p.last_good = pos;
        p.tracked = crate::game::tracking::TrackedState::for_kind(crate::entity::types::kind("minecraft:player"));
        p.tracking_dirty = true;
        p.game_mode_state = Default::default();
        p.send(&p.abilities.packet());
        self.update_view(i);
        self.send_level_info(i);
        // vanilla sendAllPlayerInfo: inventory contents, held slot
        {
            let ctx = self.ctx(to);
            let mut m = std::mem::replace(
                &mut ctx.players[i].inventory_menu,
                crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()),
            );
            m.send_all_data_to_remote(&ctx, i);
            ctx.players[i].inventory_menu = m;
        }
        let p = &mut self.players[i];
        p.send(&play::SetHeldSlot { slot: p.selected as i32 });
        p.last_sent_exp = -1;
        p.entity_data_dirty = true;
        tracing::info!("{} moved to {}", p.profile.name, self.levels[to].name);
        // vanilla ServerPlayer.triggerDimensionChangeTriggers
        let (from_name, to_name) = (self.levels[from].name.clone(), self.levels[to].name.clone());
        let mut ctx = self.ctx(to);
        crate::advancement::triggers::changed_dimension(&mut ctx, i, &from_name, &to_name);
    }

    /// The level-side half of vanilla `removePlayerImmediately`: other players and entities stop
    /// tracking the player, its chunk view is released (forget packets like vanilla's
    /// `applyChunkTrackingView(EMPTY)`).
    pub(crate) fn remove_player_from_level(&mut self, i: usize) {
        let eid = self.players[i].entity_id;
        let li = self.players[i].level;
        for (j, o) in self.players.iter_mut().enumerate() {
            if j != i && o.tracking.remove(&eid) {
                o.send(&play::RemoveEntities { ids: vec![eid] });
            }
        }
        for h in self.levels[li].entities.handles() {
            if let Some(e) = self.levels[li].entities.get_mut(h) {
                e.base.tracked.seen_by.retain(|(id, _)| *id != eid);
            }
        }
        self.players[i].tracking.clear();
        if let Some((c, v)) = self.players[i].view.take() {
            let tick = self.tick;
            let p = &mut self.players[i];
            for pos in view_positions(c, v) {
                if !p.sender.pending.remove(&pos) {
                    p.send(&play::ForgetLevelChunk { pos: pos.as_long() });
                }
                if let Some(ch) = self.levels[li].chunks.get_mut(&pos) {
                    ch.viewers = ch.viewers.saturating_sub(1);
                    if ch.viewers == 0 {
                        ch.unviewed_since = Some(tick);
                    }
                }
            }
            p.sender.pending.clear();
        }
    }

    /// vanilla `PlayerList.sendLevelInfo(player, level)`.
    pub fn send_level_info(&self, i: usize) {
        let p = &self.players[i];
        let l = &self.levels[p.level];
        let props = self.shared.props.read();
        p.send(&play::InitializeBorder {
            center_x: 0.0,
            center_z: 0.0,
            old_size: 59_999_968.0,
            new_size: 59_999_968.0,
            lerp_time: 0,
            absolute_max_size: props.max_world_size,
            warning_blocks: 5,
            warning_time: 300,
        });
        drop(props);
        p.send(&self.time_packet());
        let s = self.world.spawn;
        p.send(&play::SetDefaultSpawnPosition {
            pos: play::GlobalPos { dimension: "minecraft:overworld".into(), pos: BlockPos::new(s.0, s.1, s.2) },
            yaw: self.world.spawn_yaw,
            pitch: self.world.spawn_pitch,
        });
        if l.is_raining() {
            p.send(&play::GameEvent { event: play::game_event::START_RAINING, param: 0.0 });
            p.send(&play::GameEvent { event: play::game_event::RAIN_LEVEL_CHANGE, param: l.rain_level });
            p.send(&play::GameEvent { event: play::game_event::THUNDER_LEVEL_CHANGE, param: l.thunder_level });
        }
        p.send(&play::GameEvent { event: play::game_event::LEVEL_CHUNKS_LOAD_START, param: 0.0 });
        p.send(&play::TickingState { tick_rate: 20.0, frozen: false });
        p.send(&play::TickingStep { steps: 0 });
    }

    /// Apply work queued by gameplay code through [`super::ctx::Deferred`].
    pub fn apply_deferred(&mut self) {
        while !self.deferred.is_empty() {
            let batch = std::mem::take(&mut self.deferred);
            for d in batch {
                match d {
                    super::ctx::Deferred::ChangeDimension { player, to_level, pos, y_rot, x_rot } => {
                        if let Some(i) = self.players.iter().position(|p| p.profile.id == player) {
                            self.change_dimension(i, to_level, pos, y_rot, x_rot);
                        }
                    }
                    super::ctx::Deferred::Portal { player, entity, level, kind, entry } => {
                        if let Some(p) = player {
                            crate::entity::portal::travel_player(self, p, level, kind, entry);
                        } else if let Some(e) = entity {
                            crate::entity::portal::travel_entity(self, e, level, kind, entry);
                        }
                    }
                    super::ctx::Deferred::Kick { player, reason } => {
                        if let Some(i) = self.players.iter().position(|p| p.profile.id == player) {
                            self.players[i].out.disconnect(reason.clone());
                            self.remove_player(i, &reason.to_plain());
                        }
                    }
                }
            }
        }
    }
}

/// vanilla `Vec3Argument` coordinate (`~` relative, integer x/z centred).
#[allow(clippy::result_large_err)] // vanilla command errors are chat components
fn coord(s: &str, base: f64, center: bool) -> Result<f64, Component> {
    let bad = || Component::translatable("argument.pos3d.incomplete", vec![]);
    if let Some(r) = s.strip_prefix('~') {
        let off = if r.is_empty() { 0.0 } else { r.parse::<f64>().map_err(|_| bad())? };
        return Ok(base + off);
    }
    if s.starts_with('^') {
        return Err(Component::text("not implemented yet in mcrs: local (^) coordinates in /execute"));
    }
    let v: f64 = s.parse().map_err(|_| bad())?;
    Ok(if center && !s.contains('.') { v + 0.5 } else { v })
}

/// vanilla `String.format(Locale.ROOT, "%f", v)`
fn f6(v: f64) -> String {
    format!("{v:.6}")
}

/// `/execute in <dimension> run (tp|teleport) [<target>] <x> <y> <z>` — the subset of
/// vanilla's ExecuteCommand mcrs supports (other forms are refused explicitly).
#[allow(clippy::result_large_err)]
pub fn execute_command(g: &mut Game, src: Source, rest: &str) -> Result<(), Component> {
    let unsupported = || Component::text("not implemented yet in mcrs: /execute beyond `execute in <dimension> run tp`");
    let args: Vec<&str> = rest.split_whitespace().collect();
    let ["in", dim, "run", cmd, tail @ ..] = args.as_slice() else { return Err(unsupported()) };
    if !matches!(*cmd, "tp" | "teleport" | "minecraft:tp" | "minecraft:teleport") {
        return Err(unsupported());
    }
    let Some(to) = g.level_index(dim) else {
        return Err(Component::translatable("argument.dimension.invalid", vec![Component::text((*dim).to_owned())]));
    };
    let (target, xyz) = match tail {
        [x, y, z] => (None, [*x, *y, *z]),
        [t, x, y, z] => (Some(*t), [*x, *y, *z]),
        _ => return Err(unsupported()),
    };
    let targets: Vec<usize> = match (target, src) {
        (None | Some("@s"), Source::Player(i)) => vec![i],
        (None | Some("@s"), Source::Console) => return Err(Component::translatable("permissions.requires.player", vec![])),
        (Some("@a"), _) => (0..g.players.len()).collect(),
        (Some(name), _) => match g.find_player(name) {
            Some(i) => vec![i],
            None => return Err(Component::translatable("argument.entity.notfound.player", vec![])),
        },
    };
    // vanilla: `execute in` keeps the source position; relative coordinates use it
    let base = match src {
        Source::Player(i) => g.players[i].pos,
        Source::Console => {
            let s = g.world.spawn;
            Vec3::new(s.0 as f64, s.1 as f64, s.2 as f64)
        }
    };
    let pos = Vec3::new(coord(xyz[0], base.x, true)?, coord(xyz[1], base.y, false)?, coord(xyz[2], base.z, true)?);
    if !(-3.0E7..=3.0E7).contains(&pos.x) || !(-3.0E7..=3.0E7).contains(&pos.z) || !(-2.0E7..=2.0E7).contains(&pos.y) {
        return Err(Component::translatable("commands.teleport.invalidPosition", vec![]));
    }
    for &i in &targets {
        let (yr, xr) = (g.players[i].y_rot, g.players[i].x_rot);
        g.change_dimension(i, to, pos, yr, xr);
    }
    let msg = if targets.len() == 1 {
        Component::translatable(
            "commands.teleport.success.location.single",
            vec![
                Component::text(g.players[targets[0]].profile.name.clone()),
                Component::text(f6(pos.x)),
                Component::text(f6(pos.y)),
                Component::text(f6(pos.z)),
            ],
        )
    } else {
        Component::translatable(
            "commands.teleport.success.location.multiple",
            vec![
                Component::text(targets.len().to_string()),
                Component::text(f6(pos.x)),
                Component::text(f6(pos.y)),
                Component::text(f6(pos.z)),
            ],
        )
    };
    super::commands::feedback(g, src, msg, true);
    let _ = floor;
    Ok(())
}
