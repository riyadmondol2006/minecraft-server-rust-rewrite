//! vanilla: `ScatteredFeaturePiece` subclasses — `DesertPyramidPiece`, `JungleTemplePiece`,
//! `SwampHutPiece` — and their structures (`SinglePieceStructure`, `SwampHutStructure`).

use mc_nbt::Compound;

use crate::structure::geom::{BlockPos, Direction};
use crate::structure::nbt::put;
use crate::structure::piece::{Frame, PieceData, PieceType, StructurePiece, make_bounding_box};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StubPieces};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    DesertPyramid,
    JungleTemple,
}

/// `ScatteredFeaturePiece` fields plus subclass flags.
#[derive(Clone, Debug)]
pub struct Data {
    pub width: i32,
    pub height: i32,
    pub depth: i32,
    /// `heightPosition` (`-1` until the first chunk computes it).
    pub height_position: i32,
    pub flags: Flags,
}

#[derive(Clone, Debug)]
pub enum Flags {
    DesertPyramid { has_placed_chest: [bool; 4], potential_suspicious_sand: Vec<BlockPos>, random_collapsed_roof: BlockPos },
    JungleTemple { placed_main_chest: bool, placed_hidden_chest: bool, placed_trap1: bool, placed_trap2: bool },
    SwampHut { spawned_witch: bool, spawned_cat: bool },
}

/// vanilla: `ScatteredFeaturePiece(type, west, floor, north, width, height, depth, direction)`.
#[allow(clippy::too_many_arguments)]
fn new_piece(ty: PieceType, west: i32, north: i32, width: i32, height: i32, depth: i32, dir: Direction, flags: Flags) -> StructurePiece {
    let bb = make_bounding_box(west, 64, north, dir, width, height, depth);
    StructurePiece {
        ty,
        frame: Frame::new(bb, Some(dir)),
        gen_depth: 0,
        data: PieceData::Scattered(Data { width, height, depth, height_position: -1, flags }),
    }
}

/// vanilla: `SinglePieceStructure.findGenerationPoint` (desert pyramid 21x21, jungle temple 12x15).
pub fn find_single_piece<'s>(ctx: &mut GenCtx<'_>, k: Kind) -> Option<GenerationStub<'s>> {
    let (w, d) = match k {
        Kind::DesertPyramid => (21, 21),
        Kind::JungleTemple => (12, 15),
    };
    if !ctx.could_valid_biome_exist_on_top_of_chunk_center() {
        return None;
    }
    if ctx.lowest_y(w, d) < ctx.g.sea_level() {
        return None;
    }
    let pos = ctx.top_of_chunk_center(Heightmap::WorldSurfaceWg);
    let (x, z) = (ctx.min_block_x(), ctx.min_block_z());
    Some(GenerationStub {
        position: pos,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let dir = Direction::random_horizontal(&mut ctx.random);
            vec![match k {
                Kind::DesertPyramid => new_piece(
                    PieceType::DesertPyramidPiece,
                    x,
                    z,
                    21,
                    15,
                    21,
                    dir,
                    Flags::DesertPyramid {
                        has_placed_chest: [false; 4],
                        potential_suspicious_sand: Vec::new(),
                        random_collapsed_roof: BlockPos::ZERO,
                    },
                ),
                Kind::JungleTemple => new_piece(
                    PieceType::JunglePyramidPiece,
                    x,
                    z,
                    12,
                    10,
                    15,
                    dir,
                    Flags::JungleTemple { placed_main_chest: false, placed_hidden_chest: false, placed_trap1: false, placed_trap2: false },
                ),
            }]
        })),
    })
}

/// vanilla: `SwampHutStructure.findGenerationPoint`.
pub fn find_swamp_hut<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    if !ctx.could_valid_biome_exist_on_top_of_chunk_center() {
        return None;
    }
    let pos = ctx.top_of_chunk_center(Heightmap::WorldSurfaceWg);
    let (x, z) = (ctx.min_block_x(), ctx.min_block_z());
    Some(GenerationStub {
        position: pos,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let dir = Direction::random_horizontal(&mut ctx.random);
            vec![new_piece(PieceType::SwamplandHut, x, z, 7, 7, 9, dir, Flags::SwampHut { spawned_witch: false, spawned_cat: false })]
        })),
    })
}

/// Piece NBT (`ScatteredFeaturePiece` + subclasses).
pub fn save(_p: &StructurePiece, d: &Data, c: &mut Compound) {
    put(c, "Width", d.width);
    put(c, "Height", d.height);
    put(c, "Depth", d.depth);
    put(c, "HPos", d.height_position);
    match &d.flags {
        Flags::DesertPyramid { has_placed_chest, .. } => {
            for (i, b) in has_placed_chest.iter().enumerate() {
                put(c, &format!("hasPlacedChest{i}"), *b);
            }
        }
        Flags::JungleTemple { placed_main_chest, placed_hidden_chest, placed_trap1, placed_trap2 } => {
            put(c, "placedMainChest", *placed_main_chest);
            put(c, "placedHiddenChest", *placed_hidden_chest);
            put(c, "placedTrap1", *placed_trap1);
            put(c, "placedTrap2", *placed_trap2);
        }
        Flags::SwampHut { spawned_witch, spawned_cat } => {
            put(c, "Witch", *spawned_witch);
            put(c, "Cat", *spawned_cat);
        }
    }
}

// ------------------------------------------------------------------------------------- placement

use crate::structure::block::{default_state as ds, with};
use crate::structure::geom::BoundingBox;
use crate::structure::level::StructureLevel;
use crate::structure::piece::{BlockSelector, Placer};
use crate::structure::rand::{Rng, legacy, random_between_inclusive, shuffle};

type P<'a, 'l> = Placer<'a, 'l>;

/// vanilla: `ScatteredFeaturePiece.updateAverageGroundHeight`.
fn update_average_ground_height(
    frame: &mut Frame,
    d: &mut Data,
    level: &mut dyn StructureLevel,
    chunk_bb: BoundingBox,
    offset: i32,
) -> bool {
    if d.height_position >= 0 {
        return true;
    }
    let (mut total, mut count) = (0i32, 0i32);
    let b = frame.bb;
    for z in b.min_z..=b.max_z {
        for x in b.min_x..=b.max_x {
            if chunk_bb.is_inside(x, 64, z) {
                total += level.height_at(crate::structure::Heightmap::MotionBlockingNoLeaves, x, z);
                count += 1;
            }
        }
    }
    if count == 0 {
        return false;
    }
    d.height_position = total / count;
    frame.bb.move_by(0, d.height_position - frame.bb.min_y + offset, 0);
    true
}

/// vanilla: `ScatteredFeaturePiece.updateHeightPositionToLowestGroundHeight`.
fn update_lowest_ground_height(frame: &mut Frame, d: &mut Data, level: &mut dyn StructureLevel, offset: i32) -> bool {
    if d.height_position >= 0 {
        return true;
    }
    let mut lowest = level.max_y() + 1;
    let b = frame.bb;
    for z in b.min_z..=b.max_z {
        for x in b.min_x..=b.max_x {
            lowest = lowest.min(level.height_at(crate::structure::Heightmap::MotionBlockingNoLeaves, x, z));
        }
    }
    d.height_position = lowest;
    frame.bb.move_by(0, lowest - frame.bb.min_y + offset, 0);
    true
}

/// vanilla: `JungleTemplePiece.MossStoneSelector`.
struct MossStone;

impl BlockSelector for MossStone {
    fn next(&mut self, random: &mut dyn Rng, _x: i32, _y: i32, _z: i32, _edge: bool) -> mc_data::BlockState {
        ds(if random.next_float() < 0.4 { "minecraft:cobblestone" } else { "minecraft:mossy_cobblestone" })
    }
}

/// Persistent mob spawned by a piece (entity NBT: id, Pos, PersistenceRequired; the mob's
/// `finalizeSpawn` randomisation uses the level random in vanilla and is not reproduced).
fn spawn_mob(pl: &mut P<'_, '_>, pos: BlockPos, id: &str) {
    let mut e = Compound::new();
    put(&mut e, "id", id);
    e.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5])));
    put(&mut e, "PersistenceRequired", true);
    pl.level.add_entity(e);
}

/// vanilla: `postProcess` of `DesertPyramidPiece`, `JungleTemplePiece` and `SwampHutPiece`.
pub fn post_process(p: &mut StructurePiece, level: &mut dyn StructureLevel, random: &mut dyn Rng, chunk_bb: BoundingBox) {
    let StructurePiece { frame, data, .. } = p;
    let PieceData::Scattered(d) = data else { return };
    let ok = match d.flags {
        Flags::DesertPyramid { .. } => {
            let offset = -random.next_int_bound(3);
            update_lowest_ground_height(frame, d, level, offset)
        }
        _ => update_average_ground_height(frame, d, level, chunk_bb, 0),
    };
    if !ok {
        return;
    }
    let mut placer = Placer::new(*frame, level, chunk_bb);
    let pl = &mut placer;
    match d.flags {
        Flags::DesertPyramid { .. } => desert_body(pl, d, random),
        Flags::JungleTemple { .. } => jungle_body(pl, d, random),
        Flags::SwampHut { .. } => swamp_body(pl, d, random),
    }
}

/// vanilla: `DesertPyramidStructure.afterPlace` (suspicious sand).
pub fn desert_pyramid_after_place(pieces: &[StructurePiece], level: &mut dyn StructureLevel, _random: &mut dyn Rng, chunk_bb: BoundingBox) {
    let mut unique: Vec<BlockPos> = Vec::new();
    for p in pieces {
        if let PieceData::Scattered(Data { flags: Flags::DesertPyramid { potential_suspicious_sand, random_collapsed_roof, .. }, .. }) =
            &p.data
        {
            unique.extend(potential_suspicious_sand.iter().copied());
            place_suspicious_sand(chunk_bb, level, *random_collapsed_roof);
        }
    }
    unique.sort_by(|a, b| a.vanilla_cmp(b));
    unique.dedup();
    let Some(all) = crate::structure::piece::pieces_bounding_box(pieces) else { return };
    let c = all.center();
    let mut r = legacy(level.seed()).fork_positional().at(c.x, c.y, c.z);
    let mut shuffled = unique.clone();
    shuffle(&mut shuffled, &mut r);
    let mut to_place = (unique.len() as i32).min(5 + r.next_int_bound(3));
    for p in shuffled {
        if to_place > 0 {
            to_place -= 1;
            place_suspicious_sand(chunk_bb, level, p);
        } else if chunk_bb.is_inside_pos(p) {
            level.set_block(p, ds("minecraft:sand"), 2);
        }
    }
}

fn place_suspicious_sand(chunk_bb: BoundingBox, level: &mut dyn StructureLevel, p: BlockPos) {
    if chunk_bb.is_inside_pos(p) {
        level.set_block(p, ds("minecraft:suspicious_sand"), 2);
        if crate::structure::level::block_entity_type(level.block_state(p)) == Some("minecraft:brushable_block") {
            crate::structure::piece::set_loot_table(level, p, "minecraft:archaeology/desert_pyramid", p.as_long());
        }
    }
}

// ----------------------------------------------------- drawing code (mechanically ported bodies)

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn desert_body(pl: &mut P<'_, '_>, d: &mut Data, random: &mut dyn Rng) {
    let (width, height, depth) = (d.width, d.height, d.depth);
    pl.generate_box(0, -4, 0, width - 1, 0, depth - 1, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    for pos in 1..=9 {
        pl.generate_box(
            pos,
            pos,
            pos,
            (width - 1) - pos,
            pos,
            (depth - 1) - pos,
            ds("minecraft:sandstone"),
            ds("minecraft:sandstone"),
            false,
        );
        pl.generate_box(pos + 1, pos, pos + 1, (width - 2) - pos, pos, (depth - 2) - pos, ds("minecraft:air"), ds("minecraft:air"), false);
    }
    for x in 0..width {
        for z in 0..depth {
            pl.fill_column_down(ds("minecraft:sandstone"), x, -5, z);
        }
    }
    let mut northStairs = with(ds("minecraft:sandstone_stairs"), "facing", "north");
    let mut southStairs = with(ds("minecraft:sandstone_stairs"), "facing", "south");
    let mut eastStairs = with(ds("minecraft:sandstone_stairs"), "facing", "east");
    let mut westStairs = with(ds("minecraft:sandstone_stairs"), "facing", "west");
    pl.generate_box(0, 0, 0, 4, 9, 4, ds("minecraft:sandstone"), ds("minecraft:air"), false);
    pl.generate_box(1, 10, 1, 3, 10, 3, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.place_block(northStairs, 2, 10, 0);
    pl.place_block(southStairs, 2, 10, 4);
    pl.place_block(eastStairs, 0, 10, 2);
    pl.place_block(westStairs, 4, 10, 2);
    pl.generate_box(width - 5, 0, 0, width - 1, 9, 4, ds("minecraft:sandstone"), ds("minecraft:air"), false);
    pl.generate_box(width - 4, 10, 1, width - 2, 10, 3, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.place_block(northStairs, width - 3, 10, 0);
    pl.place_block(southStairs, width - 3, 10, 4);
    pl.place_block(eastStairs, width - 5, 10, 2);
    pl.place_block(westStairs, width - 1, 10, 2);
    pl.generate_box(8, 0, 0, 12, 4, 4, ds("minecraft:sandstone"), ds("minecraft:air"), false);
    pl.generate_box(9, 1, 0, 11, 3, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.place_block(ds("minecraft:cut_sandstone"), 9, 1, 1);
    pl.place_block(ds("minecraft:cut_sandstone"), 9, 2, 1);
    pl.place_block(ds("minecraft:cut_sandstone"), 9, 3, 1);
    pl.place_block(ds("minecraft:cut_sandstone"), 10, 3, 1);
    pl.place_block(ds("minecraft:cut_sandstone"), 11, 3, 1);
    pl.place_block(ds("minecraft:cut_sandstone"), 11, 2, 1);
    pl.place_block(ds("minecraft:cut_sandstone"), 11, 1, 1);
    pl.generate_box(4, 1, 1, 8, 3, 3, ds("minecraft:sandstone"), ds("minecraft:air"), false);
    pl.generate_box(4, 1, 2, 8, 2, 2, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(12, 1, 1, 16, 3, 3, ds("minecraft:sandstone"), ds("minecraft:air"), false);
    pl.generate_box(12, 1, 2, 16, 2, 2, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(5, 4, 5, width - 6, 4, depth - 6, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(9, 4, 9, 11, 4, 11, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(8, 1, 8, 8, 3, 8, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(12, 1, 8, 12, 3, 8, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(8, 1, 12, 8, 3, 12, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(12, 1, 12, 12, 3, 12, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(1, 1, 5, 4, 4, 11, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(width - 5, 1, 5, width - 2, 4, 11, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(6, 7, 9, 6, 7, 11, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(width - 7, 7, 9, width - 7, 7, 11, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(5, 5, 9, 5, 7, 11, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(width - 6, 5, 9, width - 6, 7, 11, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.place_block(ds("minecraft:air"), 5, 5, 10);
    pl.place_block(ds("minecraft:air"), 5, 6, 10);
    pl.place_block(ds("minecraft:air"), 6, 6, 10);
    pl.place_block(ds("minecraft:air"), width - 6, 5, 10);
    pl.place_block(ds("minecraft:air"), width - 6, 6, 10);
    pl.place_block(ds("minecraft:air"), width - 7, 6, 10);
    pl.generate_box(2, 4, 4, 2, 6, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(width - 3, 4, 4, width - 3, 6, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.place_block(northStairs, 2, 4, 5);
    pl.place_block(northStairs, 2, 3, 4);
    pl.place_block(northStairs, width - 3, 4, 5);
    pl.place_block(northStairs, width - 3, 3, 4);
    pl.generate_box(1, 1, 3, 2, 2, 3, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(width - 3, 1, 3, width - 2, 2, 3, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.place_block(ds("minecraft:sandstone"), 1, 1, 2);
    pl.place_block(ds("minecraft:sandstone"), width - 2, 1, 2);
    pl.place_block(ds("minecraft:sandstone_slab"), 1, 2, 2);
    pl.place_block(ds("minecraft:sandstone_slab"), width - 2, 2, 2);
    pl.place_block(westStairs, 2, 1, 2);
    pl.place_block(eastStairs, width - 3, 1, 2);
    pl.generate_box(4, 3, 5, 4, 3, 17, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(width - 5, 3, 5, width - 5, 3, 17, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(3, 1, 5, 4, 2, 16, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(width - 6, 1, 5, width - 5, 2, 16, ds("minecraft:air"), ds("minecraft:air"), false);
    for z2 in (5..=17).step_by(2) {
        pl.place_block(ds("minecraft:cut_sandstone"), 4, 1, z2);
        pl.place_block(ds("minecraft:chiseled_sandstone"), 4, 2, z2);
        pl.place_block(ds("minecraft:cut_sandstone"), width - 5, 1, z2);
        pl.place_block(ds("minecraft:chiseled_sandstone"), width - 5, 2, z2);
    }
    pl.place_block(ds("minecraft:orange_terracotta"), 10, 0, 7);
    pl.place_block(ds("minecraft:orange_terracotta"), 10, 0, 8);
    pl.place_block(ds("minecraft:orange_terracotta"), 9, 0, 9);
    pl.place_block(ds("minecraft:orange_terracotta"), 11, 0, 9);
    pl.place_block(ds("minecraft:orange_terracotta"), 8, 0, 10);
    pl.place_block(ds("minecraft:orange_terracotta"), 12, 0, 10);
    pl.place_block(ds("minecraft:orange_terracotta"), 7, 0, 10);
    pl.place_block(ds("minecraft:orange_terracotta"), 13, 0, 10);
    pl.place_block(ds("minecraft:orange_terracotta"), 9, 0, 11);
    pl.place_block(ds("minecraft:orange_terracotta"), 11, 0, 11);
    pl.place_block(ds("minecraft:orange_terracotta"), 10, 0, 12);
    pl.place_block(ds("minecraft:orange_terracotta"), 10, 0, 13);
    pl.place_block(ds("minecraft:blue_terracotta"), 10, 0, 10);
    let mut i = 0;
    loop {
        let mut x2 = i;
        if x2 > width - 1 {
            break;
        }
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 2, 1);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 2, 2);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 2, 3);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 3, 1);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 3, 2);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 3, 3);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 4, 1);
        pl.place_block(ds("minecraft:chiseled_sandstone"), x2, 4, 2);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 4, 3);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 5, 1);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 5, 2);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 5, 3);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 6, 1);
        pl.place_block(ds("minecraft:chiseled_sandstone"), x2, 6, 2);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 6, 3);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 7, 1);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 7, 2);
        pl.place_block(ds("minecraft:orange_terracotta"), x2, 7, 3);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 8, 1);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 8, 2);
        pl.place_block(ds("minecraft:cut_sandstone"), x2, 8, 3);
        i = x2 + (width - 1);
    }
    let mut i2 = 2;
    loop {
        let mut x3 = i2;
        if x3 > width - 3 {
            break;
        }
        pl.place_block(ds("minecraft:cut_sandstone"), x3 - 1, 2, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3, 2, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 + 1, 2, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 - 1, 3, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3, 3, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 + 1, 3, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3 - 1, 4, 0);
        pl.place_block(ds("minecraft:chiseled_sandstone"), x3, 4, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3 + 1, 4, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 - 1, 5, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3, 5, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 + 1, 5, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3 - 1, 6, 0);
        pl.place_block(ds("minecraft:chiseled_sandstone"), x3, 6, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3 + 1, 6, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3 - 1, 7, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3, 7, 0);
        pl.place_block(ds("minecraft:orange_terracotta"), x3 + 1, 7, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 - 1, 8, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3, 8, 0);
        pl.place_block(ds("minecraft:cut_sandstone"), x3 + 1, 8, 0);
        i2 = x3 + ((width - 3) - 2);
    }
    pl.generate_box(8, 4, 0, 12, 6, 0, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.place_block(ds("minecraft:air"), 8, 6, 0);
    pl.place_block(ds("minecraft:air"), 12, 6, 0);
    pl.place_block(ds("minecraft:orange_terracotta"), 9, 5, 0);
    pl.place_block(ds("minecraft:chiseled_sandstone"), 10, 5, 0);
    pl.place_block(ds("minecraft:orange_terracotta"), 11, 5, 0);
    pl.generate_box(8, -14, 8, 12, -11, 12, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(8, -10, 8, 12, -10, 12, ds("minecraft:chiseled_sandstone"), ds("minecraft:chiseled_sandstone"), false);
    pl.generate_box(8, -9, 8, 12, -9, 12, ds("minecraft:cut_sandstone"), ds("minecraft:cut_sandstone"), false);
    pl.generate_box(8, -8, 8, 12, -1, 12, ds("minecraft:sandstone"), ds("minecraft:sandstone"), false);
    pl.generate_box(9, -11, 9, 11, -1, 11, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.place_block(ds("minecraft:stone_pressure_plate"), 10, -11, 10);
    pl.generate_box(9, -13, 9, 11, -13, 11, ds("minecraft:tnt"), ds("minecraft:air"), false);
    pl.place_block(ds("minecraft:air"), 8, -11, 10);
    pl.place_block(ds("minecraft:air"), 8, -10, 10);
    pl.place_block(ds("minecraft:chiseled_sandstone"), 7, -10, 10);
    pl.place_block(ds("minecraft:cut_sandstone"), 7, -11, 10);
    pl.place_block(ds("minecraft:air"), 12, -11, 10);
    pl.place_block(ds("minecraft:air"), 12, -10, 10);
    pl.place_block(ds("minecraft:chiseled_sandstone"), 13, -10, 10);
    pl.place_block(ds("minecraft:cut_sandstone"), 13, -11, 10);
    pl.place_block(ds("minecraft:air"), 10, -11, 8);
    pl.place_block(ds("minecraft:air"), 10, -10, 8);
    pl.place_block(ds("minecraft:chiseled_sandstone"), 10, -10, 7);
    pl.place_block(ds("minecraft:cut_sandstone"), 10, -11, 7);
    pl.place_block(ds("minecraft:air"), 10, -11, 12);
    pl.place_block(ds("minecraft:air"), 10, -10, 12);
    pl.place_block(ds("minecraft:chiseled_sandstone"), 10, -10, 13);
    pl.place_block(ds("minecraft:cut_sandstone"), 10, -11, 13);
    for direction in Direction::HORIZONTAL {
        let i = direction.data_2d() as usize;
        let Flags::DesertPyramid { has_placed_chest, .. } = &mut d.flags else { return };
        if !has_placed_chest[i] {
            let (xo, zo) = (direction.step_x() * 2, direction.step_z() * 2);
            has_placed_chest[i] = pl.create_chest(random, 10 + xo, -11, 10 + zo, "minecraft:chests/desert_pyramid");
        }
    }
    add_cellar(pl, d);
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn add_cellar(pl: &mut P<'_, '_>, d: &mut Data) {
    let roomCenter = BlockPos::new(16, -4, 13);
    add_cellar_stairs(pl, d, roomCenter);
    add_cellar_room(pl, d, roomCenter);
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn add_cellar_stairs(pl: &mut P<'_, '_>, d: &mut Data, roomCenter: BlockPos) {
    let mut x = roomCenter.x;
    let mut y = roomCenter.y;
    let mut z = roomCenter.z;
    let mut sandStoneStairs = ds("minecraft:sandstone_stairs");
    pl.place_block(crate::structure::block::rotate(sandStoneStairs, crate::structure::geom::Rotation::CounterClockwise90), 13, -1, 17);
    pl.place_block(crate::structure::block::rotate(sandStoneStairs, crate::structure::geom::Rotation::CounterClockwise90), 14, -2, 17);
    pl.place_block(crate::structure::block::rotate(sandStoneStairs, crate::structure::geom::Rotation::CounterClockwise90), 15, -3, 17);
    let mut sand = ds("minecraft:sand");
    let mut sandStone = ds("minecraft:sandstone");
    let mut variant = pl.level.level_random().next_bool();
    pl.place_block(sand, x - 4, y + 4, z + 4);
    pl.place_block(sand, x - 3, y + 4, z + 4);
    pl.place_block(sand, x - 2, y + 4, z + 4);
    pl.place_block(sand, x - 1, y + 4, z + 4);
    pl.place_block(sand, x, y + 4, z + 4);
    pl.place_block(sand, x - 2, y + 3, z + 4);
    pl.place_block(if variant { sand } else { sandStone }, x - 1, y + 3, z + 4);
    pl.place_block(if !variant { sand } else { sandStone }, x, y + 3, z + 4);
    pl.place_block(sand, x - 1, y + 2, z + 4);
    pl.place_block(sandStone, x, y + 2, z + 4);
    pl.place_block(sand, x, y + 1, z + 4);
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn add_cellar_room(pl: &mut P<'_, '_>, d: &mut Data, roomCenter: BlockPos) {
    let mut x = roomCenter.x;
    let mut y = roomCenter.y;
    let mut z = roomCenter.z;
    let mut cutSandStone = ds("minecraft:cut_sandstone");
    let mut hieroglyphsSandStone = ds("minecraft:chiseled_sandstone");
    pl.generate_box(x - 3, y + 1, z - 3, x - 3, y + 1, z + 2, cutSandStone, cutSandStone, true);
    pl.generate_box(x + 3, y + 1, z - 3, x + 3, y + 1, z + 2, cutSandStone, cutSandStone, true);
    pl.generate_box(x - 3, y + 1, z - 3, x + 3, y + 1, z - 2, cutSandStone, cutSandStone, true);
    pl.generate_box(x - 3, y + 1, z + 3, x + 3, y + 1, z + 3, cutSandStone, cutSandStone, true);
    pl.generate_box(x - 3, y + 2, z - 3, x - 3, y + 2, z + 2, hieroglyphsSandStone, hieroglyphsSandStone, true);
    pl.generate_box(x + 3, y + 2, z - 3, x + 3, y + 2, z + 2, hieroglyphsSandStone, hieroglyphsSandStone, true);
    pl.generate_box(x - 3, y + 2, z - 3, x + 3, y + 2, z - 2, hieroglyphsSandStone, hieroglyphsSandStone, true);
    pl.generate_box(x - 3, y + 2, z + 3, x + 3, y + 2, z + 3, hieroglyphsSandStone, hieroglyphsSandStone, true);
    pl.generate_box(x - 3, -1, z - 3, x - 3, -1, z + 2, cutSandStone, cutSandStone, true);
    pl.generate_box(x + 3, -1, z - 3, x + 3, -1, z + 2, cutSandStone, cutSandStone, true);
    pl.generate_box(x - 3, -1, z - 3, x + 3, -1, z - 2, cutSandStone, cutSandStone, true);
    pl.generate_box(x - 3, -1, z + 3, x + 3, -1, z + 3, cutSandStone, cutSandStone, true);
    place_sand_box(pl, d, x - 2, y + 1, z - 2, x + 2, y + 3, z + 2);
    place_collapsed_roof(pl, d, x - 2, y + 4, z - 2, x + 2, z + 2);
    let mut orangeTeracotta = ds("minecraft:orange_terracotta");
    let mut blueTeracotta = ds("minecraft:blue_terracotta");
    pl.place_block(blueTeracotta, x, y, z);
    pl.place_block(orangeTeracotta, x + 1, y, z - 1);
    pl.place_block(orangeTeracotta, x + 1, y, z + 1);
    pl.place_block(orangeTeracotta, x - 1, y, z - 1);
    pl.place_block(orangeTeracotta, x - 1, y, z + 1);
    pl.place_block(orangeTeracotta, x + 2, y, z);
    pl.place_block(orangeTeracotta, x - 2, y, z);
    pl.place_block(orangeTeracotta, x, y, z + 2);
    pl.place_block(orangeTeracotta, x, y, z - 2);
    pl.place_block(orangeTeracotta, x + 3, y, z);
    place_sand(pl, d, x + 3, y + 1, z);
    place_sand(pl, d, x + 3, y + 2, z);
    pl.place_block(cutSandStone, x + 4, y + 1, z);
    pl.place_block(hieroglyphsSandStone, x + 4, y + 2, z);
    pl.place_block(orangeTeracotta, x - 3, y, z);
    place_sand(pl, d, x - 3, y + 1, z);
    place_sand(pl, d, x - 3, y + 2, z);
    pl.place_block(cutSandStone, x - 4, y + 1, z);
    pl.place_block(hieroglyphsSandStone, x - 4, y + 2, z);
    pl.place_block(orangeTeracotta, x, y, z + 3);
    place_sand(pl, d, x, y + 1, z + 3);
    place_sand(pl, d, x, y + 2, z + 3);
    pl.place_block(orangeTeracotta, x, y, z - 3);
    place_sand(pl, d, x, y + 1, z - 3);
    place_sand(pl, d, x, y + 2, z - 3);
    pl.place_block(cutSandStone, x, y + 1, z - 4);
    pl.place_block(hieroglyphsSandStone, x, -2, z - 4);
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn place_sand(pl: &mut P<'_, '_>, d: &mut Data, x: i32, y: i32, z: i32) {
    let worldPos = pl.world_pos(x, y, z);
    if let Flags::DesertPyramid { potential_suspicious_sand, .. } = &mut d.flags {
        potential_suspicious_sand.push(worldPos);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn place_sand_box(pl: &mut P<'_, '_>, d: &mut Data, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                place_sand(pl, d, x, y, z);
            }
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn place_collapsed_roof_piece(pl: &mut P<'_, '_>, x: i32, y: i32, z: i32) {
    if pl.level.level_random().next_float() < 0.33 {
        let mut blockState = ds("minecraft:sandstone");
        pl.place_block(blockState, x, y, z);
    } else {
        let mut blockState2 = ds("minecraft:sand");
        pl.place_block(blockState2, x, y, z);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn place_collapsed_roof(pl: &mut P<'_, '_>, d: &mut Data, x0: i32, y0: i32, z0: i32, x1: i32, z1: i32) {
    for x in x0..=x1 {
        for z in z0..=z1 {
            place_collapsed_roof_piece(pl, x, y0, z);
        }
    }
    let at = pl.world_pos(x0, y0, z0);
    let mut random = legacy(pl.level.seed()).fork_positional().at(at.x, at.y, at.z);
    let roofPosX = random_between_inclusive(&mut random, x0, x1);
    let roofPosZ = random_between_inclusive(&mut random, z0, z1);
    let roof = BlockPos::new(pl.f.world_x(roofPosX, roofPosZ), pl.f.world_y(y0), pl.f.world_z(roofPosX, roofPosZ));
    if let Flags::DesertPyramid { random_collapsed_roof, .. } = &mut d.flags {
        *random_collapsed_roof = roof;
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn jungle_body(pl: &mut P<'_, '_>, d: &mut Data, random: &mut dyn Rng) {
    let (width, height, depth) = (d.width, d.height, d.depth);
    let Flags::JungleTemple { placed_main_chest, placed_hidden_chest, placed_trap1, placed_trap2 } = &mut d.flags else { return };
    let mut STONE_SELECTOR = MossStone;
    pl.generate_box_selector(0, -4, 0, width - 1, 0, depth - 1, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(2, 1, 2, 9, 2, 2, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(2, 1, 12, 9, 2, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(2, 1, 3, 2, 2, 11, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(9, 1, 3, 9, 2, 11, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(1, 3, 1, 10, 6, 1, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(1, 3, 13, 10, 6, 13, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(1, 3, 2, 1, 6, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(10, 3, 2, 10, 6, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(2, 3, 2, 9, 3, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(2, 6, 2, 9, 6, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(3, 7, 3, 8, 7, 11, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(4, 8, 4, 7, 8, 10, false, random, &mut STONE_SELECTOR);
    pl.generate_air_box(3, 1, 3, 8, 2, 11);
    pl.generate_air_box(4, 3, 6, 7, 3, 9);
    pl.generate_air_box(2, 4, 2, 9, 5, 12);
    pl.generate_air_box(4, 6, 5, 7, 6, 9);
    pl.generate_air_box(5, 7, 6, 6, 7, 8);
    pl.generate_air_box(5, 1, 2, 6, 2, 2);
    pl.generate_air_box(5, 2, 12, 6, 2, 12);
    pl.generate_air_box(5, 5, 1, 6, 5, 1);
    pl.generate_air_box(5, 5, 13, 6, 5, 13);
    pl.place_block(ds("minecraft:air"), 1, 5, 5);
    pl.place_block(ds("minecraft:air"), 10, 5, 5);
    pl.place_block(ds("minecraft:air"), 1, 5, 9);
    pl.place_block(ds("minecraft:air"), 10, 5, 9);
    for z in (0..=14).step_by(14) {
        pl.generate_box_selector(2, 4, z, 2, 5, z, false, random, &mut STONE_SELECTOR);
        pl.generate_box_selector(4, 4, z, 4, 5, z, false, random, &mut STONE_SELECTOR);
        pl.generate_box_selector(7, 4, z, 7, 5, z, false, random, &mut STONE_SELECTOR);
        pl.generate_box_selector(9, 4, z, 9, 5, z, false, random, &mut STONE_SELECTOR);
    }
    pl.generate_box_selector(5, 6, 0, 6, 6, 0, false, random, &mut STONE_SELECTOR);
    for x in (0..=11).step_by(11) {
        for z2 in (2..=12).step_by(2) {
            pl.generate_box_selector(x, 4, z2, x, 5, z2, false, random, &mut STONE_SELECTOR);
        }
        pl.generate_box_selector(x, 6, 5, x, 6, 5, false, random, &mut STONE_SELECTOR);
        pl.generate_box_selector(x, 6, 9, x, 6, 9, false, random, &mut STONE_SELECTOR);
    }
    pl.generate_box_selector(2, 7, 2, 2, 9, 2, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(9, 7, 2, 9, 9, 2, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(2, 7, 12, 2, 9, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(9, 7, 12, 9, 9, 12, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(4, 9, 4, 4, 9, 4, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(7, 9, 4, 7, 9, 4, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(4, 9, 10, 4, 9, 10, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(7, 9, 10, 7, 9, 10, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(5, 9, 7, 6, 9, 7, false, random, &mut STONE_SELECTOR);
    let mut eastStairs = with(ds("minecraft:cobblestone_stairs"), "facing", "east");
    let mut westStairs = with(ds("minecraft:cobblestone_stairs"), "facing", "west");
    let mut southStairs = with(ds("minecraft:cobblestone_stairs"), "facing", "south");
    let mut northStairs = with(ds("minecraft:cobblestone_stairs"), "facing", "north");
    pl.place_block(northStairs, 5, 9, 6);
    pl.place_block(northStairs, 6, 9, 6);
    pl.place_block(southStairs, 5, 9, 8);
    pl.place_block(southStairs, 6, 9, 8);
    pl.place_block(northStairs, 4, 0, 0);
    pl.place_block(northStairs, 5, 0, 0);
    pl.place_block(northStairs, 6, 0, 0);
    pl.place_block(northStairs, 7, 0, 0);
    pl.place_block(northStairs, 4, 1, 8);
    pl.place_block(northStairs, 4, 2, 9);
    pl.place_block(northStairs, 4, 3, 10);
    pl.place_block(northStairs, 7, 1, 8);
    pl.place_block(northStairs, 7, 2, 9);
    pl.place_block(northStairs, 7, 3, 10);
    pl.generate_box_selector(4, 1, 9, 4, 1, 9, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(7, 1, 9, 7, 1, 9, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(4, 1, 10, 7, 2, 10, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(5, 4, 5, 6, 4, 5, false, random, &mut STONE_SELECTOR);
    pl.place_block(eastStairs, 4, 4, 5);
    pl.place_block(westStairs, 7, 4, 5);
    for i in 0..4 {
        pl.place_block(southStairs, 5, 0 - i, 6 + i);
        pl.place_block(southStairs, 6, 0 - i, 6 + i);
        pl.generate_air_box(5, 0 - i, 7 + i, 6, 0 - i, 9 + i);
    }
    pl.generate_air_box(1, -3, 12, 10, -1, 13);
    pl.generate_air_box(1, -3, 1, 3, -1, 13);
    pl.generate_air_box(1, -3, 1, 9, -1, 5);
    for z3 in (1..=13).step_by(2) {
        pl.generate_box_selector(1, -3, z3, 1, -2, z3, false, random, &mut STONE_SELECTOR);
    }
    for z4 in (2..=12).step_by(2) {
        pl.generate_box_selector(1, -1, z4, 3, -1, z4, false, random, &mut STONE_SELECTOR);
    }
    pl.generate_box_selector(2, -2, 1, 5, -2, 1, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(7, -2, 1, 9, -2, 1, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(6, -3, 1, 6, -3, 1, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(6, -1, 1, 6, -1, 1, false, random, &mut STONE_SELECTOR);
    pl.place_block(with((with(ds("minecraft:tripwire_hook"), "facing", "east")), "attached", "true"), 1, -3, 8);
    pl.place_block(with((with(ds("minecraft:tripwire_hook"), "facing", "west")), "attached", "true"), 4, -3, 8);
    pl.place_block(with((with((with(ds("minecraft:tripwire"), "east", "true")), "west", "true")), "attached", "true"), 2, -3, 8);
    pl.place_block(with((with((with(ds("minecraft:tripwire"), "east", "true")), "west", "true")), "attached", "true"), 3, -3, 8);
    let mut redstoneWireNS = with((with(ds("minecraft:redstone_wire"), "north", "side")), "south", "side");
    pl.place_block(redstoneWireNS, 5, -3, 7);
    pl.place_block(redstoneWireNS, 5, -3, 6);
    pl.place_block(redstoneWireNS, 5, -3, 5);
    pl.place_block(redstoneWireNS, 5, -3, 4);
    pl.place_block(redstoneWireNS, 5, -3, 3);
    pl.place_block(redstoneWireNS, 5, -3, 2);
    pl.place_block(with((with(ds("minecraft:redstone_wire"), "north", "side")), "west", "side"), 5, -3, 1);
    pl.place_block(with((with(ds("minecraft:redstone_wire"), "east", "side")), "west", "side"), 4, -3, 1);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 3, -3, 1);
    if !*placed_trap1 {
        *placed_trap1 = pl.create_dispenser(random, 3, -2, 1, Direction::North, "minecraft:chests/jungle_temple_dispenser");
    }
    pl.place_block(with(ds("minecraft:vine"), "south", "true"), 3, -2, 2);
    pl.place_block(with((with(ds("minecraft:tripwire_hook"), "facing", "north")), "attached", "true"), 7, -3, 1);
    pl.place_block(with((with(ds("minecraft:tripwire_hook"), "facing", "south")), "attached", "true"), 7, -3, 5);
    pl.place_block(with((with((with(ds("minecraft:tripwire"), "north", "true")), "south", "true")), "attached", "true"), 7, -3, 2);
    pl.place_block(with((with((with(ds("minecraft:tripwire"), "north", "true")), "south", "true")), "attached", "true"), 7, -3, 3);
    pl.place_block(with((with((with(ds("minecraft:tripwire"), "north", "true")), "south", "true")), "attached", "true"), 7, -3, 4);
    pl.place_block(with((with(ds("minecraft:redstone_wire"), "east", "side")), "west", "side"), 8, -3, 6);
    pl.place_block(with((with(ds("minecraft:redstone_wire"), "west", "side")), "south", "side"), 9, -3, 6);
    pl.place_block(with((with(ds("minecraft:redstone_wire"), "north", "side")), "south", "up"), 9, -3, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 9, -3, 4);
    pl.place_block(redstoneWireNS, 9, -2, 4);
    if !*placed_trap2 {
        *placed_trap2 = pl.create_dispenser(random, 9, -2, 3, Direction::West, "minecraft:chests/jungle_temple_dispenser");
    }
    pl.place_block(with(ds("minecraft:vine"), "east", "true"), 8, -1, 3);
    pl.place_block(with(ds("minecraft:vine"), "east", "true"), 8, -2, 3);
    if !*placed_main_chest {
        *placed_main_chest = pl.create_chest(random, 8, -3, 3, "minecraft:chests/jungle_temple");
    }
    pl.place_block(ds("minecraft:mossy_cobblestone"), 9, -3, 2);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 8, -3, 1);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 4, -3, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 5, -2, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 5, -1, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 6, -3, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 7, -2, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 7, -1, 5);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 8, -3, 5);
    pl.generate_box_selector(9, -1, 1, 9, -1, 5, false, random, &mut STONE_SELECTOR);
    pl.generate_air_box(8, -3, 8, 10, -1, 10);
    pl.place_block(ds("minecraft:chiseled_stone_bricks"), 8, -2, 11);
    pl.place_block(ds("minecraft:chiseled_stone_bricks"), 9, -2, 11);
    pl.place_block(ds("minecraft:chiseled_stone_bricks"), 10, -2, 11);
    let mut lever = with((with(ds("minecraft:lever"), "facing", "north")), "face", "wall");
    pl.place_block(lever, 8, -2, 12);
    pl.place_block(lever, 9, -2, 12);
    pl.place_block(lever, 10, -2, 12);
    pl.generate_box_selector(8, -3, 8, 8, -3, 10, false, random, &mut STONE_SELECTOR);
    pl.generate_box_selector(10, -3, 8, 10, -3, 10, false, random, &mut STONE_SELECTOR);
    pl.place_block(ds("minecraft:mossy_cobblestone"), 10, -2, 9);
    pl.place_block(redstoneWireNS, 8, -2, 9);
    pl.place_block(redstoneWireNS, 8, -2, 10);
    pl.place_block(
        with((with((with((with(ds("minecraft:redstone_wire"), "north", "side")), "south", "side")), "east", "side")), "west", "side"),
        10,
        -1,
        9,
    );
    pl.place_block(with(ds("minecraft:sticky_piston"), "facing", "up"), 9, -2, 8);
    pl.place_block(with(ds("minecraft:sticky_piston"), "facing", "west"), 10, -2, 8);
    pl.place_block(with(ds("minecraft:sticky_piston"), "facing", "west"), 10, -1, 8);
    pl.place_block(with(ds("minecraft:repeater"), "facing", "north"), 10, -2, 10);
    if !*placed_hidden_chest {
        *placed_hidden_chest = pl.create_chest(random, 9, -3, 10, "minecraft:chests/jungle_temple");
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn swamp_body(pl: &mut P<'_, '_>, d: &mut Data, random: &mut dyn Rng) {
    let (width, height, depth) = (d.width, d.height, d.depth);
    let Flags::SwampHut { spawned_witch, spawned_cat } = &mut d.flags else { return };
    pl.generate_box(1, 1, 1, 5, 1, 7, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(1, 4, 2, 5, 4, 7, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(2, 1, 0, 4, 1, 0, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(2, 2, 2, 3, 3, 2, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(1, 2, 3, 1, 3, 6, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(5, 2, 3, 5, 3, 6, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(2, 2, 7, 4, 3, 7, ds("minecraft:spruce_planks"), ds("minecraft:spruce_planks"), false);
    pl.generate_box(1, 0, 2, 1, 3, 2, ds("minecraft:oak_log"), ds("minecraft:oak_log"), false);
    pl.generate_box(5, 0, 2, 5, 3, 2, ds("minecraft:oak_log"), ds("minecraft:oak_log"), false);
    pl.generate_box(1, 0, 7, 1, 3, 7, ds("minecraft:oak_log"), ds("minecraft:oak_log"), false);
    pl.generate_box(5, 0, 7, 5, 3, 7, ds("minecraft:oak_log"), ds("minecraft:oak_log"), false);
    pl.place_block(ds("minecraft:oak_fence"), 2, 3, 2);
    pl.place_block(ds("minecraft:oak_fence"), 3, 3, 7);
    pl.place_block(ds("minecraft:air"), 1, 3, 4);
    pl.place_block(ds("minecraft:air"), 5, 3, 4);
    pl.place_block(ds("minecraft:air"), 5, 3, 5);
    pl.place_block(ds("minecraft:potted_red_mushroom"), 1, 3, 5);
    pl.place_block(ds("minecraft:crafting_table"), 3, 2, 6);
    pl.place_block(ds("minecraft:cauldron"), 4, 2, 6);
    pl.place_block(ds("minecraft:oak_fence"), 1, 2, 1);
    pl.place_block(ds("minecraft:oak_fence"), 5, 2, 1);
    let mut northStairs = with(ds("minecraft:spruce_stairs"), "facing", "north");
    let mut eastStairs = with(ds("minecraft:spruce_stairs"), "facing", "east");
    let mut westStairs = with(ds("minecraft:spruce_stairs"), "facing", "west");
    let mut southStairs = with(ds("minecraft:spruce_stairs"), "facing", "south");
    pl.generate_box(0, 4, 1, 6, 4, 1, northStairs, northStairs, false);
    pl.generate_box(0, 4, 2, 0, 4, 7, eastStairs, eastStairs, false);
    pl.generate_box(6, 4, 2, 6, 4, 7, westStairs, westStairs, false);
    pl.generate_box(0, 4, 8, 6, 4, 8, southStairs, southStairs, false);
    pl.place_block(with(northStairs, "shape", "outer_right"), 0, 4, 1);
    pl.place_block(with(northStairs, "shape", "outer_left"), 6, 4, 1);
    pl.place_block(with(southStairs, "shape", "outer_left"), 0, 4, 8);
    pl.place_block(with(southStairs, "shape", "outer_right"), 6, 4, 8);
    for z in (2..=7).step_by(5) {
        for x in (1..=5).step_by(4) {
            pl.fill_column_down(ds("minecraft:oak_log"), x, -1, z);
        }
    }
    if !*spawned_witch {
        let mut pos = pl.world_pos(2, 2, 5);
        if pl.chunk_bb.is_inside_pos(pos) {
            *spawned_witch = true;
            spawn_mob(pl, pos, "minecraft:witch");
        }
    }
    if !*spawned_cat {
        let pos = pl.world_pos(2, 2, 5);
        if pl.chunk_bb.is_inside_pos(pos) {
            *spawned_cat = true;
            spawn_mob(pl, pos, "minecraft:cat");
        }
    }
}

/// Piece from NBT (vanilla `ScatteredFeaturePiece(tag)` + subclasses).
pub fn load(ty: PieceType, c: &Compound) -> Option<Data> {
    let i = |k: &str| c.get(k).and_then(|t| t.as_i32()).unwrap_or(0);
    let b = |k: &str| c.get(k).and_then(|t| t.as_bool()).unwrap_or(false);
    let flags = match ty {
        PieceType::DesertPyramidPiece => Flags::DesertPyramid {
            has_placed_chest: [b("hasPlacedChest0"), b("hasPlacedChest1"), b("hasPlacedChest2"), b("hasPlacedChest3")],
            potential_suspicious_sand: Vec::new(),
            random_collapsed_roof: BlockPos::ZERO,
        },
        PieceType::JunglePyramidPiece => Flags::JungleTemple {
            placed_main_chest: b("placedMainChest"),
            placed_hidden_chest: b("placedHiddenChest"),
            placed_trap1: b("placedTrap1"),
            placed_trap2: b("placedTrap2"),
        },
        PieceType::SwamplandHut => Flags::SwampHut { spawned_witch: b("Witch"), spawned_cat: b("Cat") },
        _ => return None,
    };
    Some(Data { width: i("Width"), height: i("Height"), depth: i("Depth"), height_position: i("HPos"), flags })
}
