//! vanilla `BlockState.updateShape` (dispatched over the block's Java class chain, so `super`
//! calls compose like in vanilla) and `StructureTemplate.updateShapeAtEdge` over a
//! `BitSetDiscreteVoxelShape`. Classes whose override is not ported are reported through
//! `unimplemented_once` and leave the state unchanged.

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::block_classes::BLOCK_CLASSES;
use super::blocks::{self, blk, Dir, FluidKind, Support, T};
use super::survive::{can_attach_to, can_survive, vine_updated_state};
use crate::region::WorldGenRegion;

/// Classes of the chain that override `updateShape` (most specific first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum U {
    Leaves,
    Snowy,
    Vegetation,
    DoublePlant,
    Vine,
    Cocoa,
    HangingMoss,
    CreakingHeart,
    ShelfMushroom,
    MangroveRoots,
    MangrovePropagule,
    Liquid,
    Multiface,
    SnowLayer,
    HangingRoots,
    Seagrass,
    GrowingHead,
    GrowingBody,
    Carpet,
    MossyCarpet,
    SugarCane,
    Cactus,
    Falling,
    WaterloggedTransparent,
    HugeMushroom,
    SeaPickle,
    SmallDripleaf,
    BigDripleaf,
    BigDripleafStem,
    SporeBlossom,
    BambooStalk,
    BambooSapling,
    BaseCoralPlantType,
    LiveCoralPlant,
    BaseCoralWallFan,
    LiveCoralWallFan,
    CoralBlock,
    AmethystCluster,
    BaseTorch,
    /// `BeehiveBlock` only reacts to an adjacent fire block entity-side; state unchanged.
    Beehive,
    Unsupported(&'static str),
}

/// Every class with an `updateShape` override in 26.3 (`net.minecraft.world.level.block`).
const OVERRIDING: &[&str] = &[
    "BasePressurePlateBlock", "AbstractBedBlock", "AttachedStemBlock", "BellBlock", "BannerBlock", "BarrierBlock",
    "BrushableBlock", "BaseRailBlock", "CandleCakeBlock", "BubbleColumnBlock", "ChorusFlowerBlock", "CandleBlock",
    "CeilingHangingSignBlock", "CampfireBlock", "ChestBlock", "CopperGolemStatueBlock", "ConduitBlock", "CakeBlock",
    "CopperChestBlock", "ChainBlock", "DecoratedPotBlock", "EnderChestBlock", "ConcretePowderBlock", "ChorusPlantBlock",
    "ComparatorBlock", "DriedGhastBlock", "FenceGateBlock", "FireBlock", "FaceAttachedHorizontalDirectionalBlock",
    "LadderBlock", "DoorBlock", "FrogspawnBlock", "LanternBlock", "FarmlandBlock", "FlowerPotBlock", "FenceBlock",
    "PathBlock", "PotentSulfurBlock", "PitcherCropBlock", "NoteBlock", "LightningRodBlock", "RedstoneWireBlock",
    "IronBarsBlock", "NetherPortalBlock", "SpeleothemBlock", "RepeaterBlock", "ObserverBlock", "SculkSensorBlock",
    "SculkShriekerBlock", "SignBlock", "WallHangingSignBlock", "HeavyCoreBlock", "StairBlock", "LightBlock",
    "WallSignBlock", "SoulFireBlock", "TripWireHookBlock", "StandingSignBlock", "RedstoneWallTorchBlock", "SlabBlock",
    "ShelfBlock", "ScaffoldingBlock", "TripWireBlock", "TrapDoorBlock", "WallBannerBlock", "WallTorchBlock", "WallBlock",
];

fn class_u(word: &'static str) -> Option<U> {
    Some(match word {
        "LeavesBlock" => U::Leaves,
        "SnowyBlock" => U::Snowy,
        "VegetationBlock" => U::Vegetation,
        "DoublePlantBlock" => U::DoublePlant,
        "VineBlock" => U::Vine,
        "CocoaBlock" => U::Cocoa,
        "HangingMossBlock" => U::HangingMoss,
        "CreakingHeartBlock" => U::CreakingHeart,
        "ShelfMushroomBlock" => U::ShelfMushroom,
        "MangroveRootsBlock" => U::MangroveRoots,
        "MangrovePropaguleBlock" => U::MangrovePropagule,
        "LiquidBlock" => U::Liquid,
        "MultifaceBlock" => U::Multiface,
        "SnowLayerBlock" => U::SnowLayer,
        "HangingRootsBlock" => U::HangingRoots,
        "SeagrassBlock" => U::Seagrass,
        "GrowingPlantHeadBlock" => U::GrowingHead,
        "GrowingPlantBodyBlock" => U::GrowingBody,
        "CarpetBlock" => U::Carpet,
        "MossyCarpetBlock" => U::MossyCarpet,
        "SugarCaneBlock" => U::SugarCane,
        "CactusBlock" => U::Cactus,
        "FallingBlock" => U::Falling,
        "WaterloggedTransparentBlock" => U::WaterloggedTransparent,
        "HugeMushroomBlock" => U::HugeMushroom,
        "SeaPickleBlock" => U::SeaPickle,
        "SmallDripleafBlock" => U::SmallDripleaf,
        "BigDripleafBlock" => U::BigDripleaf,
        "BigDripleafStemBlock" => U::BigDripleafStem,
        "SporeBlossomBlock" => U::SporeBlossom,
        "BambooStalkBlock" => U::BambooStalk,
        "BambooSaplingBlock" => U::BambooSapling,
        "BaseCoralPlantTypeBlock" => U::BaseCoralPlantType,
        "CoralPlantBlock" | "CoralFanBlock" => U::LiveCoralPlant,
        "BaseCoralWallFanBlock" => U::BaseCoralWallFan,
        "CoralWallFanBlock" => U::LiveCoralWallFan,
        "CoralBlock" => U::CoralBlock,
        "AmethystClusterBlock" => U::AmethystCluster,
        "BaseTorchBlock" => U::BaseTorch,
        "BeehiveBlock" => U::Beehive,
        w if OVERRIDING.contains(&w) => U::Unsupported(w),
        _ => return None,
    })
}

fn chains() -> &'static Vec<Box<[U]>> {
    static C: OnceLock<Vec<Box<[U]>>> = OnceLock::new();
    C.get_or_init(|| {
        let mut v: Vec<Box<[U]>> = (0..Block::COUNT).map(|_| Box::<[U]>::default()).collect();
        for (name, chain) in BLOCK_CLASSES {
            let Some(b) = Block::from_name(&format!("minecraft:{name}")) else { continue };
            let list: Vec<U> = chain.split(' ').filter(|w| !w.starts_with('@')).filter_map(class_u).collect();
            v[b.0 as usize] = list.into_boxed_slice();
        }
        v
    })
}

/// Growth data of a `GrowingPlantBlock` (head, body, growth direction, schedules fluid ticks).
fn growing(block: Block) -> Option<(Block, Block, Dir, bool)> {
    let b = blk();
    if block == b.kelp || block == b.kelp_plant {
        Some((b.kelp, b.kelp_plant, Dir::Up, true))
    } else if block == b.weeping_vines || block == b.weeping_vines_plant {
        Some((b.weeping_vines, b.weeping_vines_plant, Dir::Down, false))
    } else if block == b.twisting_vines || block == b.twisting_vines_plant {
        Some((b.twisting_vines, b.twisting_vines_plant, Dir::Up, false))
    } else if block == b.cave_vines || block == b.cave_vines_plant {
        Some((b.cave_vines, b.cave_vines_plant, Dir::Down, false))
    } else {
        None
    }
}

/// vanilla `GrowingPlantBlock.canSurvive` (kelp: `canAttachTo` excludes `cannot_support_kelp`).
fn growing_can_survive(r: &WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32) -> bool {
    let Some((head, body, dir, _)) = growing(s.block()) else { return true };
    let (dx, dy, dz) = dir.opposite().step();
    let att = r.block(x + dx, y + dy, z + dz);
    if head == blk().kelp && r.tags().is(att, T::CannotSupportKelp) {
        return false;
    }
    att.block() == head || att.block() == body || blocks::is_face_sturdy(att, dir, Support::Full)
}

fn facing(s: BlockState) -> Dir {
    s.get("facing").and_then(Dir::from_name).unwrap_or(Dir::North)
}

/// vanilla `LeavesBlock.getOptionalDistanceAt`.
pub fn optional_leaf_distance(r: &WorldGenRegion, s: BlockState) -> Option<i32> {
    if r.tags().is(s, T::PreventsNearbyLeafDecay) {
        Some(0)
    } else if blocks::has_prop(s, "distance") {
        Some(blocks::get_int(s, "distance"))
    } else {
        None
    }
}

/// vanilla `BlockStateBase.updateShape(level, ticks, pos, direction, neighbourPos, neighbourState, level.getRandom())`
/// with a `WorldGenRegion` as level and tick access.
pub fn update_shape(r: &mut WorldGenRegion, s: BlockState, pos: (i32, i32, i32), d: Dir, npos: (i32, i32, i32), ns: BlockState) -> BlockState {
    let chain = &chains()[s.block().0 as usize];
    let _ = npos; // vanilla passes the neighbour position; no ported override needs it
    upd(r, chain, s, pos, d, ns)
}

fn upd(r: &mut WorldGenRegion, chain: &[U], s: BlockState, pos: (i32, i32, i32), d: Dir, ns: BlockState) -> BlockState {
    let Some((&u, sup)) = chain.split_first() else { return s };
    let (x, y, z) = pos;
    let b = blk();
    let air = BlockState::AIR;
    let waterlogged = blocks::get_bool(s, "waterlogged");
    macro_rules! water_tick {
        () => {
            if waterlogged {
                r.schedule_fluid_tick(x, y, z, "minecraft:water");
            }
        };
    }
    macro_rules! sup {
        () => {
            upd(r, sup, s, pos, d, ns)
        };
    }
    match u {
        U::Leaves => {
            water_tick!();
            let dist = optional_leaf_distance(r, ns).unwrap_or(7) + 1;
            if dist != 1 || blocks::get_int(s, "distance") != dist {
                r.schedule_block_tick(x, y, z, s.block());
            }
            s
        }
        U::Snowy => {
            if d == Dir::Up {
                blocks::set_bool(s, "snowy", r.tags().is(ns, T::Snow))
            } else {
                sup!()
            }
        }
        U::Vegetation | U::Carpet | U::SnowLayer => {
            if !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::DoublePlant => {
            let half = s.get("half");
            let lower = half == Some("lower");
            let vertical = matches!(d, Dir::Up | Dir::Down);
            if !vertical || lower != (d == Dir::Up) || (ns.block() == s.block() && ns.get("half") != half) {
                if lower && d == Dir::Down && !can_survive(r, s, x, y, z) {
                    air
                } else {
                    sup!()
                }
            } else {
                air
            }
        }
        U::Vine => {
            if d == Dir::Down {
                sup!()
            } else {
                let n = vine_updated_state(r, s, x, y, z);
                let any = ["up", "north", "east", "south", "west"].iter().any(|p| n.get(p) == Some("true"));
                if any { n } else { air }
            }
        }
        U::Cocoa => {
            if d == facing(s) && !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::HangingMoss => {
            if !can_survive(r, s, x, y, z) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            let below = r.block(x, y - 1, z);
            blocks::set_bool(s, "tip", below.block() != s.block())
        }
        U::CreakingHeart => {
            r.schedule_block_tick(x, y, z, s.block());
            sup!()
        }
        U::ShelfMushroom => {
            if d == facing(s).opposite() && !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::MangroveRoots | U::WaterloggedTransparent | U::SmallDripleaf => {
            water_tick!();
            sup!()
        }
        U::MangrovePropagule => {
            water_tick!();
            if d == Dir::Up && !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::Liquid => {
            if blocks::fluid_is_source(s) || blocks::fluid_is_source(ns) {
                let f = s.fluid();
                if !f.is_empty() {
                    r.schedule_fluid_tick(x, y, z, f.kind);
                }
            }
            // shouldBubbleColumnOccupy: fluid tag bubble_column_can_occupy (= water), source, full.
            if d == Dir::Down
                && s.fluid().kind == "minecraft:water"
                && blocks::fluid_is_source(s)
                && blocks::fluid_is_full(s)
                && (r.tags().is(ns, T::EnablesBubbleColumnDragDown) || r.tags().is(ns, T::EnablesBubbleColumnPushUp))
            {
                r.schedule_block_tick(x, y, z, s.block());
            }
            sup!()
        }
        U::Multiface => {
            water_tick!();
            let any = Dir::ALL.iter().any(|f| s.get(f.name()) == Some("true"));
            if !any {
                air
            } else if s.get(d.name()) == Some("true") && !can_attach_to(ns, d) {
                let n = blocks::set_bool(s, d.name(), false);
                if Dir::ALL.iter().any(|f| n.get(f.name()) == Some("true")) { n } else { air }
            } else {
                s
            }
        }
        U::HangingRoots => {
            if d == Dir::Up && !can_survive(r, s, x, y, z) {
                air
            } else {
                water_tick!();
                sup!()
            }
        }
        U::Seagrass => {
            let res = sup!();
            if !res.is_air() {
                r.schedule_fluid_tick(x, y, z, "minecraft:water");
            }
            res
        }
        U::GrowingHead => {
            let Some((head, body, gdir, fluid_ticks)) = growing(s.block()) else { return sup!() };
            if d == gdir.opposite() {
                if !growing_can_survive(r, s, x, y, z) {
                    r.schedule_block_tick(x, y, z, s.block());
                } else {
                    let (gx, gy, gz) = gdir.step();
                    let n = r.block(x + gx, y + gy, z + gz);
                    if n.block() == head || n.block() == body {
                        return head_to_body(s, body);
                    }
                }
            }
            if d != gdir || (ns.block() != head && ns.block() != body) {
                if fluid_ticks {
                    r.schedule_fluid_tick(x, y, z, "minecraft:water");
                }
                sup!()
            } else {
                head_to_body(s, body)
            }
        }
        U::GrowingBody => {
            let Some((head, body, gdir, fluid_ticks)) = growing(s.block()) else { return sup!() };
            if d == gdir.opposite() && !growing_can_survive(r, s, x, y, z) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            if d == gdir && ns.block() != body && ns.block() != head {
                // GrowingPlantHeadBlock.getStateForPlacement(random): AGE = nextInt(25).
                let age = r.level_random_dyn().next_int_bound(25);
                let mut h = blocks::set_int(head.default_state(), "age", age);
                if head == b.cave_vines {
                    h = blocks::set_bool(h, "berries", blocks::get_bool(s, "berries"));
                }
                h
            } else {
                if fluid_ticks {
                    r.schedule_fluid_tick(x, y, z, "minecraft:water");
                }
                sup!()
            }
        }
        U::MossyCarpet => {
            if !can_survive(r, s, x, y, z) {
                air
            } else {
                let n = mossy_updated_state(r, s, x, y, z, false);
                if mossy_has_faces(n) { n } else { air }
            }
        }
        U::SugarCane | U::Cactus => {
            if !can_survive(r, s, x, y, z) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            sup!()
        }
        U::Falling => {
            r.schedule_block_tick(x, y, z, s.block());
            sup!()
        }
        U::HugeMushroom => {
            if ns.block() == s.block() {
                blocks::set_bool(s, d.name(), false)
            } else {
                sup!()
            }
        }
        U::SeaPickle => {
            if !can_survive(r, s, x, y, z) {
                air
            } else {
                water_tick!();
                sup!()
            }
        }
        U::BigDripleaf => {
            let below = r.block(x, y - 1, z).block();
            let survives = below == b.big_dripleaf || below == b.big_dripleaf_stem || r.tags().block_is(below, T::SupportsBigDripleaf);
            if d == Dir::Down && !survives {
                air
            } else {
                water_tick!();
                if d == Dir::Up && ns.block() == b.big_dripleaf {
                    super::provider::with_properties_of(b.big_dripleaf_stem.default_state(), s)
                } else {
                    sup!()
                }
            }
        }
        U::BigDripleafStem => {
            if matches!(d, Dir::Down | Dir::Up) {
                let below = r.block(x, y - 1, z).block();
                let above = r.block(x, y + 1, z).block();
                let survives = (below == s.block() || r.tags().block_is(below, T::SupportsBigDripleaf)) && (above == s.block() || above == b.big_dripleaf);
                if !survives {
                    r.schedule_block_tick(x, y, z, s.block());
                }
            }
            water_tick!();
            sup!()
        }
        U::SporeBlossom => {
            if d == Dir::Up && !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::BambooStalk => {
            if !can_survive(r, s, x, y, z) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            if d == Dir::Up && ns.block() == b.bamboo && blocks::get_int(ns, "age") > blocks::get_int(s, "age") {
                blocks::set_int(s, "age", (blocks::get_int(s, "age") + 1) % 2)
            } else {
                sup!()
            }
        }
        U::BambooSapling => {
            if !can_survive(r, s, x, y, z) {
                air
            } else if d == Dir::Up && ns.block() == b.bamboo {
                b.bamboo.default_state()
            } else {
                sup!()
            }
        }
        U::BaseCoralPlantType => {
            water_tick!();
            if d == Dir::Down && !blocks::is_face_sturdy(r.block(x, y - 1, z), Dir::Up, Support::Full) {
                air
            } else {
                sup!()
            }
        }
        U::LiveCoralPlant => {
            if d == Dir::Down && !blocks::is_face_sturdy(r.block(x, y - 1, z), Dir::Up, Support::Full) {
                air
            } else {
                coral_die_tick(r, s, x, y, z, waterlogged);
                water_tick!();
                sup!()
            }
        }
        U::BaseCoralWallFan => {
            water_tick!();
            if d.opposite() == facing(s) && !can_survive(r, s, x, y, z) {
                air
            } else {
                s
            }
        }
        U::LiveCoralWallFan => {
            if d.opposite() == facing(s) && !can_survive(r, s, x, y, z) {
                air
            } else {
                water_tick!();
                coral_die_tick(r, s, x, y, z, waterlogged);
                sup!()
            }
        }
        U::CoralBlock => {
            if !near_water(r, x, y, z) {
                let _delay = 60 + r.level_random_dyn().next_int_bound(40);
                r.schedule_block_tick(x, y, z, s.block());
            }
            sup!()
        }
        U::AmethystCluster => {
            water_tick!();
            let f = facing(s);
            let (dx, dy, dz) = f.opposite().step();
            if d == f.opposite() && !blocks::is_face_sturdy(r.block(x + dx, y + dy, z + dz), f, Support::Full) {
                air
            } else {
                sup!()
            }
        }
        U::BaseTorch => {
            if d == Dir::Down && !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::Beehive => sup!(),
        U::Unsupported(class) => {
            super::unimplemented_dyn("updateShape", class);
            s
        }
    }
}

fn head_to_body(head_state: BlockState, body: Block) -> BlockState {
    let mut s = body.default_state();
    if body == blk().cave_vines_plant {
        s = blocks::set_bool(s, "berries", blocks::get_bool(head_state, "berries"));
    }
    s
}

/// `CoralBlock.scanForWater`: a neighbour's fluid is in `FluidTags.WATER`.
fn near_water(r: &WorldGenRegion, x: i32, y: i32, z: i32) -> bool {
    Dir::ALL.iter().any(|d| {
        let (dx, dy, dz) = d.step();
        blocks::fluid_kind(r.block(x + dx, y + dy, z + dz)) == FluidKind::Water
    })
}

/// `BaseCoralPlantTypeBlock.tryScheduleDieTick` (delay `60 + random.nextInt(40)` from the level random).
fn coral_die_tick(r: &mut WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32, waterlogged: bool) {
    if !waterlogged && !near_water(r, x, y, z) {
        let _delay = 60 + r.level_random_dyn().next_int_bound(40);
        r.schedule_block_tick(x, y, z, s.block());
    }
}

const WALL_SIDES: [(Dir, &str); 4] = [(Dir::North, "north"), (Dir::East, "east"), (Dir::South, "south"), (Dir::West, "west")];

/// vanilla `MossyCarpetBlock.hasFaces`.
pub fn mossy_has_faces(s: BlockState) -> bool {
    s.get("bottom") == Some("true") || WALL_SIDES.iter().any(|(_, p)| s.get(p) != Some("none"))
}

/// vanilla `MossyCarpetBlock.getUpdatedState(state, level, pos, createSides)`.
pub fn mossy_updated_state(r: &WorldGenRegion, mut s: BlockState, x: i32, y: i32, z: i32, create_sides: bool) -> BlockState {
    let pale = blk().pale_moss_carpet;
    let mut above: Option<BlockState> = None;
    let mut below: Option<BlockState> = None;
    let create_sides = create_sides | (s.get("bottom") == Some("true"));
    for (d, prop) in WALL_SIDES {
        let (dx, _, dz) = d.step();
        // canSupportAtFace: MultifaceBlock.canAttachTo(level, pos, direction) (never UP here).
        let support = can_attach_to(r.block(x + dx, y, z + dz), d);
        let mut side: &str = if support {
            if create_sides { "low" } else { s.get(prop).unwrap_or("none") }
        } else {
            "none"
        };
        if side == "low" {
            let a = *above.get_or_insert_with(|| r.block(x, y + 1, z));
            if a.block() == pale && a.get(prop) != Some("none") && a.get("bottom") != Some("true") {
                side = "tall";
            }
            if s.get("bottom") != Some("true") {
                let bl = *below.get_or_insert_with(|| r.block(x, y - 1, z));
                if bl.block() == pale && bl.get(prop) == Some("none") {
                    side = "none";
                }
            }
        }
        s = blocks::set(s, prop, side);
    }
    s
}

/// vanilla `MossyCarpetBlock.placeAt(level, pos, random, flags)` (random: the level random).
pub fn mossy_carpet_place_at(r: &mut WorldGenRegion, x: i32, y: i32, z: i32, flags: i32) {
    let pale = blk().pale_moss_carpet;
    let adjusted = mossy_updated_state(r, pale.default_state(), x, y, z, true);
    r.set_block(x, y, z, adjusted, flags);
    // createTopperWithSideChance(level, pos, random::nextBoolean)
    let prev = r.block(x, y + 1, z);
    let is_mossy = prev.block() == pale;
    let topper = if (!is_mossy || prev.get("bottom") != Some("true")) && (is_mossy || blocks::can_be_replaced(prev)) {
        let mut a = mossy_updated_state(r, blocks::set_bool(pale.default_state(), "bottom", false), x, y + 1, z, true);
        for (_, prop) in WALL_SIDES {
            if a.get(prop) != Some("none") && !r.level_random_dyn().next_bool() {
                a = blocks::set(a, prop, "none");
            }
        }
        if mossy_has_faces(a) && a != prev { a } else { BlockState::AIR }
    } else {
        BlockState::AIR
    };
    if !topper.is_air() {
        r.set_block(x, y + 1, z, topper, flags);
        let updated = mossy_updated_state(r, adjusted, x, y, z, true);
        r.set_block(x, y, z, updated, flags);
    }
}

/// vanilla `BitSetDiscreteVoxelShape` (only `fill` / `isFull` are needed here).
pub struct VoxelBits {
    pub xs: i32,
    pub ys: i32,
    pub zs: i32,
    bits: Vec<u64>,
}

impl VoxelBits {
    pub fn new(xs: i32, ys: i32, zs: i32) -> Self {
        let n = (xs.max(0) as usize) * (ys.max(0) as usize) * (zs.max(0) as usize);
        VoxelBits { xs, ys, zs, bits: vec![0; n.div_ceil(64)] }
    }
    #[inline]
    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        ((x * self.ys + y) * self.zs + z) as usize
    }
    pub fn fill(&mut self, x: i32, y: i32, z: i32) {
        let i = self.index(x, y, z);
        self.bits[i >> 6] |= 1 << (i & 63);
    }
    pub fn is_full(&self, x: i32, y: i32, z: i32) -> bool {
        if x < 0 || y < 0 || z < 0 || x >= self.xs || y >= self.ys || z >= self.zs {
            return false;
        }
        let i = self.index(x, y, z);
        self.bits[i >> 6] & (1 << (i & 63)) != 0
    }

    /// vanilla `DiscreteVoxelShape.forAllFaces`: axis cycles NONE (z faces), FORWARD (y faces),
    /// BACKWARD (x faces); `(a, b, c)` loops with c the face axis.
    pub fn for_all_faces(&self, mut f: impl FnMut(Dir, i32, i32, i32)) {
        // (a size, b size, c size, mapping (a,b,c) -> (x,y,z), negative, positive)
        type Map = fn(i32, i32, i32) -> (i32, i32, i32);
        let passes: [(i32, i32, i32, Map, Dir, Dir); 3] = [
            (self.xs, self.ys, self.zs, |a, b, c| (a, b, c), Dir::North, Dir::South),
            (self.zs, self.xs, self.ys, |a, b, c| (b, c, a), Dir::Down, Dir::Up),
            (self.ys, self.zs, self.xs, |a, b, c| (c, a, b), Dir::West, Dir::East),
        ];
        for (asz, bsz, csz, map, neg, pos) in passes {
            for a in 0..asz {
                for b in 0..bsz {
                    let mut last = false;
                    for c in 0..=csz {
                        let full = c != csz && {
                            let (x, y, z) = map(a, b, c);
                            self.is_full(x, y, z)
                        };
                        if !last && full {
                            let (x, y, z) = map(a, b, c);
                            f(neg, x, y, z);
                        }
                        if last && !full {
                            let (x, y, z) = map(a, b, c - 1);
                            f(pos, x, y, z);
                        }
                        last = full;
                    }
                }
            }
        }
    }
}

/// vanilla `StructureTemplate.updateShapeAtEdge(level, updateMode, shape, startX, startY, startZ)`.
pub fn update_shape_at_edge(r: &mut WorldGenRegion, update_mode: i32, shape: &VoxelBits, start: (i32, i32, i32)) {
    let mut faces: Vec<(Dir, i32, i32, i32)> = Vec::new();
    shape.for_all_faces(|d, x, y, z| faces.push((d, x, y, z)));
    let flags = update_mode & -2;
    for (d, x, y, z) in faces {
        let pos = (start.0 + x, start.1 + y, start.2 + z);
        let (dx, dy, dz) = d.step();
        let npos = (pos.0 + dx, pos.1 + dy, pos.2 + dz);
        let state = r.block(pos.0, pos.1, pos.2);
        let nstate = r.block(npos.0, npos.1, npos.2);
        let new_state = update_shape(r, state, pos, d, npos, nstate);
        if state != new_state {
            r.set_block(pos.0, pos.1, pos.2, new_state, flags);
        }
        let new_n = update_shape(r, nstate, npos, d.opposite(), pos, new_state);
        if nstate != new_n {
            r.set_block(npos.0, npos.1, npos.2, new_n, flags);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_of_single_voxel_in_vanilla_order() {
        let mut v = VoxelBits::new(1, 1, 1);
        v.fill(0, 0, 0);
        let mut out = Vec::new();
        v.for_all_faces(|d, x, y, z| out.push((d, x, y, z)));
        let dirs: Vec<Dir> = out.iter().map(|f| f.0).collect();
        assert_eq!(dirs, vec![Dir::North, Dir::South, Dir::Down, Dir::Up, Dir::West, Dir::East]);
    }

    #[test]
    fn faces_of_column_skip_inner_boundaries() {
        let mut v = VoxelBits::new(1, 3, 1);
        for y in 0..3 {
            v.fill(0, y, 0);
        }
        let mut n = 0;
        let mut ys = Vec::new();
        v.for_all_faces(|d, _, y, _| {
            n += 1;
            if matches!(d, Dir::Down | Dir::Up) {
                ys.push((d, y));
            }
        });
        assert_eq!(n, 3 * 4 + 2);
        assert_eq!(ys, vec![(Dir::Down, 0), (Dir::Up, 2)]);
    }
}
