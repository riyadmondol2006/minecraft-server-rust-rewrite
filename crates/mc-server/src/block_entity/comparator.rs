//! vanilla `ComparatorBlockEntity` (`OutputSignal`).
//!
//! OWNERSHIP: agent B.

use std::any::Any;

use mc_nbt::{Compound, Tag};

use super::BlockEntityLogic;

#[derive(Default)]
pub struct ComparatorBlockEntity {
    pub output: i32,
}

impl BlockEntityLogic for ComparatorBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.output = nbt.get("OutputSignal").and_then(|v| v.as_i32()).unwrap_or(0);
    }
    fn save(&self, out: &mut Compound) {
        out.insert("OutputSignal".into(), Tag::Int(self.output));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["OutputSignal"]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
