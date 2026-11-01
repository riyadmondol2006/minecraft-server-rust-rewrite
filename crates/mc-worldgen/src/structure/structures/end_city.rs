//! vanilla: `EndCityStructure` + `EndCityPieces`.

use std::sync::Arc;

use crate::structure::block;
use crate::structure::geom::{BlockPos, Rotation};
use crate::structure::piece::{PieceData, PieceType, StructurePiece};
use crate::structure::processor::Processor;
use crate::structure::rand::Rng;
use crate::structure::template::{PlaceSettings, TemplateExtra, TemplateManager, new_template_piece, template_data, transform};
use crate::structure::{GenCtx, GenerationStub, StubPieces};

/// vanilla: `EndCityPiece.makeSettings`.
pub fn make_settings(overwrite: bool, rotation: Rotation) -> PlaceSettings {
    let ignore = if overwrite {
        vec![block::block("minecraft:structure_block")]
    } else {
        vec![block::block("minecraft:structure_block"), block::block("minecraft:air")]
    };
    PlaceSettings {
        ignore_entities: true,
        processors: vec![Arc::new(Processor::BlockIgnore(ignore))],
        rotation,
        ..PlaceSettings::default()
    }
}

fn new_piece(tm: &TemplateManager, name: &str, pos: BlockPos, rotation: Rotation, overwrite: bool) -> StructurePiece {
    let loc = format!("minecraft:end_city/{name}");
    new_template_piece(
        PieceType::EndCityPiece,
        0,
        tm,
        &loc,
        name,
        make_settings(overwrite, rotation),
        pos,
        TemplateExtra::EndCity { overwrite },
    )
}

/// vanilla: `EndCityPieces.addPiece` (child placed relative to its parent).
fn add_piece(
    tm: &TemplateManager,
    parent: &StructurePiece,
    offset: BlockPos,
    name: &str,
    rotation: Rotation,
    overwrite: bool,
) -> StructurePiece {
    let pt = template_data(parent);
    let mut child = new_piece(tm, name, pt.template_position, rotation, overwrite);
    let ct = template_data(&child);
    // vanilla: `calculateConnectedPosition(parentSettings, offset, childSettings, ZERO)`
    let a = transform(offset, pt.settings.mirror, pt.settings.rotation, pt.settings.pivot);
    let b = transform(BlockPos::ZERO, ct.settings.mirror, ct.settings.rotation, ct.settings.pivot);
    let o = a.subtract(b);
    child.move_by(o.x, o.y, o.z);
    child
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gen {
    HouseTower,
    Tower,
    TowerBridge,
    FatTower,
}

struct Ctx<'t> {
    tm: &'t TemplateManager,
    ship_created: bool,
}

fn rot(p: &StructurePiece) -> Rotation {
    template_data(p).settings.rotation
}

/// Push a piece and return its index.
fn push(pieces: &mut Vec<StructurePiece>, p: StructurePiece) -> usize {
    pieces.push(p);
    pieces.len() - 1
}

/// vanilla: `SectionGenerator.generate` for each generator.
fn generate(
    c: &mut Ctx<'_>,
    g: Gen,
    gen_depth: i32,
    parent: &StructurePiece,
    offset: Option<BlockPos>,
    pieces: &mut Vec<StructurePiece>,
    r: &mut dyn Rng,
) -> bool {
    let tm = c.tm;
    let rotation = rot(parent);
    match g {
        Gen::HouseTower => {
            if gen_depth > 8 {
                return false;
            }
            let offset = offset.unwrap_or(BlockPos::ZERO);
            let last = push(pieces, add_piece(tm, parent, offset, "base_floor", rotation, true));
            let floors = r.next_int_bound(3);
            if floors == 0 {
                let p = add_piece(tm, &pieces[last], BlockPos::new(-1, 4, -1), "base_roof", rotation, true);
                pieces.push(p);
                return true;
            }
            if floors == 1 {
                let a = push(pieces, add_piece(tm, &pieces[last], BlockPos::new(-1, 0, -1), "second_floor_2", rotation, false));
                let b = push(pieces, add_piece(tm, &pieces[a], BlockPos::new(-1, 8, -1), "second_roof", rotation, false));
                let parent = pieces[b].clone();
                recursive_children(c, Gen::Tower, gen_depth + 1, &parent, None, pieces, r);
                return true;
            }
            if floors == 2 {
                let a = push(pieces, add_piece(tm, &pieces[last], BlockPos::new(-1, 0, -1), "second_floor_2", rotation, false));
                let b = push(pieces, add_piece(tm, &pieces[a], BlockPos::new(-1, 4, -1), "third_floor_2", rotation, false));
                let d = push(pieces, add_piece(tm, &pieces[b], BlockPos::new(-1, 8, -1), "third_roof", rotation, true));
                let parent = pieces[d].clone();
                recursive_children(c, Gen::Tower, gen_depth + 1, &parent, None, pieces, r);
                return true;
            }
            true
        }
        Gen::Tower => {
            let ox = 3 + r.next_int_bound(2);
            let oz = 3 + r.next_int_bound(2);
            let base = push(pieces, add_piece(tm, parent, BlockPos::new(ox, -3, oz), "tower_base", rotation, true));
            let mut last = push(pieces, add_piece(tm, &pieces[base], BlockPos::new(0, 7, 0), "tower_piece", rotation, true));
            let mut bridge: Option<usize> = if r.next_int_bound(3) == 0 { Some(last) } else { None };
            let height = 1 + r.next_int_bound(3);
            for i in 0..height {
                last = push(pieces, add_piece(tm, &pieces[last], BlockPos::new(0, 4, 0), "tower_piece", rotation, true));
                if i < height - 1 && r.next_bool() {
                    bridge = Some(last);
                }
            }
            if let Some(bi) = bridge {
                for (brot, bpos) in [
                    (Rotation::None, BlockPos::new(1, -1, 0)),
                    (Rotation::Clockwise90, BlockPos::new(6, -1, 1)),
                    (Rotation::CounterClockwise90, BlockPos::new(0, -1, 5)),
                    (Rotation::Clockwise180, BlockPos::new(5, -1, 6)),
                ] {
                    if r.next_bool() {
                        let s = push(pieces, add_piece(tm, &pieces[bi], bpos, "bridge_end", rotation.rotated(brot), true));
                        let parent = pieces[s].clone();
                        recursive_children(c, Gen::TowerBridge, gen_depth + 1, &parent, None, pieces, r);
                    }
                }
                let p = add_piece(tm, &pieces[last], BlockPos::new(-1, 4, -1), "tower_top", rotation, true);
                pieces.push(p);
                return true;
            }
            if gen_depth == 7 {
                let p = add_piece(tm, &pieces[last], BlockPos::new(-1, 4, -1), "tower_top", rotation, true);
                pieces.push(p);
                return true;
            }
            let parent = pieces[last].clone();
            recursive_children(c, Gen::FatTower, gen_depth + 1, &parent, None, pieces, r)
        }
        Gen::TowerBridge => {
            let length = r.next_int_bound(4) + 1;
            let mut last = push(pieces, add_piece(tm, parent, BlockPos::new(0, 0, -4), "bridge_piece", rotation, true));
            pieces[last].gen_depth = -1;
            let mut next_y = 0;
            for _ in 0..length {
                if r.next_bool() {
                    last = push(pieces, add_piece(tm, &pieces[last], BlockPos::new(0, next_y, -4), "bridge_piece", rotation, true));
                    next_y = 0;
                } else {
                    if r.next_bool() {
                        last =
                            push(pieces, add_piece(tm, &pieces[last], BlockPos::new(0, next_y, -4), "bridge_steep_stairs", rotation, true));
                    } else {
                        last = push(
                            pieces,
                            add_piece(tm, &pieces[last], BlockPos::new(0, next_y, -8), "bridge_gentle_stairs", rotation, true),
                        );
                    }
                    next_y = 4;
                }
            }
            if c.ship_created || r.next_int_bound(10 - gen_depth) != 0 {
                let parent = pieces[last].clone();
                if !recursive_children(c, Gen::HouseTower, gen_depth + 1, &parent, Some(BlockPos::new(-3, next_y + 1, -11)), pieces, r) {
                    return false;
                }
            } else {
                let ox = -8 + r.next_int_bound(8);
                let oz = -70 + r.next_int_bound(10);
                let p = add_piece(tm, &pieces[last], BlockPos::new(ox, next_y, oz), "ship", rotation, true);
                pieces.push(p);
                c.ship_created = true;
            }
            let i = push(
                pieces,
                add_piece(tm, &pieces[last], BlockPos::new(4, next_y, 0), "bridge_end", rotation.rotated(Rotation::Clockwise180), true),
            );
            pieces[i].gen_depth = -1;
            true
        }
        Gen::FatTower => {
            let base = push(pieces, add_piece(tm, parent, BlockPos::new(-3, 4, -3), "fat_tower_base", rotation, true));
            let mut last = push(pieces, add_piece(tm, &pieces[base], BlockPos::new(0, 4, 0), "fat_tower_middle", rotation, true));
            let mut i = 0;
            while i < 2 && r.next_int_bound(3) != 0 {
                last = push(pieces, add_piece(tm, &pieces[last], BlockPos::new(0, 8, 0), "fat_tower_middle", rotation, true));
                for (brot, bpos) in [
                    (Rotation::None, BlockPos::new(4, -1, 0)),
                    (Rotation::Clockwise90, BlockPos::new(12, -1, 4)),
                    (Rotation::CounterClockwise90, BlockPos::new(0, -1, 8)),
                    (Rotation::Clockwise180, BlockPos::new(8, -1, 12)),
                ] {
                    if r.next_bool() {
                        let s = push(pieces, add_piece(tm, &pieces[last], bpos, "bridge_end", rotation.rotated(brot), true));
                        let parent = pieces[s].clone();
                        recursive_children(c, Gen::TowerBridge, gen_depth + 1, &parent, None, pieces, r);
                    }
                }
                i += 1;
            }
            let p = add_piece(tm, &pieces[last], BlockPos::new(-2, 8, -2), "fat_tower_top", rotation, true);
            pieces.push(p);
            true
        }
    }
}

/// vanilla: `EndCityPieces.recursiveChildren`.
fn recursive_children(
    c: &mut Ctx<'_>,
    g: Gen,
    gen_depth: i32,
    parent: &StructurePiece,
    offset: Option<BlockPos>,
    pieces: &mut Vec<StructurePiece>,
    r: &mut dyn Rng,
) -> bool {
    if gen_depth > 8 {
        return false;
    }
    let mut children = Vec::new();
    if generate(c, g, gen_depth, parent, offset, &mut children, r) {
        let mut collision = false;
        let tag = r.next_int();
        for child in children.iter_mut() {
            child.gen_depth = tag;
            if let Some(cp) = pieces.iter().find(|p| p.frame.bb.intersects(&child.frame.bb))
                && cp.gen_depth != parent.gen_depth
            {
                collision = true;
                break;
            }
        }
        if !collision {
            pieces.extend(children);
            return true;
        }
    }
    false
}

/// vanilla: `EndCityStructure.findGenerationPoint` + `EndCityPieces.startHouseTower`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    let bx = ctx.block_x(7);
    let bz = ctx.block_z(7);
    if !ctx.could_valid_biome_exist_in_terrain_column(bx, bz) {
        return None;
    }
    let rotation = Rotation::random(&mut ctx.random);
    let start = ctx.lowest_y_in_5by5(bx, bz, rotation);
    if start.y < 60 {
        return None;
    }
    Some(GenerationStub {
        position: start,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let tm = &ctx.g.reg.templates;
            let mut c = Ctx { tm, ship_created: false };
            let mut pieces = Vec::new();
            let base = push(&mut pieces, new_piece(tm, "base_floor", start, rotation, true));
            let p = add_piece(tm, &pieces[base], BlockPos::new(-1, 0, -1), "second_floor_1", rotation, false);
            let a = push(&mut pieces, p);
            let p = add_piece(tm, &pieces[a], BlockPos::new(-1, 4, -1), "third_floor_1", rotation, false);
            let b = push(&mut pieces, p);
            let p = add_piece(tm, &pieces[b], BlockPos::new(-1, 8, -1), "third_roof", rotation, true);
            let d = push(&mut pieces, p);
            let parent = pieces[d].clone();
            recursive_children(&mut c, Gen::Tower, 1, &parent, None, &mut pieces, &mut ctx.random);
            pieces
        })),
    })
}

#[allow(dead_code)]
fn _unused(_: PieceData) {}

/// vanilla: `EndCityPiece.handleDataMarker` (chests below `Chest*`, `Sentry*` shulkers,
/// `Elytra` item frames; entity NBT is recorded minimally).
pub fn handle_data_marker(
    t: &crate::structure::template::TemplatePiece,
    marker: &str,
    pos: crate::structure::geom::BlockPos,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn crate::structure::rand::Rng,
    chunk_bb: crate::structure::geom::BoundingBox,
) {
    use crate::structure::nbt::put;
    if marker.starts_with("Chest") {
        let chest = pos.below();
        if chunk_bb.is_inside_pos(chest) {
            crate::structure::place::set_block_entity_loot_table(level, random, chest, "minecraft:chests/end_city_treasure");
        }
        return;
    }
    if !chunk_bb.is_inside_pos(pos) {
        return;
    }
    let mut e = mc_nbt::Compound::new();
    if marker.starts_with("Sentry") {
        put(&mut e, "id", "minecraft:shulker");
        e.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5])));
    } else if marker.starts_with("Elytra") {
        let facing = t.settings.rotation.rotate(crate::structure::geom::Direction::South);
        put(&mut e, "id", "minecraft:item_frame");
        e.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5])));
        e.insert("block_pos".into(), mc_nbt::Tag::IntArray(vec![pos.x, pos.y, pos.z]));
        put(&mut e, "Facing", facing.data_3d() as i8);
        let mut item = mc_nbt::Compound::new();
        put(&mut item, "id", "minecraft:elytra");
        put(&mut item, "count", 1);
        e.insert("Item".into(), mc_nbt::Tag::Compound(item));
    } else {
        return;
    }
    level.add_entity(e);
}
