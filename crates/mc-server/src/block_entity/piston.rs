//! vanilla `PistonMovingBlockEntity` (state; the movement logic is in `redstone/piston.rs`).
//!
//! OWNERSHIP: agent B.

use std::any::Any;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::Direction;

use super::BlockEntityLogic;

/// vanilla `Direction.get3DDataValue` / `from3DDataValue` (`LEGACY_ID_CODEC`)
pub fn dir_3d(d: Direction) -> i32 {
    match d {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    }
}

pub fn dir_from_3d(v: i32) -> Direction {
    match v.rem_euclid(6) {
        0 => Direction::Down,
        1 => Direction::Up,
        2 => Direction::North,
        3 => Direction::South,
        4 => Direction::West,
        _ => Direction::East,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PistonMovingBlockEntity {
    pub moved_state: BlockState,
    pub direction: Direction,
    pub extending: bool,
    pub is_source_piston: bool,
    pub progress: f32,
    pub progress_o: f32,
    pub last_ticked: i64,
    pub death_ticks: i32,
}

impl Default for PistonMovingBlockEntity {
    fn default() -> Self {
        PistonMovingBlockEntity {
            moved_state: BlockState::AIR,
            direction: Direction::Down,
            extending: false,
            is_source_piston: false,
            progress: 0.0,
            progress_o: 0.0,
            last_ticked: 0,
            death_ticks: 0,
        }
    }
}

impl PistonMovingBlockEntity {
    pub fn new(moved_state: BlockState, direction: Direction, extending: bool, is_source_piston: bool) -> Self {
        PistonMovingBlockEntity { moved_state, direction, extending, is_source_piston, ..Default::default() }
    }
    /// vanilla `getProgress(a)` (`Mth.lerp(min(a, 1), progressO, progress)`)
    pub fn get_progress(&self, a: f32) -> f32 {
        let a = a.min(1.0);
        self.progress_o + a * (self.progress - self.progress_o)
    }
    /// vanilla `getExtendedProgress`
    pub fn extended_progress(&self, p: f32) -> f32 {
        if self.extending { p - 1.0 } else { 1.0 - p }
    }
    /// vanilla `getMovementDirection` / `getPushDirection`
    pub fn movement_direction(&self) -> Direction {
        if self.extending { self.direction } else { self.direction.opposite() }
    }
}

impl BlockEntityLogic for PistonMovingBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.moved_state = match nbt.get("blockState") {
            Some(Tag::Compound(c)) => super::state_from_nbt(c).unwrap_or(BlockState::AIR),
            _ => BlockState::AIR,
        };
        self.direction = nbt.get("facing").and_then(|v| v.as_i32()).map(dir_from_3d).unwrap_or(Direction::Down);
        self.progress = nbt.get("progress").and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(0.0);
        self.progress_o = self.progress;
        self.extending = nbt.get("extending").and_then(|v| v.as_i32()).is_some_and(|v| v != 0);
        self.is_source_piston = nbt.get("source").and_then(|v| v.as_i32()).is_some_and(|v| v != 0);
    }
    fn save(&self, out: &mut Compound) {
        out.insert("blockState".into(), Tag::Compound(super::state_to_nbt(self.moved_state)));
        out.insert("facing".into(), Tag::Int(dir_3d(self.direction)));
        out.insert("progress".into(), Tag::Float(self.progress_o));
        out.insert("extending".into(), Tag::Byte(self.extending as i8));
        out.insert("source".into(), Tag::Byte(self.is_source_piston as i8));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["blockState", "facing", "progress", "extending", "source"]
    }
    /// vanilla getUpdateTag = saveCustomOnly (chunk packets); no update packet
    fn update_tag(&self, raw: &Compound) -> Option<Compound> {
        Some(raw.clone())
    }
    fn ticks(&self, _state: BlockState) -> bool {
        true
    }
    fn tick(&mut self, ctx: &mut crate::game::ctx::Ctx, pos: mc_protocol::types::BlockPos, state: BlockState) {
        crate::redstone::piston::tick_moving(ctx, pos, state, self);
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
