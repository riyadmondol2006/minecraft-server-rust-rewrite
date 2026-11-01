//! The command source (vanilla `CommandSourceStack`): who runs the command, where, as what
//! entity, with which permission level; plus the entity reference used by selectors.
//!
//! OWNERSHIP: agent C.

use mc_protocol::Component;
use mc_protocol::types::Vec3;

use crate::game::Game;
use crate::game::commands::Source;

/// An entity a command can refer to: an online player or an entity of a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Player(usize),
    Entity { level: usize, id: i32 },
}

/// vanilla `CommandSourceStack`
#[derive(Clone, Debug)]
pub struct CmdSource {
    /// where output goes (console log or a player's chat)
    pub output: Source,
    pub permission: i32,
    /// vanilla `textName`
    pub name: String,
    pub display: Component,
    pub pos: Vec3,
    /// vanilla `Vec2 rotation`: (x = xRot / pitch, y = yRot / yaw)
    pub rot: (f32, f32),
    pub level: usize,
    pub entity: Option<Target>,
    /// `execute anchored eyes`
    pub anchor_eyes: bool,
    /// vanilla `silent` (no feedback)
    pub silent: bool,
    /// `execute store` result callbacks
    pub store_callbacks: Vec<super::exec::Store>,
}

impl CmdSource {
    /// vanilla `MinecraftServer.createCommandSourceStack` (the console): permission 4, at the
    /// overworld spawn, rotation zero, named "Server".
    pub fn console(g: &Game) -> CmdSource {
        let (x, y, z) = g.world.spawn;
        CmdSource {
            output: Source::Console,
            permission: 4,
            name: "Server".into(),
            display: Component::text("Server"),
            pos: Vec3::new(x as f64, y as f64, z as f64),
            rot: (0.0, 0.0),
            level: 0,
            entity: None,
            anchor_eyes: false,
            silent: false,
            store_callbacks: Vec::new(),
        }
    }

    /// vanilla `ServerPlayer.createCommandSourceStack`
    pub fn player(g: &Game, i: usize) -> CmdSource {
        let p = &g.players[i];
        CmdSource {
            output: Source::Player(i),
            permission: p.op_level,
            name: p.profile.name.clone(),
            display: Component::text(p.profile.name.clone()),
            pos: p.pos,
            rot: (p.x_rot, p.y_rot),
            level: p.level,
            entity: Some(Target::Player(i)),
            anchor_eyes: false,
            silent: false,
            store_callbacks: Vec::new(),
        }
    }

    /// A console-like source for parser unit tests (no game needed).
    pub fn console_for_tests() -> CmdSource {
        CmdSource {
            output: Source::Console,
            permission: 4,
            name: "Server".into(),
            display: Component::text("Server"),
            pos: Vec3::new(0.0, 0.0, 0.0),
            rot: (0.0, 0.0),
            level: 0,
            entity: None,
            anchor_eyes: false,
            silent: false,
            store_callbacks: Vec::new(),
        }
    }

    /// vanilla `permissions().hasPermission(COMMANDS_ENTITY_SELECTORS)` (level 2)
    pub fn allow_selectors(&self) -> bool {
        self.permission >= 2
    }

    /// The source entity's anchor position (vanilla `EntityAnchorArgument.Anchor.apply`).
    pub fn anchor_pos(&self, g: &Game) -> Vec3 {
        if !self.anchor_eyes {
            return self.pos;
        }
        match self.entity {
            Some(t) => Vec3::new(self.pos.x, self.pos.y + target_eye_height(g, t) as f64, self.pos.z),
            None => self.pos,
        }
    }
}

/// Eye height of a target (players: standing 1.62 or crouching 1.27).
pub fn target_eye_height(g: &Game, t: Target) -> f32 {
    match t {
        Target::Player(i) => g.players.get(i).map(|p| p.eye_height()).unwrap_or(1.62),
        Target::Entity { level, id } => {
            let Some(l) = g.levels.get(level) else { return 0.0 };
            l.entities.handle_of_id(id).and_then(|h| l.entities.get(h)).map(|e| e.base.eye_height()).unwrap_or(0.0)
        }
    }
}
