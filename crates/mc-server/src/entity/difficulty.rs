//! vanilla `DifficultyInstance` and `ServerLevel.getCurrentDifficultyAt`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_protocol::types::BlockPos;

use crate::game::ctx::Ctx;

/// vanilla DimensionType.MOON_BRIGHTNESS_PER_PHASE
pub const MOON_BRIGHTNESS_PER_PHASE: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DifficultyInstance {
    /// vanilla Difficulty id (0 peaceful .. 3 hard)
    pub base: i32,
    pub effective: f32,
}

impl DifficultyInstance {
    /// vanilla constructor / calculateDifficulty
    pub fn new(base: i32, total_game_time: i64, local_game_time: i64, moon_brightness: f32) -> DifficultyInstance {
        DifficultyInstance { base, effective: calculate(base, total_game_time, local_game_time, moon_brightness) }
    }
    pub fn is_hard(&self) -> bool {
        self.effective >= 3.0
    }
    pub fn is_harder_than(&self, v: f32) -> bool {
        self.effective > v
    }
    /// vanilla getSpecialMultiplier
    pub fn special_multiplier(&self) -> f32 {
        if self.effective < 2.0 {
            0.0
        } else if self.effective > 4.0 {
            1.0
        } else {
            (self.effective - 2.0) / 2.0
        }
    }
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn calculate(base: i32, total: i64, local: i64, moon: f32) -> f32 {
    if base == 0 {
        return 0.0;
    }
    let hard = base == 3;
    // (totalGameTime + -72000.0f) / 1440000.0f: long + float → float arithmetic
    let global_scale = clamp01((total as f32 + -72000.0) / 1440000.0) * 0.25;
    let scale = 0.75 + global_scale;
    let mut local_scale = 0.0 + clamp01(local as f32 / 3600000.0) * if hard { 1.0 } else { 0.75 } + (moon * 0.25).clamp(0.0, global_scale);
    if base == 1 {
        local_scale *= 0.5;
    }
    base as f32 * (scale + local_scale)
}

/// vanilla environment attribute `minecraft:visual/moon_phase` index (overworld `moon` timeline:
/// one phase per 24000 ticks of the overworld clock; other dimensions: FULL_MOON).
pub fn moon_phase(ctx: &Ctx) -> usize {
    if !crate::entity::ai::sensing::dim_rules(ctx).day_timeline {
        return 0;
    }
    (ctx.world.clock_ticks("minecraft:overworld").rem_euclid(24000 * 8) / 24000) as usize
}

/// vanilla ServerLevel.getCurrentDifficultyAt(pos)
pub fn at(ctx: &Ctx, pos: BlockPos) -> DifficultyInstance {
    let cp = mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let (local, moon) = match ctx.level.chunks.get(&cp) {
        Some(c) => (c.data.chunk.inhabited_time, MOON_BRIGHTNESS_PER_PHASE[moon_phase(ctx)]),
        None => (0, 0.0),
    };
    DifficultyInstance::new(ctx.world.difficulty as i32, ctx.world.clock_ticks("minecraft:overworld"), local, moon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_difficulty_values() {
        // fresh world, normal, no inhabited time, full moon: 2 * (0.75 + 0 + min(0.25, 0)) = 1.5
        let d = DifficultyInstance::new(2, 0, 0, 1.0);
        assert_eq!(d.effective, 1.5);
        assert_eq!(d.special_multiplier(), 0.0);
        // hard, maxed: 3 * (1.0 + 1.0 + 0.25) = 6.75 → special 1.0
        let d = DifficultyInstance::new(3, 10_000_000, 10_000_000, 1.0);
        assert_eq!(d.effective, 6.75);
        assert_eq!(d.special_multiplier(), 1.0);
        assert!(d.is_hard());
        // easy halves the local part
        let d = DifficultyInstance::new(1, 10_000_000, 3_600_000, 0.0);
        assert_eq!(d.effective, 1.0 * (1.0 + 0.75 * 0.5));
        assert_eq!(DifficultyInstance::new(0, 1_000_000, 0, 1.0).effective, 0.0);
    }
}
