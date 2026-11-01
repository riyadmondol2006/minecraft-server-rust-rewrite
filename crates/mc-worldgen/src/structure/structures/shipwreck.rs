//! vanilla: `ShipwreckStructure` + `ShipwreckPieces`.

use std::sync::Arc;

use crate::structure::geom::{BlockPos, Mirror, Rotation};
use crate::structure::piece::{PieceData, PieceType};
use crate::structure::processor::Processor;
use crate::structure::rand::Rng;
use crate::structure::template::{PlaceSettings, TemplateExtra, new_template_piece};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StubPieces};

const BEACHED: [&str; 11] = [
    "with_mast",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];
const OCEAN: [&str; 20] = [
    "with_mast",
    "upsidedown_full",
    "upsidedown_fronthalf",
    "upsidedown_backhalf",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "upsidedown_full_degraded",
    "upsidedown_fronthalf_degraded",
    "upsidedown_backhalf_degraded",
    "sideways_full_degraded",
    "sideways_fronthalf_degraded",
    "sideways_backhalf_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];

/// vanilla: `ShipwreckPiece.makeSettings`.
pub fn make_settings(rotation: Rotation) -> PlaceSettings {
    let b = crate::structure::block::block;
    PlaceSettings {
        rotation,
        mirror: Mirror::None,
        pivot: BlockPos::new(4, 0, 15),
        processors: vec![Arc::new(Processor::BlockIgnore(vec![b("minecraft:structure_block"), b("minecraft:air")]))],
        ..PlaceSettings::default()
    }
}

/// vanilla: `ShipwreckPiece.isTooBigToFitInWorldGenRegion`.
pub fn too_big(size: [i32; 3]) -> bool {
    size[0] > 32 || size[1] > 32
}

/// vanilla: `ShipwreckStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>, beached: bool) -> Option<GenerationStub<'s>> {
    let hm = if beached { Heightmap::WorldSurfaceWg } else { Heightmap::OceanFloorWg };
    if !ctx.could_valid_biome_exist_on_top_of_chunk_center() {
        return None;
    }
    let pos = ctx.top_of_chunk_center(hm);
    let (cx, cz) = (ctx.min_block_x(), ctx.min_block_z());
    Some(GenerationStub {
        position: pos,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let rotation = Rotation::random(&mut ctx.random);
            let offset = BlockPos::new(cx, 90, cz);
            let list: &[&str] = if beached { &BEACHED } else { &OCEAN };
            let name = format!("minecraft:shipwreck/{}", list[ctx.random.next_int_bound(list.len() as i32) as usize]);
            let tm = &ctx.g.reg.templates;
            let mut piece = new_template_piece(
                PieceType::ShipwreckPiece,
                0,
                tm,
                &name,
                &name,
                make_settings(rotation),
                offset,
                TemplateExtra::Shipwreck { beached, height_adjusted: false },
            );
            let PieceData::Template(t) = &piece.data else { unreachable!() };
            let size = t.template.size;
            if too_big(size) {
                let bb = piece.frame.bb;
                let height = if beached {
                    let min_y = ctx.lowest_y_at(bb.min_x, bb.min_z, bb.x_span(), bb.z_span());
                    min_y - size[1] / 2 - ctx.random.next_int_bound(3)
                } else {
                    ctx.mean_first_occupied_height(bb.min_x, bb.x_span(), bb.min_z, bb.z_span())
                };
                adjust_position_height(&mut piece, height);
            }
            vec![piece]
        })),
    })
}

/// vanilla: `ShipwreckPiece.adjustPositionHeight` (the bounding box is recomputed at placement).
pub fn adjust_position_height(p: &mut crate::structure::piece::StructurePiece, new_height: i32) {
    if let PieceData::Template(t) = &mut p.data {
        if let crate::structure::template::TemplateExtra::Shipwreck { height_adjusted, .. } = &mut t.extra {
            *height_adjusted = true;
        }
        t.template_position = BlockPos::new(t.template_position.x, new_height, t.template_position.z);
    }
}

/// vanilla: `ShipwreckPiece.postProcess` (height from the heightmaps under the template unless
/// already adjusted at generation).
pub fn post_process(
    t: &mut crate::structure::template::TemplatePiece,
    bb: &mut crate::structure::geom::BoundingBox,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: crate::structure::geom::BoundingBox,
    reference: BlockPos,
) {
    let TemplateExtra::Shipwreck { beached, height_adjusted } = t.extra else { return };
    let size = t.template.size;
    if !height_adjusted && !too_big(size) {
        let hm = if beached { Heightmap::WorldSurfaceWg } else { Heightmap::OceanFloorWg };
        let tp = t.template_position;
        let mut min_y = level.max_y() + 1;
        let mut sum = 0i32;
        let base = size[0] * size[2];
        let mean = if base == 0 {
            level.height_at(hm, tp.x, tp.z)
        } else {
            for z in tp.z..=tp.z + size[2] - 1 {
                for x in tp.x..=tp.x + size[0] - 1 {
                    let h = level.height_at(hm, x, z);
                    sum = sum.wrapping_add(h);
                    min_y = min_y.min(h);
                }
            }
            sum / base
        };
        let new_height = if beached { min_y - size[1] / 2 - random.next_int_bound(3) } else { mean };
        t.extra = TemplateExtra::Shipwreck { beached, height_adjusted: true };
        t.template_position = BlockPos::new(tp.x, new_height, tp.z);
    }
    crate::structure::place::template_post_process(t, bb, level, random, chunk_bb, reference);
}

/// vanilla: `ShipwreckPiece.handleDataMarker` (`MARKERS_TO_LOOT`).
pub fn handle_data_marker(
    marker: &str,
    pos: BlockPos,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    _chunk_bb: crate::structure::geom::BoundingBox,
) {
    let loot = match marker {
        "map_chest" => "minecraft:chests/shipwreck_map",
        "treasure_chest" => "minecraft:chests/shipwreck_treasure",
        "supply_chest" => "minecraft:chests/shipwreck_supply",
        _ => return,
    };
    crate::structure::place::set_block_entity_loot_table(level, random, pos.below(), loot);
}
