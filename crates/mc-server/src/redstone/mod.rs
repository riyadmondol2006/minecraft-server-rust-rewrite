//! Redstone components (vanilla `RedstoneWireBlock` + evaluators, torches, diodes, observers,
//! buttons, pressure plates, pistons, rails, TNT, ...).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities). Behaviours here are bound
//! in `block::behaviours::bindings()` like every other block class.

pub mod button;
pub mod diode;
pub mod java;
pub mod misc;
pub mod observer;
pub mod piston;
pub mod plate;
pub mod rail;
#[cfg(test)]
mod tests;
pub mod tnt;
pub mod torch;
pub mod wire;
