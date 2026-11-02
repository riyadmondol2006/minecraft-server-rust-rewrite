//! vanilla `VegetationBlock` and its subclasses — flowers, grass, bushes, dry vegetation,
//! saplings, mangrove propagules, crops (wheat, carrots, potatoes, beetroots, torchflowers),
//! stems, nether wart, sweet berry bushes, mushrooms, nether roots / sprouts / fungi, azalea,
//! flower beds, leaf litter, cactus flowers, lily pads, seagrass and sea pickles: survival
//! (`mayPlaceOn` / `canSurvive`, `updateShape` → air), placement, growth random ticks and
//! bone meal (`BonemealableBlock`). The `DoublePlantBlock` family lives in `double_plant.rs` and
//! uses [`may_place_on`] for its ground.
//!
//! Not implemented (logged once when reached; the block stays as it is): growing trees,
//! azaleas, huge mushrooms and huge fungi (configured-feature placement on a live level is not
//! exposed by mc-worldgen), eyeblossoms opening/closing (the `minecraft:gameplay/eyeblossom_open`
//! environment attribute / timelines do not exist in mcrs), sweet berry bush damage and wither
//! rose effects on entities (agent A's damage / effect API).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use std::sync::OnceLock;

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::bonemeal::Source;
use super::super::tags::{TagKey, keys};
use super::super::{
    BlockBehaviour, BlockHit, EntityRef, HORIZONTAL, InteractionResult, PlaceContext, PosExt, flags, ids as B, props, registry, shapes,
};
use crate::fluid::FluidKind;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// The vanilla vegetation class of a block (its most specific class that matters here).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    NotVegetation,
    /// `VegetationBlock`, `FlowerBlock`, ... without overrides (`#supports_vegetation`)
    Plain,
    TallGrass,
    Bush,
    FireflyBush,
    Dry,
    ShortDryGrass,
    TallDryGrass,
    WitherRose,
    Eyeblossom,
    Mushroom,
    Sapling,
    Propagule,
    Crop,
    Beetroot,
    Torchflower,
    Stem,
    AttachedStem,
    NetherWart,
    SweetBerry,
    NetherRoots,
    NetherSprouts,
    NetherFungus,
    Azalea,
    FlowerBed,
    LeafLitter,
    CactusFlower,
    LilyPad,
    Seagrass,
    SeaPickle,
    DoublePlant,
    TallSeagrass,
    SmallDripleaf,
    PitcherCrop,
}

const CLASS_KINDS: &[(&str, Kind)] = &[
    ("TallSeagrassBlock", Kind::TallSeagrass),
    ("SmallDripleafBlock", Kind::SmallDripleaf),
    ("PitcherCropBlock", Kind::PitcherCrop),
    ("DoublePlantBlock", Kind::DoublePlant),
    ("MangrovePropaguleBlock", Kind::Propagule),
    ("SaplingBlock", Kind::Sapling),
    ("BeetrootBlock", Kind::Beetroot),
    ("TorchflowerCropBlock", Kind::Torchflower),
    ("CropBlock", Kind::Crop),
    ("AttachedStemBlock", Kind::AttachedStem),
    ("StemBlock", Kind::Stem),
    ("NetherWartBlock", Kind::NetherWart),
    ("SweetBerryBushBlock", Kind::SweetBerry),
    ("MushroomBlock", Kind::Mushroom),
    ("NetherRootsBlock", Kind::NetherRoots),
    ("NetherSproutsBlock", Kind::NetherSprouts),
    ("NetherFungusBlock", Kind::NetherFungus),
    ("AzaleaBlock", Kind::Azalea),
    ("FlowerBedBlock", Kind::FlowerBed),
    ("LeafLitterBlock", Kind::LeafLitter),
    ("CactusFlowerBlock", Kind::CactusFlower),
    ("LilyPadBlock", Kind::LilyPad),
    ("SeagrassBlock", Kind::Seagrass),
    ("SeaPickleBlock", Kind::SeaPickle),
    ("TallGrassBlock", Kind::TallGrass),
    ("FireflyBushBlock", Kind::FireflyBush),
    ("BushBlock", Kind::Bush),
    ("ShortDryGrassBlock", Kind::ShortDryGrass),
    ("TallDryGrassBlock", Kind::TallDryGrass),
    ("DryVegetationBlock", Kind::Dry),
    ("WitherRoseBlock", Kind::WitherRose),
    ("EyeblossomBlock", Kind::Eyeblossom),
    ("VegetationBlock", Kind::Plain),
];

/// The [`Kind`] of a block (from its vanilla class chain, most specific first).
pub fn kind(b: Block) -> Kind {
    static T: OnceLock<Vec<Kind>> = OnceLock::new();
    let t = T.get_or_init(|| {
        let names = super::super::classes::CLASS_NAMES;
        super::super::classes::BLOCK_CLASSES
            .iter()
            .map(|chain| {
                chain
                    .iter()
                    .find_map(|&c| CLASS_KINDS.iter().find(|(n, _)| *n == names[c as usize]).map(|(_, k)| *k))
                    .unwrap_or(Kind::NotVegetation)
            })
            .collect()
    });
    t.get(b.0 as usize).copied().unwrap_or(Kind::NotVegetation)
}

fn once(what: &'static str) {
    static SEEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&what) {
        s.push(what);
        tracing::warn!("unimplemented: {what}");
    }
}

/// vanilla `level.getRawBrightness(pos, 0)`
fn raw_light(ctx: &Ctx, pos: BlockPos) -> i32 {
    ctx.raw_brightness(pos, 0)
}

/// vanilla `Mth.nextInt(random, min, max)`
pub fn next_int_between(ctx: &mut Ctx, min: i32, max: i32) -> i32 {
    if min >= max { min } else { ctx.level.random.next_int_bound(max - min + 1) + min }
}

fn is_pumpkin(b: Block) -> bool {
    b == B::PUMPKIN_STEM || b == B::ATTACHED_PUMPKIN_STEM
}

/// `StemBlock.stemSupportBlocks` / `AttachedStemBlock.supportBlocks`
fn stem_support(b: Block) -> &'static TagKey {
    if is_pumpkin(b) { &keys::SUPPORTS_PUMPKIN_STEM } else { &keys::SUPPORTS_MELON_STEM }
}

/// (fruit, attached stem, stem) of a pumpkin / melon stem block
fn stem_parts(b: Block) -> (Block, Block, Block) {
    if is_pumpkin(b) { (B::PUMPKIN, B::ATTACHED_PUMPKIN_STEM, B::PUMPKIN_STEM) } else { (B::MELON, B::ATTACHED_MELON_STEM, B::MELON_STEM) }
}

/// Fluid tag membership (`minecraft:fluid` tags of the loaded data pack).
pub fn fluid_tag(kind: FluidKind, tag: &str) -> bool {
    crate::item::resources::get().tag_ids("minecraft:fluid", tag).is_some_and(|ids| ids.contains(&(kind as u32)))
}

/// vanilla `mayPlaceOn(ground, level, groundPos)` of the plant's class.
pub fn may_place_on(ctx: &Ctx, plant: Block, ground: BlockState, gpos: BlockPos) -> bool {
    match kind(plant) {
        Kind::NotVegetation => true,
        Kind::Mushroom => ground.physical().solid_render,
        Kind::Crop | Kind::Beetroot | Kind::Torchflower | Kind::PitcherCrop => keys::SUPPORTS_CROPS.state(ground),
        Kind::Stem | Kind::AttachedStem => stem_support(plant).state(ground),
        Kind::NetherWart => keys::SUPPORTS_NETHER_WART.state(ground),
        Kind::NetherRoots => {
            if plant == B::WARPED_ROOTS {
                keys::SUPPORTS_WARPED_ROOTS.state(ground)
            } else {
                keys::SUPPORTS_CRIMSON_ROOTS.state(ground)
            }
        }
        Kind::NetherSprouts => keys::SUPPORTS_NETHER_SPROUTS.state(ground),
        Kind::NetherFungus => {
            if plant == B::WARPED_FUNGUS {
                keys::SUPPORTS_WARPED_FUNGUS.state(ground)
            } else {
                keys::SUPPORTS_CRIMSON_FUNGUS.state(ground)
            }
        }
        Kind::Azalea => keys::SUPPORTS_AZALEA.state(ground),
        Kind::Dry | Kind::ShortDryGrass | Kind::TallDryGrass => keys::SUPPORTS_DRY_VEGETATION.state(ground),
        Kind::WitherRose => keys::SUPPORTS_WITHER_ROSE.state(ground),
        Kind::Propagule => keys::SUPPORTS_MANGROVE_PROPAGULE.state(ground),
        Kind::LilyPad => {
            let here = ctx.fluid_state(gpos);
            let above = ctx.fluid_state(gpos.above());
            (fluid_tag(here.kind, "minecraft:supports_lily_pad") || keys::SUPPORTS_LILY_PAD.state(ground)) && above.kind == FluidKind::Empty
        }
        Kind::Seagrass | Kind::TallSeagrass => {
            shapes::is_face_sturdy(ground, gpos, Direction::Up) && !keys::CANNOT_SUPPORT_SEAGRASS.state(ground)
        }
        Kind::SeaPickle => {
            !shapes::face_shape_is_empty(&shapes::local_collision_shape(ground, gpos), Direction::Up)
                || shapes::is_face_sturdy(ground, gpos, Direction::Up)
        }
        Kind::CactusFlower => {
            // vanilla reads the block at `pos` again (the ground)
            let g = ctx.block_state(gpos);
            keys::SUPPORT_OVERRIDE_CACTUS_FLOWER.state(g) || shapes::is_face_sturdy_center(g, gpos, Direction::Up)
        }
        Kind::SmallDripleaf => {
            keys::SUPPORTS_SMALL_DRIPLEAF.state(ground)
                || (ctx.fluid_state(gpos.above()).is_source_of(FluidKind::Water) && keys::SUPPORTS_VEGETATION.state(ground))
        }
        _ => keys::SUPPORTS_VEGETATION.state(ground),
    }
}

/// vanilla `canSurvive` of the vegetation classes bound to [`VEGETATION`].
pub fn can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let b = state.block();
    let below = pos.below();
    match kind(b) {
        // CropBlock.canSurvive: hasSufficientLight && super
        Kind::Crop | Kind::Beetroot | Kind::Torchflower => raw_light(ctx, pos) >= 8 && may_place_on(ctx, b, ctx.block_state(below), below),
        Kind::Mushroom => {
            let g = ctx.block_state(below);
            keys::OVERRIDES_MUSHROOM_LIGHT_REQUIREMENT.state(g) || (raw_light(ctx, pos) < 13 && may_place_on(ctx, b, g, below))
        }
        Kind::Propagule if props::HANGING.bool(state) => keys::SUPPORTS_HANGING_MANGROVE_PROPAGULE.state(ctx.block_state(pos.above())),
        Kind::LeafLitter => shapes::is_face_sturdy(ctx.block_state(below), below, Direction::Up),
        _ => may_place_on(ctx, b, ctx.block_state(below), below),
    }
}

/// vanilla `BonemealableBlock.getSpreadableNeighbourPos` over `dirs`.
fn spreadable_neighbour(ctx: &Ctx, pos: BlockPos, place: BlockState, dirs: &[Direction]) -> Option<BlockPos> {
    dirs.iter().map(|d| pos.relative(*d)).find(|&n| ctx.block_state(n).is_air() && can_survive(ctx, place, n))
}

/// vanilla `Util.shuffle` of `Direction.Plane.HORIZONTAL` (`shuffledCopy`).
pub fn shuffle_horizontal(r: &mut mc_worldgen::random::LegacyRandom) -> [Direction; 4] {
    let mut d = HORIZONTAL;
    for i in (2..=4).rev() {
        let j = r.next_int_bound(i as i32) as usize;
        d.swap(i - 1, j);
    }
    d
}

fn shuffled_horizontal(ctx: &mut Ctx) -> [Direction; 4] {
    shuffle_horizontal(&mut ctx.level.random)
}

/// vanilla `BonemealableBlock.findSpreadableNeighbourPos` + `setBlockAndUpdate(pos, place)`.
fn spread_to_neighbour(ctx: &mut Ctx, pos: BlockPos, place: BlockState) {
    let dirs = shuffled_horizontal(ctx);
    if let Some(n) = spreadable_neighbour(ctx, pos, place, &dirs) {
        ctx.set_block_and_update(n, place);
    }
}

// ---- crops ----------------------------------------------------------------------------------

/// `CropBlock.getMaxAge` (beetroots 3, torchflower crops 2 — age 2 is the torchflower block)
fn crop_max_age(k: Kind) -> i32 {
    match k {
        Kind::Beetroot => 3,
        Kind::Torchflower => 2,
        _ => 7,
    }
}

/// `CropBlock.getStateForAge`
fn crop_state_for_age(b: Block, k: Kind, age: i32) -> BlockState {
    if k == Kind::Torchflower && age == 2 {
        return B::TORCHFLOWER.default_state();
    }
    props::AGE.with_int(b.default_state(), age)
}

/// vanilla `CropBlock.getGrowthSpeed` (float arithmetic as in vanilla)
pub fn growth_speed(ctx: &Ctx, b: Block, pos: BlockPos) -> f32 {
    let mut speed = 1.0f32;
    let below = pos.below();
    for xx in -1..=1 {
        for zz in -1..=1 {
            let mut block_speed = 0.0f32;
            let s = ctx.block_state(below.offset(xx, 0, zz));
            if keys::GROWS_CROPS.state(s) {
                block_speed = 1.0;
                if props::MOISTURE.get_int(s).unwrap_or(0) > 0 {
                    block_speed = 3.0;
                }
            }
            if xx != 0 || zz != 0 {
                block_speed /= 4.0;
            }
            speed += block_speed;
        }
    }
    let (north, south, west, east) = (pos.north(), pos.south(), pos.west(), pos.east());
    let is = |p: BlockPos| ctx.block_state(p).block() == b;
    let horizontal = is(west) || is(east);
    let vertical = is(north) || is(south);
    if horizontal && vertical {
        speed /= 2.0;
    } else {
        let diagonal = is(west.north()) || is(east.north()) || is(east.south()) || is(west.south());
        if diagonal {
            speed /= 2.0;
        }
    }
    speed
}

/// `random.nextInt((int)(25.0f / growthSpeed) + 1) == 0`
fn growth_roll(ctx: &mut Ctx, speed: f32) -> bool {
    // Java (int) of a float: truncation, saturating, NaN → 0 (Rust `as` is the same)
    let bound = ((25.0f32 / speed) as i32).wrapping_add(1);
    bound > 0 && ctx.level.random.next_int_bound(bound) == 0
}

fn crop_random_tick(ctx: &mut Ctx, state: BlockState, pos: BlockPos, k: Kind) {
    // BeetrootBlock / TorchflowerCropBlock: `if (random.nextInt(3) != 0) super.randomTick`
    if matches!(k, Kind::Beetroot | Kind::Torchflower) && ctx.level.random.next_int_bound(3) == 0 {
        return;
    }
    let b = state.block();
    let age = props::AGE.int(state);
    if raw_light(ctx, pos) >= 9 && age < crop_max_age(k) {
        let speed = growth_speed(ctx, b, pos);
        if growth_roll(ctx, speed) {
            ctx.set_block(pos, crop_state_for_age(b, k, age + 1), flags::UPDATE_CLIENTS);
        }
    }
}

/// vanilla `CropBlock.growCrops` (bone meal)
fn grow_crops(ctx: &mut Ctx, state: BlockState, pos: BlockPos, k: Kind) {
    let increase = match k {
        Kind::Beetroot => next_int_between(ctx, 2, 5) / 3,
        Kind::Torchflower => 1,
        _ => next_int_between(ctx, 2, 5),
    };
    let age = crop_max_age(k).min(props::AGE.int(state) + increase);
    ctx.set_block(pos, crop_state_for_age(state.block(), k, age), flags::UPDATE_CLIENTS);
}

// ---- stems ----------------------------------------------------------------------------------

fn stem_random_tick(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if raw_light(ctx, pos) < 9 {
        return;
    }
    let b = state.block();
    let speed = growth_speed(ctx, b, pos);
    if !growth_roll(ctx, speed) {
        return;
    }
    let age = props::AGE.int(state);
    if age < 7 {
        ctx.set_block(pos, props::AGE.with_int(state, age + 1), flags::UPDATE_CLIENTS);
        return;
    }
    // Direction.Plane.HORIZONTAL.getRandomDirection(random)
    let dir = HORIZONTAL[ctx.level.random.next_int_bound(4) as usize];
    let rel = pos.relative(dir);
    let below = ctx.block_state(rel.below());
    let fruit_support = if is_pumpkin(b) { &keys::SUPPORTS_PUMPKIN_STEM_FRUIT } else { &keys::SUPPORTS_MELON_STEM_FRUIT };
    if ctx.block_state(rel).is_air() && fruit_support.state(below) {
        let (fruit, attached, _) = stem_parts(b);
        ctx.set_block_and_update(rel, fruit.default_state());
        ctx.set_block_and_update(pos, props::FACING.with_dir(attached.default_state(), dir));
    }
}

// ---- saplings ----------------------------------------------------------------------------

/// vanilla `SaplingBlock.advanceTree`
fn advance_tree(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if props::STAGE.int(state) == 0 {
        // state.cycle(STAGE)
        ctx.set_block(pos, props::STAGE.with_int(state, 1), flags::UPDATE_NONE);
    } else if let Some(g) = crate::block::tree::grower_of(state.block()) {
        crate::block::tree::grow_tree(ctx, g, pos, state);
    }
}

/// vanilla `TreeGrower.canGrow`: dark oak and pale oak saplings only grow as 2×2.
fn tree_can_grow(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let b = state.block();
    if b != B::DARK_OAK_SAPLING && b != B::PALE_OAK_SAPLING {
        return true;
    }
    // findTwoByTwoSaplingPos
    for dx in [0, -1] {
        for dz in [0, -1] {
            let all = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().all(|(x, z)| ctx.block_state(pos.offset(dx + x, 0, dz + z)).block() == b);
            if all {
                return true;
            }
        }
    }
    false
}

// ---- mushrooms ------------------------------------------------------------------------------

fn mushroom_random_tick(ctx: &mut Ctx, state: BlockState, mut pos: BlockPos) {
    if ctx.level.random.next_int_bound(25) != 0 {
        return;
    }
    // canSpread: at most 4 of this block in [pos - (4,1,4), pos + (4,1,4)]
    let b = state.block();
    let mut count = 0;
    'scan: for x in -4..=4 {
        for y in -1..=1 {
            for z in -4..=4 {
                if ctx.block_state(pos.offset(x, y, z)).block() == b {
                    count += 1;
                    if count > 4 {
                        break 'scan;
                    }
                }
            }
        }
    }
    if count > 4 {
        return;
    }
    let mut offset = mushroom_offset(ctx, pos);
    for _ in 0..4 {
        if ctx.block_state(offset).is_air() && can_survive(ctx, state, offset) {
            pos = offset;
        }
        offset = mushroom_offset(ctx, pos);
    }
    if ctx.block_state(offset).is_air() && can_survive(ctx, state, offset) {
        ctx.set_block(offset, state, flags::UPDATE_CLIENTS);
    }
}

/// `pos.offset(random.nextInt(3) - 1, random.nextInt(2) - random.nextInt(2), random.nextInt(3) - 1)`
fn mushroom_offset(ctx: &mut Ctx, pos: BlockPos) -> BlockPos {
    let r = &mut ctx.level.random;
    let x = r.next_int_bound(3) - 1;
    let y = r.next_int_bound(2) - r.next_int_bound(2);
    let z = r.next_int_bound(3) - 1;
    pos.offset(x, y, z)
}

// ---- sea pickles ----------------------------------------------------------------------------

fn sea_pickle_bonemeal(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let mut z_span = 1;
    let x_start = pos.x - 2;
    let mut z_offset = 0;
    for (count, x) in (0..5).enumerate() {
        for z in 0..z_span {
            let end_y = 2 + pos.y - 1;
            for start_y in (end_y - 2)..end_y {
                let p = BlockPos::new(x_start + x, start_y, pos.z - z_offset + z);
                if p != pos && ctx.level.random.next_int_bound(6) == 0 && ctx.block_state(p).block() == B::WATER {
                    let below = ctx.block_state(p.below());
                    if keys::CORAL_BLOCKS.state(below) {
                        let n = ctx.level.random.next_int_bound(4) + 1;
                        ctx.set_block_and_update(p, props::PICKLES.with_int(B::SEA_PICKLE.default_state(), n));
                    }
                }
            }
        }
        if count < 2 {
            z_span += 2;
            z_offset += 1;
        } else {
            z_span -= 2;
            z_offset -= 1;
        }
    }
    ctx.set_block(pos, props::PICKLES.with_int(state, 4), flags::UPDATE_CLIENTS);
}

// ---- the behaviour ----------------------------------------------------------------------------

pub struct Vegetation;
pub static VEGETATION: Vegetation = Vegetation;

/// `SegmentableBlock` amount property of flower beds / leaf litter
fn segment_prop(k: Kind) -> &'static props::Prop {
    if k == Kind::FlowerBed { &props::FLOWER_AMOUNT } else { &props::SEGMENT_AMOUNT }
}

impl BlockBehaviour for Vegetation {
    fn class_name(&self) -> &'static str {
        "VegetationBlock"
    }

    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        match kind(b) {
            Kind::Seagrass => {
                let f = ctx.fluid_state(pos);
                (f.is_water() && f.is_full()).then(|| b.default_state())
            }
            Kind::SeaPickle => {
                let here = ctx.block_state(pos);
                if here.block() == b {
                    return Some(props::PICKLES.with_int(here, 4.min(props::PICKLES.int(here) + 1)));
                }
                Some(props::WATERLOGGED.with_bool(b.default_state(), ctx.fluid_state(pos).kind == FluidKind::Water))
            }
            Kind::Propagule => {
                let s = props::WATERLOGGED.with_bool(b.default_state(), ctx.fluid_state(pos).kind == FluidKind::Water);
                Some(props::AGE.with_int(s, 4))
            }
            k @ (Kind::FlowerBed | Kind::LeafLitter) => {
                // SegmentableBlock.getStateForPlacement
                let here = ctx.block_state(pos);
                let amount = segment_prop(k);
                if here.block() == b {
                    return Some(amount.with_int(here, 4.min(amount.int(here) + 1)));
                }
                Some(props::FACING.with_dir(b.default_state(), place.horizontal_direction().opposite()))
            }
            _ => Some(b.default_state()),
        }
    }

    fn can_be_replaced(&self, state: BlockState, place: &PlaceContext) -> bool {
        let same_item = super::super::place::item_block(&place.item) == Some(state.block());
        match kind(state.block()) {
            Kind::SeaPickle if !place.secondary_use && same_item && props::PICKLES.int(state) < 4 => true,
            k @ (Kind::FlowerBed | Kind::LeafLitter) if !place.secondary_use && same_item && segment_prop(k).int(state) < 4 => true,
            _ => state.is_replaceable() && (place.item.is_empty() || !same_item),
        }
    }

    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        can_survive(ctx, state, pos)
    }

    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        let b = state.block();
        match kind(b) {
            Kind::AttachedStem => {
                let (fruit, _, stem) = stem_parts(b);
                if n.block() != fruit && Some(dir) == props::FACING.dir(state) {
                    // stem.defaultBlockState().trySetValue(StemBlock.AGE, 7)
                    return props::AGE.with_int(stem.default_state(), 7);
                }
            }
            // MangrovePropaguleBlock: water tick first, then survival (UP, then the inherited check)
            Kind::Propagule => {
                if props::WATERLOGGED.bool(state) {
                    ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
                }
                return if can_survive(ctx, state, pos) { state } else { BlockState::AIR };
            }
            // SeaPickleBlock: survival first, then the water tick
            Kind::SeaPickle => {
                if !can_survive(ctx, state, pos) {
                    return BlockState::AIR;
                }
                if props::WATERLOGGED.bool(state) {
                    ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
                }
                return state;
            }
            Kind::Seagrass => {
                if !can_survive(ctx, state, pos) {
                    return BlockState::AIR;
                }
                ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
                return state;
            }
            _ => {}
        }
        // VegetationBlock.updateShape
        if !can_survive(ctx, state, pos) { BlockState::AIR } else { state }
    }

    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        match kind(state.block()) {
            k @ (Kind::Crop | Kind::Beetroot | Kind::Torchflower) => crop_random_tick(ctx, state, pos, k),
            Kind::Stem => stem_random_tick(ctx, state, pos),
            Kind::NetherWart => {
                let age = props::AGE.int(state);
                if age < 3 && ctx.level.random.next_int_bound(10) == 0 {
                    ctx.set_block(pos, props::AGE.with_int(state, age + 1), flags::UPDATE_CLIENTS);
                }
            }
            Kind::SweetBerry => {
                let age = props::AGE.int(state);
                if age < 3 && ctx.level.random.next_int_bound(5) == 0 && raw_light(ctx, pos.above()) >= 9 {
                    let new = props::AGE.with_int(state, age + 1);
                    ctx.set_block(pos, new, flags::UPDATE_CLIENTS);
                    ctx.game_event(super::super::game_event::BLOCK_CHANGE, pos, None);
                }
            }
            Kind::Mushroom => mushroom_random_tick(ctx, state, pos),
            Kind::Sapling => {
                if ctx.max_local_raw_brightness(pos.above()) >= 9 && ctx.level.random.next_int_bound(7) == 0 {
                    advance_tree(ctx, state, pos);
                }
            }
            Kind::Propagule => {
                if !props::HANGING.bool(state) {
                    if ctx.level.random.next_int_bound(7) == 0 {
                        advance_tree(ctx, state, pos);
                    }
                } else if props::AGE.int(state) != 4 {
                    // state.cycle(AGE)
                    ctx.set_block(pos, props::AGE.with_int(state, props::AGE.int(state) + 1), flags::UPDATE_CLIENTS);
                }
            }
            Kind::Eyeblossom => once("eyeblossom opening/closing (environment attribute minecraft:gameplay/eyeblossom_open)"),
            _ => {}
        }
    }

    fn tick(&self, state: BlockState, _ctx: &mut Ctx, _pos: BlockPos) {
        if kind(state.block()) == Kind::Eyeblossom {
            once("eyeblossom opening/closing (environment attribute minecraft:gameplay/eyeblossom_open)");
        }
    }

    fn use_item_on(
        &self,
        item: &ItemStack,
        state: BlockState,
        _ctx: &mut Ctx,
        _pos: BlockPos,
        _player: usize,
        _main: bool,
        _hit: &BlockHit,
    ) -> InteractionResult {
        // SweetBerryBushBlock.useItemOn: bone meal on a growing bush goes to the item
        if kind(state.block()) == Kind::SweetBerry
            && props::AGE.int(state) != 3
            && mc_data::registries::ITEM.id_of("minecraft:bone_meal").is_some_and(|id| id as i32 == item.item)
        {
            return InteractionResult::Pass;
        }
        InteractionResult::TryEmptyHandInteraction
    }

    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if kind(state.block()) != Kind::SweetBerry || props::AGE.int(state) <= 1 {
            return InteractionResult::Pass;
        }
        // SweetBerryBushBlock.useWithoutItem
        super::drop_from_block_interact_loot_table(ctx, "minecraft:harvest/sweet_berry_bush", pos, state, None, Some(player));
        let pitch = 0.8 + ctx.level.random.next_float() * 0.4;
        ctx.play_block_sound(
            None,
            pos,
            "minecraft:block.sweet_berry_bush.pick_berries",
            crate::game::ctx::sound_source::BLOCKS,
            1.0,
            pitch,
        );
        let new = props::AGE.with_int(state, 1);
        ctx.set_block(pos, new, flags::UPDATE_CLIENTS);
        ctx.game_event(super::super::game_event::BLOCK_CHANGE, pos, Some(super::super::game_event::EventSource::Player(player)));
        InteractionResult::Success
    }

    fn entity_inside(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: EntityRef<'_>) {
        let EntityRef::Entity(e) = entity else {
            if kind(state.block()) == Kind::SweetBerry {
                once("sweet berry bush slowdown / damage for players (agent A)");
            }
            return;
        };
        let type_name = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32).unwrap_or("");
        match kind(state.block()) {
            // CropBlock.entityInside: ravagers trample crops when mob griefing is on
            Kind::Crop | Kind::Beetroot | Kind::Torchflower => {
                if type_name == "minecraft:ravager" && ctx.rule_bool("minecraft:mob_griefing") {
                    ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
                }
            }
            // LilyPadBlock.entityInside: boats break lily pads
            Kind::LilyPad => {
                if type_name.ends_with("_boat") || type_name.ends_with("_raft") {
                    ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
                }
            }
            Kind::SweetBerry => once("sweet berry bush slowdown / damage (agent A's makeStuckInBlock + hurt)"),
            Kind::WitherRose => once("wither rose effect on entities (agent A's effects)"),
            _ => {}
        }
    }

    fn is_valid_bonemeal_target(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) -> bool {
        let b = state.block();
        match kind(b) {
            Kind::TallGrass => {
                let grown = if b == B::FERN { B::LARGE_FERN } else { B::TALL_GRASS };
                let above = pos.above();
                super::double_plant::can_survive_lower(ctx, grown.default_state(), pos)
                    && ctx.block_state(above).is_air()
                    && ctx.inside_build_height(above.y)
            }
            Kind::Bush | Kind::FireflyBush => spreadable_neighbour(ctx, pos, state, &HORIZONTAL).is_some(),
            Kind::ShortDryGrass => true,
            Kind::TallDryGrass => spreadable_neighbour(ctx, pos, B::SHORT_DRY_GRASS.default_state(), &HORIZONTAL).is_some(),
            Kind::Mushroom => {
                // the huge mushroom feature's foliage radius (vanilla data: brown 3, red default 2)
                let foliage = if b == B::BROWN_MUSHROOM { 3 } else { 2 };
                ctx.inside_build_height(pos.y + 4 + foliage)
            }
            // SaplingBlock.isValidBonemealTarget: canGrow (draws from the level random), then the
            // shortest tree's base height must fit in the world
            Kind::Sapling => match crate::block::tree::grower_of(b) {
                Some(g) => {
                    crate::block::tree::can_grow(ctx, g, pos, state)
                        && ctx.inside_build_height(pos.y + crate::block::tree::minimum_height(ctx, g).unwrap_or(0))
                }
                None => tree_can_grow(ctx, state, pos),
            },
            Kind::Propagule => !(props::HANGING.bool(state) && props::AGE.int(state) == 4),
            k @ (Kind::Crop | Kind::Beetroot | Kind::Torchflower) => props::AGE.int(state) < crop_max_age(k),
            Kind::Stem => props::AGE.int(state) != 7,
            Kind::SweetBerry => props::AGE.int(state) < 3,
            Kind::NetherFungus => {
                let required = if b == B::WARPED_FUNGUS { B::WARPED_NYLIUM } else { B::CRIMSON_NYLIUM };
                ctx.block_state(pos.below()).block() == required && ctx.inside_build_height(pos.y + 1)
            }
            Kind::Azalea => {
                let min = crate::block::tree::minimum_height(ctx, &crate::block::tree::AZALEA).unwrap_or(0);
                ctx.inside_build_height(pos.y + min + 2) && ctx.fluid_state(pos.above()).is_empty()
            }
            Kind::FlowerBed => true,
            Kind::Seagrass => ctx.block_state(pos.above()).block() == B::WATER,
            Kind::SeaPickle => props::WATERLOGGED.bool(state) && keys::CORAL_BLOCKS.state(ctx.block_state(pos.below())),
            _ => false,
        }
    }

    fn is_bonemeal_success(&self, state: BlockState, ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        match kind(state.block()) {
            Kind::Mushroom | Kind::NetherFungus => (ctx.level.random.next_float() as f64) < 0.4,
            Kind::Sapling | Kind::Azalea => (ctx.level.random.next_float() as f64) < 0.45,
            Kind::Propagule => {
                if props::HANGING.bool(state) {
                    props::AGE.int(state) != 4
                } else {
                    (ctx.level.random.next_float() as f64) < 0.45
                }
            }
            _ => true,
        }
    }

    fn perform_bonemeal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        let b = state.block();
        match kind(b) {
            Kind::TallGrass => {
                let grown = if b == B::FERN { B::LARGE_FERN } else { B::TALL_GRASS };
                super::double_plant::place_at(ctx, grown.default_state(), pos, flags::UPDATE_CLIENTS);
            }
            Kind::Bush | Kind::FireflyBush => spread_to_neighbour(ctx, pos, b.default_state()),
            Kind::ShortDryGrass => {
                ctx.set_block_and_update(pos, B::TALL_DRY_GRASS.default_state());
            }
            Kind::TallDryGrass => spread_to_neighbour(ctx, pos, B::SHORT_DRY_GRASS.default_state()),
            Kind::Mushroom => {
                crate::block::tree::grow_mushroom(ctx, pos, state);
            }
            Kind::Sapling => advance_tree(ctx, state, pos),
            Kind::Propagule => {
                if props::HANGING.bool(state) && props::AGE.int(state) != 4 {
                    ctx.set_block(pos, props::AGE.with_int(state, props::AGE.int(state) + 1), flags::UPDATE_CLIENTS);
                } else {
                    advance_tree(ctx, state, pos);
                }
            }
            k @ (Kind::Crop | Kind::Beetroot | Kind::Torchflower) => grow_crops(ctx, state, pos, k),
            Kind::Stem => {
                let age = 7.min(props::AGE.int(state) + next_int_between(ctx, 2, 5));
                let new = props::AGE.with_int(state, age);
                ctx.set_block(pos, new, flags::UPDATE_CLIENTS);
                if age == 7 {
                    // newState.randomTick(level, pos, random)
                    stem_random_tick(ctx, new, pos);
                }
            }
            Kind::SweetBerry => {
                let age = 3.min(props::AGE.int(state) + 1);
                ctx.set_block(pos, props::AGE.with_int(state, age), flags::UPDATE_CLIENTS);
            }
            Kind::NetherFungus => crate::block::tree::grow_fungus(ctx, pos, state),
            Kind::Azalea => {
                crate::block::tree::grow_tree(ctx, &crate::block::tree::AZALEA, pos, state);
            }
            Kind::FlowerBed => {
                let amount = props::FLOWER_AMOUNT.int(state);
                if amount < 4 {
                    ctx.set_block(pos, props::FLOWER_AMOUNT.with_int(state, amount + 1), flags::UPDATE_CLIENTS);
                } else {
                    let item = registry::block_item(b);
                    if item != 0 {
                        crate::entity::types::item::pop_resource(ctx, pos, ItemStack::new(item, 1));
                    }
                }
            }
            Kind::Seagrass => {
                let lower = B::TALL_SEAGRASS.default_state();
                let upper = props::HALF.with_str(lower, "upper");
                ctx.set_block(pos, lower, flags::UPDATE_CLIENTS);
                ctx.set_block(pos.above(), upper, flags::UPDATE_CLIENTS);
            }
            Kind::SeaPickle => sea_pickle_bonemeal(ctx, state, pos),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_from_the_class_chain() {
        assert_eq!(kind(B::WHEAT), Kind::Crop);
        assert_eq!(kind(B::CARROTS), Kind::Crop);
        assert_eq!(kind(B::BEETROOTS), Kind::Beetroot);
        assert_eq!(kind(B::TORCHFLOWER_CROP), Kind::Torchflower);
        assert_eq!(kind(B::POPPY), Kind::Plain);
        assert_eq!(kind(B::WITHER_ROSE), Kind::WitherRose);
        assert_eq!(kind(B::OAK_SAPLING), Kind::Sapling);
        assert_eq!(kind(B::MANGROVE_PROPAGULE), Kind::Propagule);
        assert_eq!(kind(B::SHORT_GRASS), Kind::TallGrass);
        assert_eq!(kind(B::TALL_GRASS), Kind::DoublePlant);
        assert_eq!(kind(B::TALL_SEAGRASS), Kind::TallSeagrass);
        assert_eq!(kind(B::PUMPKIN_STEM), Kind::Stem);
        assert_eq!(kind(B::ATTACHED_MELON_STEM), Kind::AttachedStem);
        assert_eq!(kind(B::STONE), Kind::NotVegetation);
        assert_eq!(kind(B::SHORT_DRY_GRASS), Kind::ShortDryGrass);
        assert_eq!(kind(B::DEAD_BUSH), Kind::Dry);
    }

    #[test]
    fn shuffle_matches_java() {
        // java.util.Random(seed) + the Util.shuffle loop over [north, east, south, west] (JDK 25)
        use Direction::*;
        let cases = [(42, [West, East, North, South]), (7, [North, East, West, South]), (123456789, [East, West, North, South])];
        for (seed, want) in cases {
            let mut r = mc_worldgen::random::LegacyRandom::new(seed);
            assert_eq!(shuffle_horizontal(&mut r), want, "seed {seed}");
        }
    }
}
