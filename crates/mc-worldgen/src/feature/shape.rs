//! vanilla `BlockState.updateShape` (dispatched over the block's Java class chain, so `super`
//! calls compose like in vanilla) and `StructureTemplate.updateShapeAtEdge` over a
//! `BitSetDiscreteVoxelShape`. Classes whose override is not ported are reported through
//! `unimplemented_once` and leave the state unchanged.

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::block_classes::BLOCK_CLASSES;
use super::blocks::{self, Dir, FluidKind, Support, T, blk};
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
    /// Overrides that only schedule the water tick of a waterlogged state, then `super`.
    WaterTick,
    /// An override that only calls `super` in worldgen (e.g. `canSurvive` is always true).
    Super,
    Brushable,
    BubbleColumn,
    /// `DOWN && !canSurvive -> air` (pressure plates, banners, cakes, candle cakes, flower pots,
    /// standing signs).
    DownSurvive,
    /// `direction == facing.opposite && !canSurvive -> air`, then `super` (wall banners, wall
    /// signs, tripwire hooks).
    BackSurvive,
    /// `WallTorchBlock` / `RedstoneWallTorchBlock`: like `BackSurvive` but returns the state.
    WallTorch,
    Ladder,
    CeilingHangingSign,
    Bell,
    Bed,
    AttachedStem,
    Campfire,
    FenceGate,
    Fire,
    SoulFire,
    FaceAttached,
    Door,
    Frogspawn,
    Lantern,
    /// `FarmlandBlock` / `PathBlock`: schedule a tick when the block above makes it invalid.
    Farmland,
    Path,
    PotentSulfur,
    Comparator,
    Observer,
    Scaffolding,
    TripWire,
    Speleothem,
    RedstoneWire,
    PistonHead,
    Unsupported(&'static str),
}

/// Every class with an `updateShape` override in 26.3 (`net.minecraft.world.level.block`).
const OVERRIDING: &[&str] = &[
    "BasePressurePlateBlock",
    "AbstractBedBlock",
    "AttachedStemBlock",
    "BellBlock",
    "BannerBlock",
    "BarrierBlock",
    "BrushableBlock",
    "BaseRailBlock",
    "CandleCakeBlock",
    "BubbleColumnBlock",
    "ChorusFlowerBlock",
    "CandleBlock",
    "CeilingHangingSignBlock",
    "CampfireBlock",
    "ChestBlock",
    "CopperGolemStatueBlock",
    "ConduitBlock",
    "CakeBlock",
    "CopperChestBlock",
    "ChainBlock",
    "DecoratedPotBlock",
    "EnderChestBlock",
    "ConcretePowderBlock",
    "ChorusPlantBlock",
    "ComparatorBlock",
    "DriedGhastBlock",
    "FenceGateBlock",
    "FireBlock",
    "FaceAttachedHorizontalDirectionalBlock",
    "LadderBlock",
    "DoorBlock",
    "FrogspawnBlock",
    "LanternBlock",
    "FarmlandBlock",
    "FlowerPotBlock",
    "FenceBlock",
    "PathBlock",
    "PotentSulfurBlock",
    "PitcherCropBlock",
    "NoteBlock",
    "LightningRodBlock",
    "RedstoneWireBlock",
    "IronBarsBlock",
    "NetherPortalBlock",
    "SpeleothemBlock",
    "RepeaterBlock",
    "ObserverBlock",
    "SculkSensorBlock",
    "SculkShriekerBlock",
    "SignBlock",
    "WallHangingSignBlock",
    "HeavyCoreBlock",
    "StairBlock",
    "LightBlock",
    "WallSignBlock",
    "SoulFireBlock",
    "TripWireHookBlock",
    "StandingSignBlock",
    "RedstoneWallTorchBlock",
    "SlabBlock",
    "ShelfBlock",
    "ScaffoldingBlock",
    "TripWireBlock",
    "TrapDoorBlock",
    "WallBannerBlock",
    "WallTorchBlock",
    "WallBlock",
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
        "BarrierBlock"
        | "BaseRailBlock"
        | "CandleBlock"
        | "CopperGolemStatueBlock"
        | "ConduitBlock"
        | "ChainBlock"
        | "DecoratedPotBlock"
        | "EnderChestBlock"
        | "DriedGhastBlock"
        | "LightningRodBlock"
        | "SculkSensorBlock"
        | "SculkShriekerBlock"
        | "SignBlock"
        | "HeavyCoreBlock"
        | "LightBlock"
        | "SlabBlock"
        | "ShelfBlock"
        | "TrapDoorBlock" => U::WaterTick,
        // canSurvive is the default (true), so the override never removes the sign
        "WallHangingSignBlock" => U::Super,
        "BrushableBlock" => U::Brushable,
        "BubbleColumnBlock" => U::BubbleColumn,
        "BasePressurePlateBlock" | "BannerBlock" | "CandleCakeBlock" | "CakeBlock" | "FlowerPotBlock" | "StandingSignBlock" => {
            U::DownSurvive
        }
        "WallBannerBlock" | "WallSignBlock" | "TripWireHookBlock" => U::BackSurvive,
        "WallTorchBlock" | "RedstoneWallTorchBlock" => U::WallTorch,
        "LadderBlock" => U::Ladder,
        "CeilingHangingSignBlock" => U::CeilingHangingSign,
        "BellBlock" => U::Bell,
        "AbstractBedBlock" => U::Bed,
        "AttachedStemBlock" => U::AttachedStem,
        "CampfireBlock" => U::Campfire,
        "FenceGateBlock" => U::FenceGate,
        "FireBlock" => U::Fire,
        "SoulFireBlock" => U::SoulFire,
        "FaceAttachedHorizontalDirectionalBlock" => U::FaceAttached,
        "DoorBlock" => U::Door,
        "FrogspawnBlock" => U::Frogspawn,
        "LanternBlock" => U::Lantern,
        "FarmlandBlock" => U::Farmland,
        "PathBlock" => U::Path,
        "PotentSulfurBlock" => U::PotentSulfur,
        "ComparatorBlock" => U::Comparator,
        "ObserverBlock" => U::Observer,
        "ScaffoldingBlock" => U::Scaffolding,
        "TripWireBlock" => U::TripWire,
        "SpeleothemBlock" => U::Speleothem,
        "RedstoneWireBlock" => U::RedstoneWire,
        "PistonHeadBlock" => U::PistonHead,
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
pub fn update_shape(
    r: &mut WorldGenRegion,
    s: BlockState,
    pos: (i32, i32, i32),
    d: Dir,
    npos: (i32, i32, i32),
    ns: BlockState,
) -> BlockState {
    // StairBlock, FenceBlock, IronBarsBlock, WallBlock, ChestBlock live in `structure::shape`
    // (written against the structure level trait); every caller goes through here.
    {
        use crate::structure::geom::{BlockPos, Direction};
        let dir = match d {
            Dir::Down => Direction::Down,
            Dir::Up => Direction::Up,
            Dir::North => Direction::North,
            Dir::South => Direction::South,
            Dir::West => Direction::West,
            Dir::East => Direction::East,
        };
        let mut level = crate::structure::integration::RegionLevel::for_features(r);
        let p = BlockPos::new(pos.0, pos.1, pos.2);
        let np = BlockPos::new(npos.0, npos.1, npos.2);
        if let Some(res) = crate::structure::shape::update_shape(&mut level, s, p, dir, np, ns) {
            return res;
        }
    }
    let chain = &chains()[s.block().0 as usize];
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
                if lower && d == Dir::Down && !can_survive(r, s, x, y, z) { air } else { sup!() }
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
            if d == Dir::Up && !can_survive(r, s, x, y, z) { air } else { sup!() }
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
                let survives = (below == s.block() || r.tags().block_is(below, T::SupportsBigDripleaf))
                    && (above == s.block() || above == b.big_dripleaf);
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
            if d == Dir::Down && !blocks::is_face_sturdy(r.block(x, y - 1, z), Dir::Up, Support::Full) { air } else { sup!() }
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
            if d.opposite() == facing(s) && !can_survive(r, s, x, y, z) { air } else { s }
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
            if d == f.opposite() && !blocks::is_face_sturdy(r.block(x + dx, y + dy, z + dz), f, Support::Full) { air } else { sup!() }
        }
        U::BaseTorch => {
            if d == Dir::Down && !can_survive(r, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::Beehive | U::Super => sup!(),
        U::WaterTick => {
            water_tick!();
            sup!()
        }
        U::Brushable => {
            r.schedule_block_tick(x, y, z, s.block());
            sup!()
        }
        U::BubbleColumn => {
            r.schedule_fluid_tick(x, y, z, "minecraft:water");
            let below = r.block(x, y - 1, z);
            let survives = below.block() == s.block()
                || r.tags().is(below, T::EnablesBubbleColumnPushUp)
                || r.tags().is(below, T::EnablesBubbleColumnDragDown);
            // canOccupy: water source (bubble_column_can_occupy fluid tag = water), full, not this block
            let occupy =
                |n: BlockState| blocks::fluid_kind(n) == FluidKind::Water && blocks::fluid_is_source(n) && blocks::fluid_is_full(n);
            if !survives || d == Dir::Down || (d == Dir::Up && ns.block() != s.block() && occupy(ns)) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            sup!()
        }
        U::DownSurvive => {
            if d == Dir::Down && !survives(r, u, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::BackSurvive => {
            if d == facing(s).opposite() && !survives(r, u, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::WallTorch => {
            if d.opposite() == facing(s) && !survives(r, u, s, x, y, z) {
                air
            } else {
                s
            }
        }
        U::Ladder => {
            if d.opposite() == facing(s) && !survives(r, u, s, x, y, z) {
                air
            } else {
                water_tick!();
                sup!()
            }
        }
        U::CeilingHangingSign => {
            if d == Dir::Up && !blocks::is_face_sturdy(r.block(x, y + 1, z), Dir::Down, Support::Center) {
                air
            } else {
                sup!()
            }
        }
        U::Bell => {
            let attachment = s.get("attachment").unwrap_or("floor");
            let f = facing(s);
            let connected = match attachment {
                "floor" => Dir::Up,
                "ceiling" => Dir::Down,
                _ => f.opposite(),
            }
            .opposite();
            if connected == d && !survives(r, u, s, x, y, z) && attachment != "double_wall" {
                air
            } else if d.axis() == f.axis() && attachment == "double_wall" && !blocks::is_face_sturdy(ns, d, Support::Full) {
                blocks::set(blocks::set(s, "attachment", "single_wall"), "facing", d.opposite().name())
            } else if d.axis() == f.axis()
                && attachment == "single_wall"
                && connected.opposite() == d
                && blocks::is_face_sturdy(ns, f, Support::Full)
            {
                blocks::set(s, "attachment", "double_wall")
            } else {
                sup!()
            }
        }
        U::Bed => {
            let f = facing(s);
            let toward = if s.get("part") == Some("foot") { f } else { f.opposite() };
            if d == toward {
                if ns.block() == s.block() && ns.get("part") != s.get("part") {
                    blocks::set_bool(s, "occupied", blocks::get_bool(ns, "occupied"))
                } else {
                    air
                }
            } else {
                sup!()
            }
        }
        U::AttachedStem => {
            let name = s.block().name();
            let (fruit, stem) = if name == "minecraft:attached_melon_stem" {
                ("minecraft:melon", "minecraft:melon_stem")
            } else {
                ("minecraft:pumpkin", "minecraft:pumpkin_stem")
            };
            if ns.block().name() != fruit && d == facing(s) {
                match Block::from_name(stem) {
                    Some(b) => blocks::set(b.default_state(), "age", "7"),
                    None => sup!(),
                }
            } else {
                sup!()
            }
        }
        U::Campfire => {
            water_tick!();
            if d == Dir::Down { blocks::set_bool(s, "signal_fire", ns.block().name() == "minecraft:hay_block") } else { sup!() }
        }
        U::FenceGate => {
            if facing(s).clockwise().axis() == d.axis() {
                let (ox, oy, oz) = d.opposite().step();
                let in_wall = r.tags().is(ns, T::Walls) || r.tags().is(r.block(x + ox, y + oy, z + oz), T::Walls);
                blocks::set_bool(s, "in_wall", in_wall)
            } else {
                sup!()
            }
        }
        U::Fire => {
            if can_survive(r, s, x, y, z) {
                let st = fire_state(r, x, y, z);
                if st.block() == b.fire { blocks::set(st, "age", s.get("age").unwrap_or("0")) } else { st }
            } else {
                air
            }
        }
        U::SoulFire => {
            if can_survive(r, s, x, y, z) {
                s.block().default_state()
            } else {
                air
            }
        }
        U::FaceAttached => {
            let connected = match s.get("face") {
                Some("ceiling") => Dir::Down,
                Some("floor") => Dir::Up,
                _ => facing(s),
            };
            if connected.opposite() == d && !survives(r, u, s, x, y, z) { air } else { sup!() }
        }
        U::Door => {
            let half = s.get("half");
            let lower = half == Some("lower");
            if d.axis() == 1 && lower == (d == Dir::Up) {
                if chains()[ns.block().0 as usize].contains(&U::Door) && ns.get("half") != half {
                    blocks::set(ns, "half", half.unwrap_or("lower"))
                } else {
                    air
                }
            } else if lower && d == Dir::Down && !survives(r, u, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::Frogspawn => {
            if !survives(r, u, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::Lantern => {
            water_tick!();
            let connected = if blocks::get_bool(s, "hanging") { Dir::Down } else { Dir::Up };
            if connected.opposite() == d && !survives(r, u, s, x, y, z) { air } else { sup!() }
        }
        U::Farmland | U::Path => {
            if d == Dir::Up && !survives(r, u, s, x, y, z) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            sup!()
        }
        U::PotentSulfur => potent_sulfur_state(r, s, x, y, z),
        U::Comparator => {
            if d == Dir::Down && !blocks::is_face_sturdy(ns, Dir::Up, Support::Rigid) {
                air
            } else {
                sup!()
            }
        }
        U::Observer => {
            if facing(s) == d && !blocks::get_bool(s, "powered") && !r.has_scheduled_block_tick(x, y, z, s.block()) {
                r.schedule_block_tick(x, y, z, s.block());
            }
            sup!()
        }
        U::Scaffolding => {
            water_tick!();
            r.schedule_block_tick(x, y, z, s.block());
            s
        }
        U::TripWire => {
            if d.is_horizontal() {
                let connects =
                    if ns.block().name() == "minecraft:tripwire_hook" { facing(ns) == d.opposite() } else { ns.block() == s.block() };
                blocks::set_bool(s, d.name(), connects)
            } else {
                sup!()
            }
        }
        U::Speleothem => speleothem_update(r, s, x, y, z, d, waterlogged),
        U::RedstoneWire => wire_update(r, s, x, y, z, d, ns),
        U::PistonHead => {
            if d.opposite() == facing(s) && !survives(r, u, s, x, y, z) {
                air
            } else {
                sup!()
            }
        }
        U::Unsupported(class) => {
            super::unimplemented_dyn("updateShape", class);
            s
        }
    }
}

/// `canSurvive` of the classes ported with their `updateShape` (vanilla per class).
fn survives(r: &WorldGenRegion, u: U, s: BlockState, x: i32, y: i32, z: i32) -> bool {
    let at = |d: Dir| {
        let (dx, dy, dz) = d.step();
        r.block(x + dx, y + dy, z + dz)
    };
    match u {
        // BasePressurePlateBlock: canSupportRigidBlock(below) || canSupportCenter(below, UP)
        U::DownSurvive => {
            let below = at(Dir::Down);
            if BLOCK_CLASS_WORDS.with_class(s.block(), "BasePressurePlateBlock") {
                blocks::is_face_sturdy(below, Dir::Up, Support::Rigid) || blocks::is_face_sturdy(below, Dir::Up, Support::Center)
            } else if BLOCK_CLASS_WORDS.with_class(s.block(), "FlowerPotBlock") {
                // FlowerPotBlock keeps the default canSurvive
                true
            } else {
                // BannerBlock, CakeBlock, CandleCakeBlock, StandingSignBlock: below.isSolid()
                blocks::is_solid(below)
            }
        }
        U::BackSurvive => {
            let f = facing(s);
            let back = at(f.opposite());
            if BLOCK_CLASS_WORDS.with_class(s.block(), "TripWireHookBlock") {
                f.is_horizontal() && blocks::is_face_sturdy(back, f, Support::Full)
            } else {
                // WallBannerBlock, WallSignBlock: relative(facing.opposite).isSolid()
                blocks::is_solid(back)
            }
        }
        // WallTorchBlock.canSurvive(level, pos, facing) (also used by redstone wall torches)
        U::WallTorch | U::Ladder => {
            let f = facing(s);
            blocks::is_face_sturdy(at(f.opposite()), f, Support::Full)
        }
        U::Bell => {
            let connected = match s.get("attachment") {
                Some("floor") => Dir::Up,
                Some("ceiling") => Dir::Down,
                _ => facing(s).opposite(),
            }
            .opposite();
            if connected == Dir::Up {
                blocks::is_face_sturdy(at(Dir::Up), Dir::Down, Support::Center)
            } else {
                blocks::is_face_sturdy(at(connected), connected.opposite(), Support::Full)
            }
        }
        U::FaceAttached => {
            // GrindstoneBlock overrides canSurvive with `true`
            if BLOCK_CLASS_WORDS.with_class(s.block(), "GrindstoneBlock") {
                return true;
            }
            let connected = match s.get("face") {
                Some("ceiling") => Dir::Down,
                Some("floor") => Dir::Up,
                _ => facing(s),
            };
            let d = connected.opposite();
            blocks::is_face_sturdy(at(d), d.opposite(), Support::Full)
        }
        // PistonHeadBlock.canSurvive: the fitting extended base behind it, or a moving piston
        U::PistonHead => {
            let f = facing(s);
            let base = at(f.opposite());
            let fitting = base.block().name()
                == if s.get("type") == Some("sticky") { "minecraft:sticky_piston" } else { "minecraft:piston" }
                && base.get("extended") == Some("true")
                && base.get("facing") == s.get("facing");
            fitting || (base.block().name() == "minecraft:moving_piston" && base.get("facing") == s.get("facing"))
        }
        U::Door => {
            let below = at(Dir::Down);
            if s.get("half") == Some("lower") { blocks::is_face_sturdy(below, Dir::Up, Support::Full) } else { below.block() == s.block() }
        }
        U::Frogspawn => {
            let below = at(Dir::Down);
            // mayPlaceOn(pos.below()): fluid there supports frogspawn (water) or the block does,
            // and the fluid above it (this position) is empty
            let here = r.block(x, y, z);
            (blocks::fluid_kind(below) == FluidKind::Water || r.tags().is(below, T::SupportsFrogspawn)) && here.fluid().is_empty()
        }
        U::Lantern => {
            let d = if blocks::get_bool(s, "hanging") { Dir::Up } else { Dir::Down };
            blocks::is_face_sturdy(at(d), d.opposite(), Support::Center)
        }
        U::Farmland => {
            let above = at(Dir::Up);
            !blocks::is_solid(above) || r.tags().is(above, T::MaintainsFarmland)
        }
        U::Path => {
            let above = at(Dir::Up);
            !blocks::is_solid(above) || chains()[above.block().0 as usize].contains(&U::FenceGate)
        }
        _ => true,
    }
}

/// Lookup of raw class names in a block's chain (for classes sharing one `U`).
struct ClassWords;
static BLOCK_CLASS_WORDS: ClassWords = ClassWords;

impl ClassWords {
    fn with_class(&self, b: Block, class: &str) -> bool {
        static M: OnceLock<Vec<&'static str>> = OnceLock::new();
        let v = M.get_or_init(|| {
            let mut v = vec![""; Block::COUNT];
            for (name, chain) in BLOCK_CLASSES {
                if let Some(bl) = Block::from_name(&format!("minecraft:{name}")) {
                    v[bl.0 as usize] = chain;
                }
            }
            v
        });
        v.get(b.0 as usize).is_some_and(|c| c.split(' ').any(|w| w == class))
    }
}

/// vanilla `BaseFireBlock.getState(level, pos)` (soul fire on soul fire bases, otherwise
/// `FireBlock.getStateForPlacement`).
fn fire_state(r: &WorldGenRegion, x: i32, y: i32, z: i32) -> BlockState {
    let b = blk();
    let below = r.block(x, y - 1, z);
    if r.tags().is(below, T::SoulFireBaseBlocks) {
        return Block::from_name("minecraft:soul_fire").map(|f| f.default_state()).unwrap_or(BlockState::AIR);
    }
    let burns = |n: BlockState| super::fire::ignite_odds(n) > 0;
    let mut st = b.fire.default_state();
    if burns(below) || blocks::is_face_sturdy(below, Dir::Up, Support::Full) {
        return st;
    }
    for d in [Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East] {
        let (dx, dy, dz) = d.step();
        st = blocks::set_bool(st, d.name(), burns(r.block(x + dx, y + dy, z + dz)));
    }
    st
}

/// vanilla `PotentSulfurBlock.validBlockState` (the periodic-geyser branch also promotes the
/// block entity and resets its countdown, like vanilla's `getBlockEntity` on the region).
fn potent_sulfur_state(r: &mut WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32) -> BlockState {
    let above = r.block(x, y + 1, z);
    if !(blocks::fluid_kind(above) == FluidKind::Water && blocks::fluid_is_source(above)) {
        return blocks::set(s, "potent_sulfur_state", "dry");
    }
    let below = r.block(x, y - 1, z);
    let source_if_fluid = below.fluid().is_empty() || blocks::fluid_is_source(below);
    if r.tags().is(below, T::CausesContinuousGeyserEruptions) && source_if_fluid {
        return blocks::set(s, "potent_sulfur_state", "continuous");
    }
    if r.tags().is(below, T::CausesPeriodicGeyserEruptions) && source_if_fluid {
        let cur = s.get("potent_sulfur_state");
        if !matches!(cur, Some("erupting") | Some("dormant"))
            && let Some(be) = r.block_entity_mut(x, y, z)
        {
            be.extra.retain(|(k, _)| k != "countdown");
            be.extra.push(("countdown".into(), "-1".into()));
        }
        if cur == Some("erupting") {
            return s;
        }
        return blocks::set(s, "potent_sulfur_state", "dormant");
    }
    blocks::set(s, "potent_sulfur_state", "wet")
}

// ---------------------------------------------------------------- RedstoneWireBlock (shape only)

const WIRE_SIDES: [Dir; 4] = Dir::HORIZONTAL;

/// vanilla `BlockBehaviour.isSignalSource` (classes returning true).
fn is_signal_source(b: Block) -> bool {
    [
        "BasePressurePlateBlock",
        "DaylightDetectorBlock",
        "DetectorRailBlock",
        "ButtonBlock",
        "DiodeBlock",
        "LightningRodBlock",
        "LecternBlock",
        "LeverBlock",
        "TargetBlock",
        "RedstoneTorchBlock",
        "TripWireHookBlock",
        "PoweredBlock",
        "ObserverBlock",
        "SculkSensorBlock",
        "TrappedChestBlock",
    ]
    .iter()
    .any(|c| BLOCK_CLASS_WORDS.with_class(b, c))
}

/// vanilla `BlockState.shouldRedstoneWireConnectTo(level, pos, direction)`.
fn wire_connects_to(n: BlockState, d: Option<Dir>) -> bool {
    let b = n.block();
    if BLOCK_CLASS_WORDS.with_class(b, "RedstoneWireBlock") {
        true
    } else if BLOCK_CLASS_WORDS.with_class(b, "ObserverBlock") {
        d == Some(facing(n))
    } else if BLOCK_CLASS_WORDS.with_class(b, "RepeaterBlock") {
        d.is_some_and(|d| facing(n) == d || facing(n).opposite() == d)
    } else {
        is_signal_source(b) && d.is_some()
    }
}

fn conductor(s: BlockState) -> bool {
    s.physical().redstone_conductor
}

/// vanilla `RedstoneWireBlock.canSurviveOn`.
fn wire_can_survive_on(n: BlockState) -> bool {
    blocks::is_face_sturdy(n, Dir::Up, Support::Full) || n.block().name() == "minecraft:hopper"
}

/// vanilla `RedstoneWireBlock.getConnectingSide(level, pos, direction, canConnectUp)`.
fn wire_side(r: &WorldGenRegion, x: i32, y: i32, z: i32, d: Dir, can_up: bool) -> &'static str {
    let (dx, _, dz) = d.step();
    let (rx, rz) = (x + dx, z + dz);
    let rel = r.block(rx, y, rz);
    if can_up {
        let placeable = BLOCK_CLASS_WORDS.with_class(rel.block(), "TrapDoorBlock") || wire_can_survive_on(rel);
        if placeable && wire_connects_to(r.block(rx, y + 1, rz), None) {
            return if blocks::is_face_sturdy(rel, d.opposite(), Support::Full) { "up" } else { "side" };
        }
    }
    if wire_connects_to(rel, Some(d)) || (!conductor(rel) && wire_connects_to(r.block(rx, y - 1, rz), None)) { "side" } else { "none" }
}

fn wire_connected(s: BlockState, d: Dir) -> bool {
    s.get(d.name()).is_some_and(|v| v != "none")
}

/// vanilla `RedstoneWireBlock.getConnectionState`.
fn wire_connection_state(r: &WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32) -> BlockState {
    let dot = |s: BlockState| !WIRE_SIDES.iter().any(|&d| wire_connected(s, d));
    let was_dot = dot(s);
    // getMissingConnections(defaultBlockState().setValue(POWER, power))
    let mut st = blocks::set(s.block().default_state(), "power", s.get("power").unwrap_or("0"));
    let can_up = !conductor(r.block(x, y + 1, z));
    for d in WIRE_SIDES {
        if !wire_connected(st, d) {
            st = blocks::set(st, d.name(), wire_side(r, x, y, z, d, can_up));
        }
    }
    if was_dot && dot(st) {
        return st;
    }
    let (n, so, e, w) =
        (wire_connected(st, Dir::North), wire_connected(st, Dir::South), wire_connected(st, Dir::East), wire_connected(st, Dir::West));
    let ns_empty = !n && !so;
    let ew_empty = !e && !w;
    if !w && ns_empty {
        st = blocks::set(st, "west", "side");
    }
    if !e && ns_empty {
        st = blocks::set(st, "east", "side");
    }
    if !n && ew_empty {
        st = blocks::set(st, "north", "side");
    }
    if !so && ew_empty {
        st = blocks::set(st, "south", "side");
    }
    st
}

/// vanilla `RedstoneWireBlock.updateShape`.
fn wire_update(r: &mut WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32, d: Dir, ns: BlockState) -> BlockState {
    match d {
        Dir::Down => {
            if wire_can_survive_on(ns) {
                s
            } else {
                BlockState::AIR
            }
        }
        Dir::Up => wire_connection_state(r, s, x, y, z),
        _ => {
            let can_up = !conductor(r.block(x, y + 1, z));
            let side = wire_side(r, x, y, z, d, can_up);
            let cross = WIRE_SIDES.iter().all(|&h| wire_connected(s, h));
            if (side != "none") == wire_connected(s, d) && !cross {
                blocks::set(s, d.name(), side)
            } else {
                let mut cs = blocks::set(s.block().default_state(), "power", s.get("power").unwrap_or("0"));
                for h in WIRE_SIDES {
                    cs = blocks::set(cs, h.name(), "side");
                }
                cs = blocks::set(cs, d.name(), side);
                wire_connection_state(r, cs, x, y, z)
            }
        }
    }
}

fn speleothem_with_dir(r: &WorldGenRegion, n: BlockState, tip: Dir) -> bool {
    r.tags().is(n, T::Speleothems) && n.get("vertical_direction") == Some(tip.name())
}

/// vanilla `SpeleothemBlock.updateShape` (pointed dripstone, sulfur spikes).
fn speleothem_update(r: &mut WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32, d: Dir, waterlogged: bool) -> BlockState {
    if waterlogged {
        r.schedule_fluid_tick(x, y, z, "minecraft:water");
    }
    if d != Dir::Up && d != Dir::Down {
        return s;
    }
    let tip = if s.get("vertical_direction") == Some("down") { Dir::Down } else { Dir::Up };
    if tip == Dir::Down && r.has_scheduled_block_tick(x, y, z, s.block()) {
        return s;
    }
    let at = |r: &WorldGenRegion, d: Dir| {
        let (dx, dy, dz) = d.step();
        r.block(x + dx, y + dy, z + dz)
    };
    // isValidSpeleothemPlacement(level, pos, tip)
    let behind = at(r, tip.opposite());
    let valid = blocks::is_face_sturdy(behind, tip, Support::Full) || (speleothem_with_dir(r, behind, tip) && behind.block() == s.block());
    if d == tip.opposite() && !valid {
        // tick delays 2 (stalactite) / 1 (stalagmite): not stored
        r.schedule_block_tick(x, y, z, s.block());
        return s;
    }
    let merge = s.get("thickness") == Some("tip_merge");
    // calculateSpeleothemThickness
    let base = tip.opposite();
    let front = at(r, tip);
    let thickness = if speleothem_with_dir(r, front, base) && front.block() == s.block() {
        if merge || front.get("thickness") == Some("tip_merge") { "tip_merge" } else { "tip" }
    } else if !speleothem_with_dir(r, front, tip) {
        "tip"
    } else {
        match front.get("thickness") {
            Some("tip") | Some("tip_merge") => "frustum",
            _ => {
                if !speleothem_with_dir(r, at(r, base), tip) {
                    "base"
                } else {
                    "middle"
                }
            }
        }
    };
    blocks::set(s, "thickness", thickness)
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
        let mut side: &str = if support { if create_sides { "low" } else { s.get(prop).unwrap_or("none") } } else { "none" };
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
