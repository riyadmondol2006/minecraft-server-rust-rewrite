//! vanilla `BlockBehaviour.canSurvive` for the blocks worldgen places (dispatched on the Java
//! class of the block, see `block_classes.rs`), `getPostProcessPos`, and attachment helpers
//! (`MultifaceBlock.canAttachTo`, `VineBlock.isAcceptableNeighbour`).

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::block_classes::BLOCK_CLASSES;
use super::blocks::{self, Dir, FluidKind, Support, T, blk};
use crate::region::WorldGenRegion;

/// Behaviour classes that matter for worldgen (most specific match of the Java class chain).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cls {
    Plain,
    Vegetation,
    /// `CropBlock`: `supports_crops` below and raw brightness >= 8.
    Crop,
    /// `CactusFlowerBlock`: `support_override_cactus_flower` or a centre-sturdy top below.
    CactusFlower,
    DryVegetation,
    Mushroom,
    NetherFungus,
    NetherRoots,
    NetherSprouts,
    Seagrass,
    TallSeagrass,
    SeaPickle,
    LilyPad,
    Azalea,
    MangrovePropagule,
    SmallDripleaf,
    DoublePlant,
    Cactus,
    SugarCane,
    Fire,
    SoulFire,
    SporeBlossom,
    LeafLitter,
    Carpet,
    MossyCarpet,
    Bamboo,
    BambooSapling,
    CoralPlant,
    CoralWallFan,
    HangingRoots,
    Torch,
    WallTorch,
    HangingMoss,
    ShelfMushroom,
    SnowLayer,
    Multiface,
    Vine,
    Cocoa,
    Leaves,
    Liquid,
}

struct ClassInfo {
    cls: Cls,
    support_tag: Option<&'static str>,
    /// `instanceof DoublePlantBlock`.
    double_plant: bool,
}

fn class_table() -> &'static Vec<ClassInfo> {
    static C: OnceLock<Vec<ClassInfo>> = OnceLock::new();
    C.get_or_init(|| {
        let mut v: Vec<ClassInfo> =
            (0..Block::COUNT).map(|_| ClassInfo { cls: Cls::Plain, support_tag: None, double_plant: false }).collect();
        for (name, chain) in BLOCK_CLASSES {
            let Some(b) = Block::from_name(&format!("minecraft:{name}")) else { continue };
            let mut cls = Cls::Plain;
            let mut tag = None;
            for word in chain.split(' ') {
                if let Some(f) = word.strip_prefix("@supportBlocks=#") {
                    tag = Some(f);
                    continue;
                }
                if word.starts_with('@') {
                    continue;
                }
                let c = match word {
                    "CropBlock" => Some(Cls::Crop),
                    "CactusFlowerBlock" => Some(Cls::CactusFlower),
                    "DryVegetationBlock" => Some(Cls::DryVegetation),
                    "MushroomBlock" => Some(Cls::Mushroom),
                    "NetherFungusBlock" => Some(Cls::NetherFungus),
                    "NetherRootsBlock" => Some(Cls::NetherRoots),
                    "NetherSproutsBlock" => Some(Cls::NetherSprouts),
                    "SeagrassBlock" => Some(Cls::Seagrass),
                    "TallSeagrassBlock" => Some(Cls::TallSeagrass),
                    "SeaPickleBlock" => Some(Cls::SeaPickle),
                    "LilyPadBlock" => Some(Cls::LilyPad),
                    "AzaleaBlock" => Some(Cls::Azalea),
                    "MangrovePropaguleBlock" => Some(Cls::MangrovePropagule),
                    "SmallDripleafBlock" => Some(Cls::SmallDripleaf),
                    "DoublePlantBlock" => Some(Cls::DoublePlant),
                    "CactusBlock" => Some(Cls::Cactus),
                    "SugarCaneBlock" => Some(Cls::SugarCane),
                    "FireBlock" => Some(Cls::Fire),
                    "SoulFireBlock" => Some(Cls::SoulFire),
                    "SporeBlossomBlock" => Some(Cls::SporeBlossom),
                    "LeafLitterBlock" => Some(Cls::LeafLitter),
                    "CarpetBlock" => Some(Cls::Carpet),
                    "MossyCarpetBlock" => Some(Cls::MossyCarpet),
                    "BambooStalkBlock" => Some(Cls::Bamboo),
                    "BambooSaplingBlock" => Some(Cls::BambooSapling),
                    "BaseCoralPlantTypeBlock" => Some(Cls::CoralPlant),
                    "BaseCoralWallFanBlock" => Some(Cls::CoralWallFan),
                    "HangingRootsBlock" => Some(Cls::HangingRoots),
                    "WallTorchBlock" | "RedstoneWallTorchBlock" => Some(Cls::WallTorch),
                    "BaseTorchBlock" => Some(Cls::Torch),
                    "HangingMossBlock" => Some(Cls::HangingMoss),
                    "ShelfMushroomBlock" => Some(Cls::ShelfMushroom),
                    "SnowLayerBlock" => Some(Cls::SnowLayer),
                    "MultifaceBlock" => Some(Cls::Multiface),
                    "VineBlock" => Some(Cls::Vine),
                    "CocoaBlock" => Some(Cls::Cocoa),
                    "LeavesBlock" => Some(Cls::Leaves),
                    "LiquidBlock" => Some(Cls::Liquid),
                    "VegetationBlock" => Some(Cls::Vegetation),
                    _ => None,
                };
                // The chain lists the most specific class first; keep the first known one, but a
                // later (more general) class never overrides it.
                if let Some(c) = c
                    && cls == Cls::Plain
                {
                    cls = c;
                }
            }
            let double_plant = chain.split(' ').any(|w| w == "DoublePlantBlock");
            v[b.0 as usize] = ClassInfo { cls, support_tag: tag, double_plant };
        }
        v
    })
}

/// `block instanceof DoublePlantBlock`.
#[inline]
pub fn is_double_plant(b: Block) -> bool {
    class_table().get(b.0 as usize).is_some_and(|c| c.double_plant)
}

#[inline]
pub fn class_of(b: Block) -> Cls {
    class_table().get(b.0 as usize).map(|c| c.cls).unwrap_or(Cls::Plain)
}

/// `Block.canSupportCenter(level, pos, direction)`.
pub fn can_support_center(r: &WorldGenRegion, x: i32, y: i32, z: i32, d: Dir) -> bool {
    let s = r.block(x, y, z);
    if d == Dir::Down && r.tags().is(s, T::UnstableBottomCenter) {
        return false;
    }
    blocks::is_face_sturdy(s, d, Support::Center)
}

/// vanilla `MultifaceBlock.canAttachTo(level, directionTowardsNeighbour, neighbourPos, state)`.
pub fn can_attach_to(neighbour: BlockState, toward: Dir) -> bool {
    let face = toward.opposite();
    blocks::is_face_sturdy(neighbour, face, Support::Full) || blocks::collision_face_full(neighbour, face)
}

fn may_place_on(r: &WorldGenRegion, c: Cls, info_tag: Option<&'static str>, below: BlockState, bx: i32, by: i32, bz: i32) -> bool {
    let t = r.tags();
    match c {
        Cls::DryVegetation => t.is(below, T::SupportsDryVegetation),
        Cls::Mushroom => blocks::is_solid_render(below),
        Cls::NetherFungus | Cls::NetherRoots => match info_tag {
            Some("minecraft:supports_crimson_fungus") => t.is(below, T::SupportsCrimsonFungus),
            Some("minecraft:supports_warped_fungus") => t.is(below, T::SupportsWarpedFungus),
            Some("minecraft:supports_crimson_roots") => t.is(below, T::SupportsCrimsonRoots),
            Some("minecraft:supports_warped_roots") => t.is(below, T::SupportsWarpedRoots),
            _ => false,
        },
        Cls::NetherSprouts => t.is(below, T::SupportsNetherSprouts),
        Cls::Seagrass | Cls::TallSeagrass => {
            blocks::is_face_sturdy(below, Dir::Up, Support::Full) && !t.is(below, T::CannotSupportSeagrass)
        }
        Cls::SeaPickle => blocks::collision_face_nonempty(below, Dir::Up) || blocks::is_face_sturdy(below, Dir::Up, Support::Full),
        Cls::LilyPad => {
            let fluid = blocks::fluid_kind(below);
            let above = blocks::fluid_kind(r.block(bx, by + 1, bz));
            // FluidTags.SUPPORTS_LILY_PAD = water (vanilla fluid tag).
            (fluid == FluidKind::Water || t.is(below, T::SupportsLilyPad)) && above == FluidKind::Empty
        }
        Cls::Azalea => t.is(below, T::SupportsAzalea),
        Cls::MangrovePropagule => t.is(below, T::SupportsMangrovePropagule),
        Cls::SmallDripleaf => {
            t.is(below, T::SupportsSmallDripleaf)
                || (blocks::fluid_kind(r.block(bx, by + 1, bz)) == FluidKind::Water
                    && blocks::fluid_is_source(r.block(bx, by + 1, bz))
                    && t.is(below, T::SupportsVegetation))
        }
        _ => t.is(below, T::SupportsVegetation),
    }
}

/// vanilla `BlockState.canSurvive(level, pos)`.
pub fn can_survive(r: &WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32) -> bool {
    let info = &class_table()[s.block().0 as usize];
    let b = blk();
    let t = r.tags();
    match info.cls {
        Cls::Plain | Cls::Leaves | Cls::Liquid | Cls::Cocoa => {
            if info.cls == Cls::Cocoa {
                let facing = Dir::from_name(s.get("facing").unwrap_or("north")).unwrap_or(Dir::North);
                let n = r.block(x + facing.step().0, y, z + facing.step().2);
                return t.is(n, T::SupportsCocoa);
            }
            true
        }
        Cls::Vegetation
        | Cls::DryVegetation
        | Cls::NetherFungus
        | Cls::NetherRoots
        | Cls::NetherSprouts
        | Cls::Azalea
        | Cls::Seagrass
        | Cls::SeaPickle
        | Cls::LilyPad => {
            let below = r.block(x, y - 1, z);
            may_place_on(r, info.cls, info.support_tag, below, x, y - 1, z)
        }
        Cls::Crop => {
            let below = r.block(x, y - 1, z);
            r.raw_brightness(x, y, z, 0) >= 8 && t.is(below, T::SupportsCrops)
        }
        Cls::CactusFlower => {
            let below = r.block(x, y - 1, z);
            t.is(below, T::SupportOverrideCactusFlower) || blocks::is_face_sturdy(below, Dir::Up, Support::Center)
        }
        Cls::Mushroom => {
            let below = r.block(x, y - 1, z);
            if t.is(below, T::OverridesMushroomLightRequirement) {
                return true;
            }
            r.raw_brightness(x, y, z, 0) < 13 && may_place_on(r, Cls::Mushroom, None, below, x, y - 1, z)
        }
        Cls::TallSeagrass => {
            if s.get("half") == Some("upper") {
                let below = r.block(x, y - 1, z);
                return below.block() == s.block() && below.get("half") == Some("lower");
            }
            let here = r.block(x, y, z);
            let below = r.block(x, y - 1, z);
            may_place_on(r, Cls::TallSeagrass, None, below, x, y - 1, z)
                && blocks::fluid_kind(here) == FluidKind::Water
                && blocks::fluid_is_full(here)
        }
        Cls::MangrovePropagule => {
            if s.get("hanging") == Some("true") {
                return t.is(r.block(x, y + 1, z), T::SupportsHangingMangrovePropagule);
            }
            let below = r.block(x, y - 1, z);
            may_place_on(r, Cls::MangrovePropagule, None, below, x, y - 1, z)
        }
        Cls::SmallDripleaf => {
            if s.get("half") == Some("upper") {
                // DoublePlantBlock upper-half rule.
                let below = r.block(x, y - 1, z);
                return below.block() == s.block() && below.get("half") == Some("lower");
            }
            let below = r.block(x, y - 1, z);
            may_place_on(r, Cls::SmallDripleaf, None, below, x, y - 1, z)
        }
        Cls::DoublePlant => {
            if s.get("half") == Some("upper") {
                let below = r.block(x, y - 1, z);
                return below.block() == s.block() && below.get("half") == Some("lower");
            }
            // VegetationBlock / subclass mayPlaceOn.
            let below = r.block(x, y - 1, z);
            may_place_on(r, Cls::Vegetation, None, below, x, y - 1, z)
        }
        Cls::Cactus => {
            for d in Dir::HORIZONTAL {
                let (dx, _, dz) = d.step();
                let n = r.block(x + dx, y, z + dz);
                if blocks::is_solid(n) || blocks::fluid_kind(n) == FluidKind::Lava {
                    return false;
                }
            }
            let below = r.block(x, y - 1, z);
            (below.block() == s.block() || t.is(below, T::SupportsCactus)) && !blocks::is_liquid(r.block(x, y + 1, z))
        }
        Cls::SugarCane => {
            let below = r.block(x, y - 1, z);
            if below.block() == s.block() {
                return true;
            }
            if t.is(below, T::SupportsSugarCane) {
                for d in Dir::HORIZONTAL {
                    let (dx, _, dz) = d.step();
                    let n = r.block(x + dx, y - 1, z + dz);
                    // FluidTags.SUPPORTS_SUGAR_CANE_ADJACENTLY = water.
                    if blocks::fluid_kind(n) == FluidKind::Water || t.is(n, T::SupportsSugarCaneAdjacently) {
                        return true;
                    }
                }
            }
            false
        }
        Cls::Fire => {
            let below = r.block(x, y - 1, z);
            blocks::is_face_sturdy(below, Dir::Up, Support::Full) || super::fire::is_valid_fire_location(r, x, y, z)
        }
        Cls::SoulFire => r.tags().is(r.block(x, y - 1, z), T::SoulFireBaseBlocks),
        Cls::SporeBlossom => can_support_center(r, x, y + 1, z, Dir::Down) && blocks::fluid_kind(r.block(x, y, z)) != FluidKind::Water,
        Cls::LeafLitter => blocks::is_face_sturdy(r.block(x, y - 1, z), Dir::Up, Support::Full),
        Cls::Carpet => !r.block(x, y - 1, z).is_air(),
        Cls::MossyCarpet => {
            let below = r.block(x, y - 1, z);
            if s.get("bottom") == Some("true") {
                !below.is_air()
            } else {
                below.block() == s.block() && below.get("bottom") == Some("true")
            }
        }
        Cls::Bamboo | Cls::BambooSapling => t.is(r.block(x, y - 1, z), T::SupportsBamboo),
        Cls::CoralPlant => blocks::is_face_sturdy(r.block(x, y - 1, z), Dir::Up, Support::Full),
        Cls::CoralWallFan => {
            let facing = Dir::from_name(s.get("facing").unwrap_or("north")).unwrap_or(Dir::North);
            let (dx, dy, dz) = facing.opposite().step();
            blocks::is_face_sturdy(r.block(x + dx, y + dy, z + dz), facing, Support::Full)
        }
        Cls::HangingRoots => blocks::is_face_sturdy(r.block(x, y + 1, z), Dir::Down, Support::Full),
        Cls::Torch => can_support_center(r, x, y - 1, z, Dir::Up),
        Cls::WallTorch => {
            let facing = Dir::from_name(s.get("facing").unwrap_or("north")).unwrap_or(Dir::North);
            let (dx, dy, dz) = facing.opposite().step();
            blocks::is_face_sturdy(r.block(x + dx, y + dy, z + dz), facing, Support::Full)
        }
        Cls::HangingMoss => {
            let above = r.block(x, y + 1, z);
            can_attach_to(above, Dir::Up) || above.block() == s.block()
        }
        Cls::ShelfMushroom => {
            let facing = Dir::from_name(s.get("facing").unwrap_or("north")).unwrap_or(Dir::North);
            let (dx, dy, dz) = facing.opposite().step();
            blocks::is_face_sturdy(r.block(x + dx, y + dy, z + dz), facing, Support::Full)
        }
        Cls::SnowLayer => {
            let below = r.block(x, y - 1, z);
            if t.is(below, T::CannotSupportSnowLayer) {
                return false;
            }
            if t.is(below, T::SupportOverrideSnowLayer) {
                return true;
            }
            blocks::collision_face_full(below, Dir::Up) || (below.block() == b.snow && below.get("layers") == Some("8"))
        }
        Cls::Multiface => {
            let mut any = false;
            for d in Dir::ALL {
                if s.get(d.name()) == Some("true") {
                    let (dx, dy, dz) = d.step();
                    if !can_attach_to(r.block(x + dx, y + dy, z + dz), d) {
                        return false;
                    }
                    any = true;
                }
            }
            any
        }
        Cls::Vine => vine_has_faces(r, vine_updated_state(r, s, x, y, z)),
    }
}

/// vanilla `VineBlock.isAcceptableNeighbour`.
pub fn vine_acceptable_neighbour(r: &WorldGenRegion, x: i32, y: i32, z: i32, toward: Dir) -> bool {
    can_attach_to(r.block(x, y, z), toward)
}

/// vanilla `VineBlock.canSupportAtFace`.
fn vine_can_support_at_face(r: &WorldGenRegion, s_block: Block, x: i32, y: i32, z: i32, d: Dir) -> bool {
    if d == Dir::Down {
        return false;
    }
    let (dx, dy, dz) = d.step();
    if vine_acceptable_neighbour(r, x + dx, y + dy, z + dz, d) {
        return true;
    }
    if !d.is_horizontal() {
        return false;
    }
    let above = r.block(x, y + 1, z);
    above.block() == s_block && above.get(d.name()) == Some("true")
}

/// vanilla `VineBlock.getUpdatedState`.
pub fn vine_updated_state(r: &WorldGenRegion, mut s: BlockState, x: i32, y: i32, z: i32) -> BlockState {
    if s.get("up") == Some("true") {
        s = blocks::set_bool(s, "up", vine_acceptable_neighbour(r, x, y + 1, z, Dir::Up));
    }
    let mut above: Option<BlockState> = None;
    for d in Dir::HORIZONTAL {
        if s.get(d.name()) == Some("true") {
            let mut can = vine_can_support_at_face(r, s.block(), x, y, z, d);
            if !can {
                let a = *above.get_or_insert_with(|| r.block(x, y + 1, z));
                can = a.block() == s.block() && a.get(d.name()) == Some("true");
            }
            s = blocks::set_bool(s, d.name(), can);
        }
    }
    s
}

fn vine_has_faces(_r: &WorldGenRegion, s: BlockState) -> bool {
    ["up", "north", "east", "south", "west"].iter().any(|p| s.get(p) == Some("true"))
}

/// vanilla `BlockState.getPostProcessPos` (mushrooms: self; soul sand, magma block: above).
pub fn post_process_pos(_r: &WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32) -> Option<(i32, i32, i32)> {
    let b = blk();
    let block = s.block();
    if block == b.brown_mushroom || block == b.red_mushroom {
        Some((x, y, z))
    } else if block == b.soul_sand || block == b.magma_block {
        Some((x, y + 1, z))
    } else {
        None
    }
}
