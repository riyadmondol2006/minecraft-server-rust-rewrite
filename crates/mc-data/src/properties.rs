//! Properties sampled from vanilla at EmptyBlockGetter / BlockPos.ZERO.
//! Geometry and world predicates may differ with neighbours or entities. Shapes are the
//! unmoved base shapes: for `has_offset` states vanilla moves collision/outline/support by
//! [`BlockState::offset`]; use the `*_at` accessors for the shape at a position.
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
    /// vanilla: BlockBehaviour.getMaxHorizontalOffset / getMaxVerticalOffset (used only if has_offset).
    pub max_horizontal_offset: f32,
    pub max_vertical_offset: f32,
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
    /// Whether vanilla moves this shape kind by [`BlockState::offset`] (some offset blocks
    /// keep an unmoved outline, e.g. short grass).
    pub collision_offset: bool,
    pub outline_offset: bool,
    pub support_offset: bool,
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
    /// Model offset at a block position (zero for states without an offset function).
    // vanilla: BlockBehaviour.Properties.offsetType (XZ / XYZ functions), Mth.getSeed
    pub fn offset(self, x: i32, _y: i32, z: i32) -> [f64; 3] {
        let p = self.physical();
        if !p.has_offset {
            return [0.0; 3];
        }
        let seed = mth_get_seed(x, 0, z);
        let unit = |shift: i64| ((seed >> shift) & 15) as f32 / 15.0f32;
        let max = p.max_horizontal_offset;
        let clamp = |v: f64| {
            if v < f64::from(-max) {
                f64::from(-max)
            } else {
                v.min(f64::from(max))
            }
        };
        let y = if p.offset_type == "XYZ" {
            (f64::from(unit(4)) - 1.0) * f64::from(p.max_vertical_offset)
        } else {
            0.0
        };
        [
            clamp((f64::from(unit(0)) - 0.5) * 0.5),
            y,
            clamp((f64::from(unit(8)) - 0.5) * 0.5),
        ]
    }
    /// Collision boxes at a position, in block-local coordinates (offset applied).
    pub fn collision_shapes_at(self, x: i32, y: i32, z: i32) -> impl Iterator<Item = Aabb> {
        let o = if self.physical().collision_offset {
            self.offset(x, y, z)
        } else {
            [0.0; 3]
        };
        moved(self.collision_shapes(), o)
    }
    pub fn outline_shapes_at(self, x: i32, y: i32, z: i32) -> impl Iterator<Item = Aabb> {
        let o = if self.physical().outline_offset {
            self.offset(x, y, z)
        } else {
            [0.0; 3]
        };
        moved(self.outline_shapes(), o)
    }
    pub fn support_shapes_at(self, x: i32, y: i32, z: i32) -> impl Iterator<Item = Aabb> {
        let o = if self.physical().support_offset {
            self.offset(x, y, z)
        } else {
            [0.0; 3]
        };
        moved(self.support_shapes(), o)
    }
}
// vanilla: Mth.getSeed(int, int, int) — int multiply wraps before widening.
fn mth_get_seed(x: i32, y: i32, z: i32) -> i64 {
    let seed = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    seed.wrapping_mul(seed)
        .wrapping_mul(42_317_861)
        .wrapping_add(seed.wrapping_mul(11))
        >> 16
}
// vanilla: VoxelShape.move adds the offset to every coordinate.
fn moved(boxes: &'static [Aabb], o: [f64; 3]) -> impl Iterator<Item = Aabb> {
    boxes.iter().map(move |b| Aabb {
        min: [b.min[0] + o[0], b.min[1] + o[1], b.min[2] + o[2]],
        max: [b.max[0] + o[0], b.max[1] + o[1], b.max[2] + o[2]],
    })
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
    // Expected bits recorded from the 26.3 jar (BlockState.getOffset / getCollisionShape / getShape).
    #[test]
    fn offset_shapes_follow_position() {
        let b = |s: &str| BlockState::parse(s).unwrap();
        let bits = |v: [f64; 3]| v.map(f64::to_bits);
        assert_eq!(b("stone").offset(5, 6, 7), [0.0; 3]);
        let bamboo = b("bamboo");
        assert_eq!(
            bits(bamboo.offset(i32::MAX, 0, i32::MIN)),
            [0xbfd0000000000000, 0, 0xbfc3333330000000]
        );
        let c: Vec<Aabb> = bamboo.collision_shapes_at(i32::MAX, 0, i32::MIN).collect();
        assert_eq!(c.len(), 1);
        assert_eq!(bits(c[0].min), [0x3fc4000000000000, 0, 0x3fd0666668000000]);
        assert_eq!(
            bits(c[0].max),
            [0x3fd6000000000000, 0x3ff0000000000000, 0x3fdc666668000000]
        );
        // The unmoved base shape differs from the one at any probed position.
        assert_ne!(bamboo.collision_shapes()[0], c[0]);
        let dripstone = b("pointed_dripstone");
        assert_eq!(
            bits(dripstone.offset(-1, 0, 3)),
            [0x3fbdddde00000000, 0, 0x3fc0000000000000]
        );
        let leaf = b("small_dripleaf");
        assert_eq!(
            bits(leaf.offset(-30_000_000, -64, 29_999_999)),
            [0xbfd0000000000000, 0xbf7b4e81a06d3a00, 0x3fc3333340000000]
        );
        // Short grass has an XYZ offset, but vanilla does not move its outline.
        let grass = b("short_grass");
        assert_ne!(grass.offset(-1, 0, 3), [0.0; 3]);
        let o: Vec<Aabb> = grass.outline_shapes_at(-1, 0, 3).collect();
        assert_eq!(o, grass.outline_shapes());
        assert_eq!(bits(o[0].min), [0x3fc0000000000000, 0, 0x3fc0000000000000]);
    }
}
