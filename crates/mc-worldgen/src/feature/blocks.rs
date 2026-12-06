//! Block ids, block tags and the block-behaviour queries features need (vanilla
//! `BlockBehaviour.BlockStateBase`: `isFaceSturdy`, `isSolid`, `canBeReplaced`, `getFluidState`).
//! Tags are data-driven (read through the generator's `ResourceSource`).

use std::sync::OnceLock;

use mc_data::{Aabb, Block, BlockState};

use crate::density::parse::{Loader, PResult};
use crate::tags::resolve_tag;

macro_rules! block_ids {
    ($($f:ident),* $(,)?) => {
        /// Block registry ids used by feature code.
        #[allow(non_snake_case)]
        pub struct Blk { $(pub $f: Block,)* }
        /// The block id table (resolved once from mc-data).
        pub fn blk() -> &'static Blk {
            static B: OnceLock<Blk> = OnceLock::new();
            B.get_or_init(|| Blk {
                $($f: Block::from_name(concat!("minecraft:", stringify!($f)))
                    .unwrap_or_else(|| panic!("vanilla block {} missing from mc-data", stringify!($f))),)*
            })
        }
    };
}

block_ids!(
    air,
    cave_air,
    void_air,
    water,
    lava,
    stone,
    dirt,
    grass_block,
    podzol,
    mycelium,
    coarse_dirt,
    rooted_dirt,
    moss_block,
    mud,
    farmland,
    snow,
    snow_block,
    ice,
    packed_ice,
    blue_ice,
    bedrock,
    obsidian,
    end_stone,
    netherrack,
    soul_sand,
    soul_soil,
    basalt,
    blackstone,
    magma_block,
    crimson_nylium,
    warped_nylium,
    bamboo,
    bamboo_sapling,
    sand,
    red_sand,
    gravel,
    clay,
    sandstone,
    cobblestone,
    mossy_cobblestone,
    chest,
    spawner,
    vine,
    cocoa,
    bee_nest,
    glowstone,
    sea_pickle,
    kelp,
    kelp_plant,
    seagrass,
    tall_seagrass,
    sugar_cane,
    cactus,
    pumpkin,
    melon,
    lily_pad,
    fire,
    soul_fire,
    pointed_dripstone,
    dripstone_block,
    amethyst_block,
    budding_amethyst,
    calcite,
    smooth_basalt,
    glow_lichen,
    sculk,
    sculk_vein,
    sculk_catalyst,
    sculk_shrieker,
    sculk_sensor,
    chorus_plant,
    chorus_flower,
    end_portal,
    end_gateway,
    end_rod,
    iron_bars,
    crying_obsidian,
    mangrove_roots,
    muddy_mangrove_roots,
    mangrove_propagule,
    moss_carpet,
    pale_moss_carpet,
    pale_moss_block,
    pale_hanging_moss,
    hanging_roots,
    big_dripleaf,
    big_dripleaf_stem,
    small_dripleaf,
    cave_vines,
    cave_vines_plant,
    spore_blossom,
    azalea,
    flowering_azalea,
    twisting_vines,
    twisting_vines_plant,
    weeping_vines,
    weeping_vines_plant,
    nether_wart_block,
    warped_wart_block,
    shroomlight,
    crimson_stem,
    warped_stem,
    crimson_fungus,
    warped_fungus,
    red_mushroom_block,
    brown_mushroom_block,
    mushroom_stem,
    creaking_heart,
    shelf_mushroom,
    leaf_litter,
    tuff,
    deepslate,
    short_grass,
    tall_grass,
    fern,
    large_fern,
    dead_bush,
    bush,
    firefly_bush,
    short_dry_grass,
    tall_dry_grass,
    sweet_berry_bush,
    dandelion,
    poppy,
    torchflower,
    wither_rose,
    pink_petals,
    wildflowers,
    brown_mushroom,
    red_mushroom,
    nether_sprouts,
    crimson_roots,
    warped_roots,
    sunflower,
    lilac,
    rose_bush,
    peony,
    closed_eyeblossom,
    open_eyeblossom,
    beehive,
    suspicious_sand,
    suspicious_gravel
);

macro_rules! code_tags {
    ($($v:ident = $n:literal),* $(,)?) => {
        /// Block tags referenced from feature / block code (vanilla `BlockTags`).
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum T { $($v,)* }
        impl T {
            pub const ALL: &'static [T] = &[$(T::$v,)*];
            pub fn name(self) -> &'static str {
                match self { $(T::$v => concat!("minecraft:", $n),)* }
            }
        }
    };
}

code_tags!(
    Air = "air",
    Leaves = "leaves",
    Logs = "logs",
    Dirt = "dirt",
    Sand = "sand",
    Ice = "ice",
    Snow = "snow",
    FeaturesCannotReplace = "features_cannot_replace",
    LavaPoolStoneCannotReplace = "lava_pool_stone_cannot_replace",
    BaseStoneOverworld = "base_stone_overworld",
    BaseStoneNether = "base_stone_nether",
    ReplaceableByTrees = "replaceable_by_trees",
    ReplaceableByMushrooms = "replaceable_by_mushrooms",
    Replaceable = "replaceable",
    GeodeInvalidBlocks = "geode_invalid_blocks",
    SupportsVegetation = "supports_vegetation",
    SupportsDryVegetation = "supports_dry_vegetation",
    SupportsAzalea = "supports_azalea",
    SupportsBamboo = "supports_bamboo",
    SupportsBigDripleaf = "supports_big_dripleaf",
    SupportsCactus = "supports_cactus",
    SupportsChorusFlower = "supports_chorus_flower",
    SupportsChorusPlant = "supports_chorus_plant",
    SupportsCocoa = "supports_cocoa",
    SupportsCrimsonFungus = "supports_crimson_fungus",
    SupportsCrimsonRoots = "supports_crimson_roots",
    SupportsWarpedFungus = "supports_warped_fungus",
    SupportsWarpedRoots = "supports_warped_roots",
    SupportsHangingMangrovePropagule = "supports_hanging_mangrove_propagule",
    SupportsLilyPad = "supports_lily_pad",
    SupportsMangrovePropagule = "supports_mangrove_propagule",
    SupportsNetherSprouts = "supports_nether_sprouts",
    SupportsSmallDripleaf = "supports_small_dripleaf",
    SupportsSugarCane = "supports_sugar_cane",
    SupportsSugarCaneAdjacently = "supports_sugar_cane_adjacently",
    SupportOverrideSnowLayer = "support_override_snow_layer",
    CannotSupportSnowLayer = "cannot_support_snow_layer",
    CannotSupportSeagrass = "cannot_support_seagrass",
    CannotSupportKelp = "cannot_support_kelp",
    OverridesMushroomLightRequirement = "overrides_mushroom_light_requirement",
    UnstableBottomCenter = "unstable_bottom_center",
    MossReplaceable = "moss_replaceable",
    LushGroundReplaceable = "lush_ground_replaceable",
    AzaleaRootReplaceable = "azalea_root_replaceable",
    SculkReplaceableWorldGen = "sculk_replaceable_world_gen",
    DripstoneReplaceableBlocks = "dripstone_replaceable_blocks",
    IceSpikeReplaceable = "ice_spike_replaceable",
    CannotPlaceBasaltPillarOn = "cannot_place_basalt_pillar_on",
    MangroveLogsCanGrowThrough = "mangrove_logs_can_grow_through",
    MangroveRootsCanGrowThrough = "mangrove_roots_can_grow_through",
    CannotReplaceBelowTreeTrunk = "cannot_replace_below_tree_trunk",
    BeneathTreePodzolReplaceable = "beneath_tree_podzol_replaceable",
    BeneathBambooPodzolReplaceable = "beneath_bamboo_podzol_replaceable",
    HugeBrownMushroomCanPlaceOn = "huge_brown_mushroom_can_place_on",
    HugeRedMushroomCanPlaceOn = "huge_red_mushroom_can_place_on",
    ForestRockCanPlaceOn = "forest_rock_can_place_on",
    Nylium = "nylium",
    WartBlocks = "wart_blocks",
    CoralBlocks = "coral_blocks",
    Corals = "corals",
    WallCorals = "wall_corals",
    CoralPlants = "coral_plants",
    Flowers = "flowers",
    SmallFlowers = "small_flowers",
    Saplings = "saplings",
    SubstrateOverworld = "substrate_overworld",
    Speleothems = "speleothems",
    SulfurSpikeReplaceableBlocks = "sulfur_spike_replaceable_blocks",
    BlocksMotion = "blocks_motion",
    PreventsNearbyLeafDecay = "prevents_nearby_leaf_decay",
    Mud = "mud",
    MossBlocks = "moss_blocks",
    WashedAwayByFluids = "washed_away_by_fluids",
    Impermeable = "impermeable",
    SoulFireBaseBlocks = "soul_fire_base_blocks",
    EnablesBubbleColumnDragDown = "enables_bubble_column_drag_down",
    SculkReplaceable = "sculk_replaceable",
    SculkGrowthInhibitors = "sculk_growth_inhibitors",
    EnablesBubbleColumnPushUp = "enables_bubble_column_push_up",
    Fire = "fire",
    Walls = "walls",
    MaintainsFarmland = "maintains_farmland",
    SupportsFrogspawn = "supports_frogspawn",
    CausesContinuousGeyserEruptions = "causes_continuous_geyser_eruptions",
    CausesPeriodicGeyserEruptions = "causes_periodic_geyser_eruptions",
    SupportsCrops = "supports_crops",
    SupportOverrideCactusFlower = "support_override_cactus_flower",
);

/// Membership of every block in every [`T`] tag, plus fluid-side helpers. Built per generator
/// from the data pack, so data packs that change tags are honoured.
pub struct Tags {
    bits: Vec<u128>,
}

impl Tags {
    /// No block in any tag.
    pub fn empty() -> Tags {
        Tags { bits: vec![0u128; Block::COUNT] }
    }
    pub fn load(loader: &Loader) -> PResult<Tags> {
        assert!(T::ALL.len() <= 128);
        let mut bits = vec![0u128; Block::COUNT];
        for &t in T::ALL {
            // Missing tags are empty (vanilla: an unbound tag key matches nothing).
            let names = resolve_tag(loader, "block", t.name()).unwrap_or_default();
            for n in names {
                if let Some(b) = Block::from_name(&n) {
                    bits[b.0 as usize] |= 1u128 << (t as u8);
                }
            }
        }
        Ok(Tags { bits })
    }
    #[inline]
    pub fn is(&self, s: BlockState, t: T) -> bool {
        self.bits.get(s.block().0 as usize).is_some_and(|b| b & (1u128 << (t as u8)) != 0)
    }
    #[inline]
    pub fn block_is(&self, b: Block, t: T) -> bool {
        self.bits.get(b.0 as usize).is_some_and(|x| x & (1u128 << (t as u8)) != 0)
    }
}

/// Fluid of a state (vanilla `FluidState`): kind + amount + source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FluidKind {
    Empty,
    Water,
    Lava,
}

#[inline]
pub fn fluid_kind(s: BlockState) -> FluidKind {
    let f = s.fluid();
    match f.kind {
        "minecraft:water" | "minecraft:flowing_water" => FluidKind::Water,
        "minecraft:lava" | "minecraft:flowing_lava" => FluidKind::Lava,
        _ => FluidKind::Empty,
    }
}

/// vanilla `FluidState.isSource()` for a non-empty fluid.
#[inline]
pub fn fluid_is_source(s: BlockState) -> bool {
    let f = s.fluid();
    !f.is_empty() && f.source
}

/// vanilla `FluidState.getAmount()` (8 for sources).
#[inline]
pub fn fluid_amount(s: BlockState) -> i32 {
    s.fluid().amount as i32
}

/// vanilla `FluidState.isFull()` (amount 8).
#[inline]
pub fn fluid_is_full(s: BlockState) -> bool {
    !s.fluid().is_empty() && s.fluid().amount == 8
}

/// vanilla `BlockStateBase.isSolid()` (legacy "solid" flag).
#[inline]
pub fn is_solid(s: BlockState) -> bool {
    s.physical().solid
}

/// vanilla `BlockStateBase.isSolidRender()`.
#[inline]
pub fn is_solid_render(s: BlockState) -> bool {
    s.physical().solid_render
}

/// vanilla `BlockStateBase.canBeReplaced()` (the `replaceable` property flag).
#[inline]
pub fn can_be_replaced(s: BlockState) -> bool {
    s.physical().replaceable
}

/// vanilla `BlockStateBase.liquid()` (the `liquid` property: water/lava blocks).
#[inline]
pub fn is_liquid(s: BlockState) -> bool {
    let b = blk();
    s.block() == b.water || s.block() == b.lava
}

/// vanilla `BlockStateBase.hasBlockEntity()`.
#[inline]
pub fn has_block_entity(s: BlockState) -> bool {
    s.physical().block_entity
}

/// vanilla `SupportType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Full = 0,
    Center = 1,
    Rigid = 2,
}

/// vanilla `Direction` (3D data value order: DOWN, UP, NORTH, SOUTH, WEST, EAST).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Down = 0,
    Up = 1,
    North = 2,
    South = 3,
    West = 4,
    East = 5,
}

impl Dir {
    pub const ALL: [Dir; 6] = [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East];
    /// vanilla `Direction.Plane.HORIZONTAL` order.
    pub const HORIZONTAL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];
    pub const VERTICAL: [Dir; 2] = [Dir::Up, Dir::Down];
    #[inline]
    pub fn step(self) -> (i32, i32, i32) {
        match self {
            Dir::Down => (0, -1, 0),
            Dir::Up => (0, 1, 0),
            Dir::North => (0, 0, -1),
            Dir::South => (0, 0, 1),
            Dir::West => (-1, 0, 0),
            Dir::East => (1, 0, 0),
        }
    }
    pub fn opposite(self) -> Dir {
        match self {
            Dir::Down => Dir::Up,
            Dir::Up => Dir::Down,
            Dir::North => Dir::South,
            Dir::South => Dir::North,
            Dir::West => Dir::East,
            Dir::East => Dir::West,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Dir::Down => "down",
            Dir::Up => "up",
            Dir::North => "north",
            Dir::South => "south",
            Dir::West => "west",
            Dir::East => "east",
        }
    }
    pub fn from_name(s: &str) -> Option<Dir> {
        Some(match s {
            "down" => Dir::Down,
            "up" => Dir::Up,
            "north" => Dir::North,
            "south" => Dir::South,
            "west" => Dir::West,
            "east" => Dir::East,
            _ => return None,
        })
    }
    /// 0 = x, 1 = y, 2 = z.
    pub fn axis(self) -> usize {
        match self {
            Dir::West | Dir::East => 0,
            Dir::Down | Dir::Up => 1,
            Dir::North | Dir::South => 2,
        }
    }
    pub fn is_horizontal(self) -> bool {
        self.axis() != 1
    }
    pub fn axis_name(self) -> &'static str {
        ["x", "y", "z"][self.axis()]
    }
    /// vanilla `Direction.getClockWise()` (horizontal only; vertical unchanged).
    pub fn clockwise(self) -> Dir {
        match self {
            Dir::North => Dir::East,
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            Dir::West => Dir::North,
            d => d,
        }
    }
    pub fn counter_clockwise(self) -> Dir {
        match self {
            Dir::North => Dir::West,
            Dir::West => Dir::South,
            Dir::South => Dir::East,
            Dir::East => Dir::North,
            d => d,
        }
    }
    /// vanilla `Direction.from2DDataValue` (S, W, N, E).
    pub fn from_2d(i: i32) -> Dir {
        [Dir::South, Dir::West, Dir::North, Dir::East][(i.rem_euclid(4)) as usize]
    }
    /// vanilla `Direction.from3DDataValue`.
    pub fn from_3d(i: i32) -> Dir {
        Dir::ALL[(i.rem_euclid(6)) as usize]
    }
}

/// vanilla `Direction.getRandom(random)`: `values()[nextInt(6)]`.
pub fn random_direction(r: &mut dyn crate::random::Rng) -> Dir {
    Dir::ALL[r.next_int_bound(6) as usize]
}

/// vanilla `Direction.Plane.HORIZONTAL.getRandomDirection(random)`.
pub fn random_horizontal(r: &mut dyn crate::random::Rng) -> Dir {
    Dir::HORIZONTAL[r.next_int_bound(4) as usize]
}

fn faces_table() -> &'static Vec<u32> {
    static F: OnceLock<Vec<u32>> = OnceLock::new();
    F.get_or_init(|| {
        let mut v = vec![0u32; BlockState::COUNT];
        for (i, out) in v.iter_mut().enumerate() {
            let s = BlockState(i as u16);
            let shapes = s.support_shapes();
            let mut bits = 0u32;
            for d in Dir::ALL {
                for (k, sup) in [Support::Full, Support::Center, Support::Rigid].into_iter().enumerate() {
                    if face_supports(shapes, d, sup) {
                        bits |= 1 << (d as usize * 3 + k);
                    }
                }
            }
            *out = bits;
        }
        v
    })
}

/// 2D boxes of the shape's cross-section just inside the face `d` (vanilla `getFaceShape`).
fn face_slice(shapes: &[Aabb], d: Dir) -> Vec<[f64; 4]> {
    let axis = d.axis();
    let coord = if matches!(d, Dir::Up | Dir::South | Dir::East) { 0.9999999 } else { 1.0e-7 };
    let (a, b) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    shapes
        .iter()
        .filter(|bx| bx.min[axis] <= coord && coord < bx.max[axis])
        .map(|bx| [bx.min[a], bx.max[a], bx.min[b], bx.max[b]])
        .collect()
}

/// Whether the union of 2D boxes covers every point of the target rectangles.
fn covers(boxes: &[[f64; 4]], targets: &[[f64; 4]]) -> bool {
    let mut xs: Vec<f64> = Vec::new();
    let mut ys: Vec<f64> = Vec::new();
    for r in boxes.iter().chain(targets.iter()) {
        xs.push(r[0]);
        xs.push(r[1]);
        ys.push(r[2]);
        ys.push(r[3]);
    }
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    for t in targets {
        for i in 0..xs.len().saturating_sub(1) {
            let cx = (xs[i] + xs[i + 1]) / 2.0;
            if cx <= t[0] || cx >= t[1] {
                continue;
            }
            for j in 0..ys.len().saturating_sub(1) {
                let cy = (ys[j] + ys[j + 1]) / 2.0;
                if cy <= t[2] || cy >= t[3] {
                    continue;
                }
                if !boxes.iter().any(|b| cx > b[0] && cx < b[1] && cy > b[2] && cy < b[3]) {
                    return false;
                }
            }
        }
    }
    true
}

fn face_supports(shapes: &[Aabb], d: Dir, sup: Support) -> bool {
    let face = face_slice(shapes, d);
    if face.is_empty() {
        return false;
    }
    const S: f64 = 1.0 / 16.0;
    match sup {
        Support::Full => covers(&face, &[[0.0, 1.0, 0.0, 1.0]]),
        // Block.column(2, 0, 10): x/z 7..9 (the column's other extent is the face depth).
        Support::Center => covers(&face, &[[7.0 * S, 9.0 * S, 7.0 * S, 9.0 * S]]),
        // block minus Block.column(12, 0, 16): a 2-pixel ring.
        Support::Rigid => {
            covers(&face, &[[0.0, 1.0, 0.0, 2.0 * S], [0.0, 1.0, 14.0 * S, 1.0], [0.0, 2.0 * S, 0.0, 1.0], [14.0 * S, 1.0, 0.0, 1.0]])
        }
    }
}

/// vanilla `BlockStateBase.isFaceSturdy(level, pos, direction, supportType)` (cached per state,
/// computed from the support shape at the origin like vanilla's `Cache`).
#[inline]
pub fn is_face_sturdy(s: BlockState, d: Dir, sup: Support) -> bool {
    faces_table()[s.0 as usize] & (1 << (d as usize * 3 + sup as usize)) != 0
}

fn collision_faces_table() -> &'static Vec<u8> {
    static F: OnceLock<Vec<u8>> = OnceLock::new();
    F.get_or_init(|| {
        let mut v = vec![0u8; BlockState::COUNT];
        for (i, out) in v.iter_mut().enumerate() {
            let shapes = BlockState(i as u16).collision_shapes();
            let mut bits = 0u8;
            for d in Dir::ALL {
                if !face_slice(shapes, d).is_empty() {
                    bits |= 1 << (d as usize);
                }
            }
            *out = bits;
        }
        v
    })
}

fn collision_full_table() -> &'static Vec<u8> {
    static F: OnceLock<Vec<u8>> = OnceLock::new();
    F.get_or_init(|| {
        let mut v = vec![0u8; BlockState::COUNT];
        for (i, out) in v.iter_mut().enumerate() {
            let shapes = BlockState(i as u16).collision_shapes();
            let mut bits = 0u8;
            for d in Dir::ALL {
                if covers_nonempty(&face_slice(shapes, d)) {
                    bits |= 1 << (d as usize);
                }
            }
            *out = bits;
        }
        v
    })
}

/// Whether the cross-section of `shapes` at face `d` covers the full unit square.
pub fn shape_face_full(shapes: &[Aabb], d: Dir) -> bool {
    covers_nonempty(&face_slice(shapes, d))
}

fn covers_nonempty(face: &[[f64; 4]]) -> bool {
    !face.is_empty() && covers(face, &[[0.0, 1.0, 0.0, 1.0]])
}

/// vanilla `Block.isFaceFull(state.getCollisionShape(level, pos), d)`.
#[inline]
pub fn collision_face_full(s: BlockState, d: Dir) -> bool {
    collision_full_table()[s.0 as usize] & (1 << (d as usize)) != 0
}

/// Whether the collision shape's face cross-section in `d` is non-empty
/// (`!getCollisionShape().getFaceShape(d).isEmpty()`).
pub fn collision_face_nonempty(s: BlockState, d: Dir) -> bool {
    collision_faces_table()[s.0 as usize] & (1 << (d as usize)) != 0
}

/// vanilla `isCollisionShapeFullBlock` (collision shape equals the unit cube).
pub fn is_collision_full_block(s: BlockState) -> bool {
    let c = s.collision_shapes();
    if c.is_empty() {
        return false;
    }
    let all = Dir::ALL.iter().all(|&d| covers(&face_slice(c, d), &[[0.0, 1.0, 0.0, 1.0]]));
    all && c.iter().any(|b| b.min == [0.0; 3] && b.max == [1.0; 3])
}

/// Property helpers (never panic: vanilla would throw on a missing property, data cannot reach
/// that with vanilla blocks; on custom data the state is returned unchanged).
#[inline]
pub fn set(s: BlockState, name: &str, value: &str) -> BlockState {
    s.with(name, value).unwrap_or(s)
}

#[inline]
pub fn set_bool(s: BlockState, name: &str, value: bool) -> BlockState {
    set(s, name, if value { "true" } else { "false" })
}

#[inline]
pub fn set_int(s: BlockState, name: &str, value: i32) -> BlockState {
    let mut buf = itoa(value);
    set(s, name, buf.as_str_mut())
}

/// Small integer formatting without allocation.
pub struct Itoa {
    buf: [u8; 12],
    len: usize,
}

impl Itoa {
    pub fn as_str_mut(&mut self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("0")
    }
}

pub fn itoa(v: i32) -> Itoa {
    let mut buf = [0u8; 12];
    let s = v.to_string();
    let b = s.as_bytes();
    buf[..b.len()].copy_from_slice(b);
    Itoa { buf, len: b.len() }
}

#[inline]
pub fn get(s: BlockState, name: &str) -> Option<&'static str> {
    s.get(name)
}

#[inline]
pub fn get_bool(s: BlockState, name: &str) -> bool {
    s.get(name) == Some("true")
}

#[inline]
pub fn get_int(s: BlockState, name: &str) -> i32 {
    s.get(name).and_then(|v| v.parse().ok()).unwrap_or(0)
}

#[inline]
pub fn has_prop(s: BlockState, name: &str) -> bool {
    s.get(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sturdy_faces_of_common_blocks() {
        let stone = blk().stone.default_state();
        for d in Dir::ALL {
            assert!(is_face_sturdy(stone, d, Support::Full));
        }
        let slab = BlockState::parse("minecraft:stone_slab[type=bottom]").unwrap();
        assert!(!is_face_sturdy(slab, Dir::Up, Support::Full));
        assert!(is_face_sturdy(slab, Dir::Down, Support::Full));
        let air = BlockState::AIR;
        assert!(!is_face_sturdy(air, Dir::Up, Support::Full));
        let leaves = Block::from_name("minecraft:oak_leaves").unwrap().default_state();
        assert!(!is_face_sturdy(leaves, Dir::Up, Support::Full));
        let fence = Block::from_name("minecraft:oak_fence").unwrap().default_state();
        assert!(is_face_sturdy(fence, Dir::Up, Support::Center));
        assert!(!is_face_sturdy(fence, Dir::Up, Support::Full));
    }
}
