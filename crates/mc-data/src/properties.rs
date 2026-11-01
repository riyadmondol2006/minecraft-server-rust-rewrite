//! Properties sampled from vanilla at EmptyBlockGetter / BlockPos.ZERO.
//! Geometry and world predicates may differ with neighbours, entities, or position.
use crate::generated::properties::{ENTITIES, ITEMS, PROPERTIES, SHAPES, STATE_PROPERTIES};
use crate::{Block, BlockState, registries};
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: [f64; 3],
    pub max: [f64; 3],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FluidState {
    pub kind: &'static str,
    pub amount: u8,
    pub source: bool,
}
impl FluidState {
    pub fn is_empty(self) -> bool {
        self.kind == "minecraft:empty"
    }
}
pub struct StateProperties {
    pub hardness: f32,
    pub resistance: f32,
    pub friction: f32,
    pub speed_factor: f32,
    pub jump_factor: f32,
    pub light_emission: u8,
    pub light_block: u8,
    pub map_color: u8,
    pub skylight: bool,
    pub can_occlude: bool,
    pub solid: bool,
    pub solid_render: bool,
    pub replaceable: bool,
    pub correct_tool: bool,
    pub random_tick: bool,
    pub block_entity: bool,
    pub air: bool,
    pub ignited_by_lava: bool,
    pub emissive: bool,
    pub redstone_conductor: bool,
    pub suffocating: bool,
    pub has_offset: bool,
    pub offset_type: &'static str,
    pub instrument: &'static str,
    pub push_reaction: &'static str,
    pub block_entity_type: Option<&'static str>,
    pub fluid: FluidState,
    pub collision: u16,
    pub outline: u16,
    pub support: u16,
    pub occlusion: u16,
}
impl BlockState {
    pub fn physical(self) -> &'static StateProperties {
        &PROPERTIES[STATE_PROPERTIES[self.0 as usize] as usize]
    }
    pub fn hardness(self) -> f32 {
        self.physical().hardness
    }
    pub fn light_emission(self) -> u8 {
        self.physical().light_emission
    }
    pub fn is_randomly_ticking(self) -> bool {
        self.physical().random_tick
    }
    pub fn is_replaceable(self) -> bool {
        self.physical().replaceable
    }
    pub fn fluid(self) -> FluidState {
        self.physical().fluid
    }
    pub fn collision_shapes(self) -> &'static [Aabb] {
        SHAPES[self.physical().collision as usize]
    }
    pub fn outline_shapes(self) -> &'static [Aabb] {
        SHAPES[self.physical().outline as usize]
    }
    pub fn support_shapes(self) -> &'static [Aabb] {
        SHAPES[self.physical().support as usize]
    }
    pub fn occlusion_shapes(self) -> &'static [Aabb] {
        SHAPES[self.physical().occlusion as usize]
    }
}
pub struct ItemProperties {
    pub max_stack_size: u8,
    pub max_damage: u32,
    pub rarity: &'static str,
    pub block: Option<u16>,
    pub components_json: &'static str,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item(pub u16);
impl Item {
    pub fn from_id(id: u32) -> Option<Self> {
        ((id as usize) < ITEMS.len()).then_some(Self(id as u16))
    }
    pub fn from_name(name: &str) -> Option<Self> {
        registries::ITEM.id_of(name).map(|id| Self(id as u16))
    }
    pub fn properties(self) -> &'static ItemProperties {
        &ITEMS[self.0 as usize]
    }
    pub fn name(self) -> &'static str {
        registries::ITEM
            .name_of(self.0 as u32)
            .expect("valid item id")
    }
    pub fn max_stack_size(self) -> u8 {
        self.properties().max_stack_size
    }
    pub fn max_damage(self) -> u32 {
        self.properties().max_damage
    }
    pub fn block(self) -> Option<Block> {
        self.properties().block.map(Block)
    }
}
pub struct EntityProperties {
    pub width: f32,
    pub height: f32,
    pub eye_height: f32,
    pub category: &'static str,
    pub fire_immune: bool,
    pub tracking_range: u32,
    pub update_interval: u32,
    pub summonable: bool,
    pub attributes: &'static [(&'static str, f64)],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityKind(pub u16);
impl EntityKind {
    pub fn from_id(id: u32) -> Option<Self> {
        ((id as usize) < ENTITIES.len()).then_some(Self(id as u16))
    }
    pub fn from_name(name: &str) -> Option<Self> {
        registries::ENTITY_TYPE
            .id_of(name)
            .map(|id| Self(id as u16))
    }
    pub fn properties(self) -> &'static EntityProperties {
        &ENTITIES[self.0 as usize]
    }
    pub fn dimensions(self) -> [f32; 3] {
        let p = self.properties();
        [p.width, p.height, p.eye_height]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracted_properties() {
        let stone = BlockState::parse("stone").unwrap();
        assert_eq!(stone.hardness(), 1.5);
        assert_eq!(
            stone.collision_shapes(),
            &[Aabb {
                min: [0.; 3],
                max: [1.; 3]
            }]
        );
        assert!(BlockState::AIR.collision_shapes().is_empty());
        assert!(BlockState::parse("water[level=0]").unwrap().fluid().source);
        assert!(!BlockState::parse("water[level=1]").unwrap().fluid().source);
        assert!(
            BlockState::parse("oak_stairs[waterlogged=true]")
                .unwrap()
                .has_fluid()
        );
        assert_eq!(
            Item::from_name("minecraft:diamond_sword")
                .unwrap()
                .max_stack_size(),
            1
        );
        assert_eq!(
            EntityKind::from_name("minecraft:player")
                .unwrap()
                .dimensions(),
            [0.6, 1.8, 1.62]
        );
        for id in 0..BlockState::COUNT {
            let s = BlockState(id as u16);
            assert_eq!(s.has_fluid(), !s.fluid().is_empty());
            let _ = s.collision_shapes();
        }
    }
}
