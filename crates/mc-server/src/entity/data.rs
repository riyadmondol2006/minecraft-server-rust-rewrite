//! vanilla `SynchedEntityData`: indexed values with defaults and dirty tracking.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::BlockState;
use mc_protocol::Component;
use mc_protocol::packets::play::EntityDataValue;
use mc_protocol::types::{BlockPos, Direction};

use crate::item::ItemStack;

/// A synched value (vanilla `EntityDataSerializers`).
#[derive(Clone, Debug, PartialEq)]
pub enum DataValue {
    Byte(i8),
    Int(i32),
    Long(i64),
    Float(f32),
    String(String),
    Component(Component),
    OptComponent(Option<Component>),
    Item(ItemStack),
    Bool(bool),
    Rotations([f32; 3]),
    BlockPos(BlockPos),
    OptBlockPos(Option<BlockPos>),
    Direction(Direction),
    BlockState(BlockState),
    /// `None` = empty (air)
    OptBlockState(Option<BlockState>),
    OptUnsignedInt(Option<u32>),
    /// `Pose` ordinal
    Pose(i32),
    /// Any other serializer: (serializer id, encoded value bytes)
    Raw(i32, Vec<u8>),
}

impl DataValue {
    pub fn to_network(&self, reg: &dyn crate::item::components::Registries) -> EntityDataValue {
        match self {
            DataValue::Byte(v) => EntityDataValue::Byte(*v),
            DataValue::Int(v) => EntityDataValue::VarInt(*v),
            DataValue::Long(v) => EntityDataValue::VarLong(*v),
            DataValue::Float(v) => EntityDataValue::Float(*v),
            DataValue::String(v) => EntityDataValue::String(v.clone()),
            DataValue::Component(v) => EntityDataValue::Component(v.clone()),
            DataValue::OptComponent(v) => EntityDataValue::OptComponent(v.clone()),
            DataValue::Item(v) => EntityDataValue::Item(v.to_network(reg)),
            DataValue::Bool(v) => EntityDataValue::Bool(*v),
            DataValue::Rotations(v) => EntityDataValue::Rotations(*v),
            DataValue::BlockPos(v) => EntityDataValue::BlockPos(*v),
            DataValue::OptBlockPos(v) => EntityDataValue::OptBlockPos(*v),
            DataValue::Direction(v) => EntityDataValue::Direction(*v),
            DataValue::BlockState(v) => EntityDataValue::BlockState(v.0 as i32),
            DataValue::OptBlockState(v) => EntityDataValue::OptBlockState(v.map(|s| s.0 as i32).unwrap_or(0)),
            DataValue::OptUnsignedInt(v) => EntityDataValue::OptUnsignedInt(*v),
            DataValue::Pose(v) => EntityDataValue::Pose(*v),
            DataValue::Raw(s, b) => EntityDataValue::Raw(*s, b.clone()),
        }
    }
}

#[derive(Clone, Debug)]
struct Item {
    value: DataValue,
    initial: DataValue,
    dirty: bool,
}

/// vanilla: SynchedEntityData
#[derive(Clone, Debug, Default)]
pub struct SynchedData {
    items: Vec<Option<Item>>,
    dirty: bool,
}

/// vanilla `Entity` data slots 0..=7.
pub mod base {
    pub const SHARED_FLAGS: u8 = 0;
    pub const AIR_SUPPLY: u8 = 1;
    pub const CUSTOM_NAME: u8 = 2;
    pub const CUSTOM_NAME_VISIBLE: u8 = 3;
    pub const SILENT: u8 = 4;
    pub const NO_GRAVITY: u8 = 5;
    pub const POSE: u8 = 6;
    pub const TICKS_FROZEN: u8 = 7;
    /// First index free for subclasses (vanilla `Entity` defines 8 values).
    pub const FIRST_SUBCLASS: u8 = 8;
}

impl SynchedData {
    /// vanilla `Entity.defineSynchedData` defaults.
    pub fn for_entity() -> SynchedData {
        let mut d = SynchedData::default();
        d.define(base::SHARED_FLAGS, DataValue::Byte(0));
        d.define(base::AIR_SUPPLY, DataValue::Int(300));
        d.define(base::CUSTOM_NAME, DataValue::OptComponent(None));
        d.define(base::CUSTOM_NAME_VISIBLE, DataValue::Bool(false));
        d.define(base::SILENT, DataValue::Bool(false));
        d.define(base::NO_GRAVITY, DataValue::Bool(false));
        d.define(base::POSE, DataValue::Pose(0));
        d.define(base::TICKS_FROZEN, DataValue::Int(0));
        d
    }
    pub fn define(&mut self, idx: u8, v: DataValue) {
        let i = idx as usize;
        if self.items.len() <= i {
            self.items.resize(i + 1, None);
        }
        self.items[i] = Some(Item { initial: v.clone(), value: v, dirty: false });
    }
    pub fn get(&self, idx: u8) -> Option<&DataValue> {
        self.items.get(idx as usize)?.as_ref().map(|i| &i.value)
    }
    /// vanilla: set — marks dirty when the value changes (`ObjectUtils.notEqual`).
    pub fn set(&mut self, idx: u8, v: DataValue) {
        if let Some(Some(it)) = self.items.get_mut(idx as usize)
            && it.value != v
        {
            it.value = v;
            it.dirty = true;
            self.dirty = true;
        }
    }
    /// Set and mark dirty even if equal (vanilla `set` with a new object: identity inequality,
    /// e.g. `ItemEntity.setItem(newStack)`).
    pub fn set_forced(&mut self, idx: u8, v: DataValue) {
        if let Some(Some(it)) = self.items.get_mut(idx as usize) {
            it.value = v;
            it.dirty = true;
            self.dirty = true;
        }
    }
    /// Update without marking dirty (vanilla in-place mutation of the synched object, e.g.
    /// `itemStack.shrink(n)` on an item entity's stack: clients are not told).
    pub fn set_silently(&mut self, idx: u8, v: DataValue) {
        if let Some(Some(it)) = self.items.get_mut(idx as usize) {
            it.value = v;
        }
    }
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
    /// vanilla: packDirty — changed values (clears the flags).
    pub fn pack_dirty(&mut self) -> Vec<(u8, DataValue)> {
        if !self.dirty {
            return Vec::new();
        }
        self.dirty = false;
        let mut out = Vec::new();
        for (i, it) in self.items.iter_mut().enumerate() {
            if let Some(it) = it
                && it.dirty
            {
                it.dirty = false;
                out.push((i as u8, it.value.clone()));
            }
        }
        out
    }
    /// vanilla: getNonDefaultValues (spawn data)
    pub fn non_default(&self) -> Vec<(u8, DataValue)> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| it.as_ref().filter(|it| it.value != it.initial).map(|it| (i as u8, it.value.clone())))
            .collect()
    }
    pub fn byte(&self, idx: u8) -> i8 {
        match self.get(idx) {
            Some(DataValue::Byte(b)) => *b,
            _ => 0,
        }
    }
    pub fn int(&self, idx: u8) -> i32 {
        match self.get(idx) {
            Some(DataValue::Int(v)) => *v,
            _ => 0,
        }
    }
    pub fn bool(&self, idx: u8) -> bool {
        matches!(self.get(idx), Some(DataValue::Bool(true)))
    }
}

pub fn to_network(values: &[(u8, DataValue)], reg: &dyn crate::item::components::Registries) -> Vec<(u8, EntityDataValue)> {
    values.iter().map(|(i, v)| (*i, v.to_network(reg))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_tracking() {
        let mut d = SynchedData::for_entity();
        assert!(d.pack_dirty().is_empty());
        assert!(d.non_default().is_empty());
        d.set(base::NO_GRAVITY, DataValue::Bool(true));
        d.set(base::AIR_SUPPLY, DataValue::Int(300)); // unchanged → not dirty
        assert_eq!(d.pack_dirty(), vec![(5, DataValue::Bool(true))]);
        assert!(d.pack_dirty().is_empty());
        assert_eq!(d.non_default(), vec![(5, DataValue::Bool(true))]);
    }
}
