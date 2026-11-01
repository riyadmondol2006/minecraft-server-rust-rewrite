//! Entities of types mcrs does not simulate: loaded, tracked (clients see them where they are),
//! never ticked, saved back verbatim (every key is kept in `EntityBase::raw`).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::any::Any;

use crate::entity::EntityLogic;

#[derive(Default, Debug)]
pub struct UnknownEntity;

impl EntityLogic for UnknownEntity {
    fn tick(&mut self, _e: &mut crate::entity::EntityBase, _ctx: &mut crate::game::ctx::Ctx) {}
    fn ticks(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
