//! vanilla: `IglooStructure` + `IglooPieces`.

use std::sync::Arc;

use crate::structure::geom::{BlockPos, Mirror, Rotation};
use crate::structure::piece::PieceType;
use crate::structure::processor::Processor;
use crate::structure::rand::Rng;
use crate::structure::template::{LiquidSettings, PlaceSettings, TemplateExtra, new_template_piece};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StubPieces};

pub const TOP: &str = "minecraft:igloo/top";
pub const MIDDLE: &str = "minecraft:igloo/middle";
pub const BOTTOM: &str = "minecraft:igloo/bottom";

/// (pivot, offset) per template.
pub fn pivot_offset(loc: &str) -> (BlockPos, BlockPos) {
    match loc {
        MIDDLE => (BlockPos::new(1, 3, 1), BlockPos::new(2, -3, 4)),
        BOTTOM => (BlockPos::new(3, 6, 7), BlockPos::new(0, -3, -2)),
        _ => (BlockPos::new(3, 5, 5), BlockPos::ZERO),
    }
}

/// vanilla: `IglooPiece.makeSettings`.
pub fn make_settings(rotation: Rotation, loc: &str) -> PlaceSettings {
    PlaceSettings {
        rotation,
        mirror: Mirror::None,
        pivot: pivot_offset(loc).0,
        processors: vec![Arc::new(Processor::BlockIgnore(vec![crate::structure::block::block("minecraft:structure_block")]))],
        liquid: LiquidSettings::IgnoreWaterlogging,
        ..PlaceSettings::default()
    }
}

/// vanilla: `IglooStructure.findGenerationPoint` + `IglooPieces.addPieces`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    if !ctx.could_valid_biome_exist_on_top_of_chunk_center() {
        return None;
    }
    let pos = ctx.top_of_chunk_center(Heightmap::WorldSurfaceWg);
    let (cx, cz) = (ctx.min_block_x(), ctx.min_block_z());
    Some(GenerationStub {
        position: pos,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let tm = &ctx.g.reg.templates;
            let start = BlockPos::new(cx, 90, cz);
            let rotation = Rotation::random(&mut ctx.random);
            let mut pieces = Vec::new();
            let mut add = |loc: &str, depth: i32| {
                let off = pivot_offset(loc).1;
                let p = start.add(off).offset(0, -depth, 0);
                pieces.push(new_template_piece(PieceType::Igloo, 0, tm, loc, loc, make_settings(rotation, loc), p, TemplateExtra::Igloo));
            };
            if ctx.random.next_double() < 0.5 {
                let depth = ctx.random.next_int_bound(8) + 4;
                add(BOTTOM, depth * 3);
                for i in 0..depth - 1 {
                    add(MIDDLE, i * 3);
                }
            }
            add(TOP, 0);
            pieces
        })),
    })
}

/// vanilla: `IglooPiece.postProcess` (the template follows the surface at its entrance).
pub fn post_process(
    t: &mut crate::structure::template::TemplatePiece,
    bb: &mut crate::structure::geom::BoundingBox,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: crate::structure::geom::BoundingBox,
    reference: BlockPos,
) {
    use crate::structure::template::transform;
    let loc = t.template_name.clone();
    let settings = make_settings(t.settings.rotation, &loc);
    let offset = pivot_offset(&loc).1;
    let entrance =
        t.template_position.add(transform(BlockPos::new(3 - offset.x, 0, -offset.z), settings.mirror, settings.rotation, settings.pivot));
    let height = level.height_at(Heightmap::WorldSurfaceWg, entrance.x, entrance.z);
    let old = t.template_position;
    t.template_position = t.template_position.offset(0, height - 90 - 1, 0);
    crate::structure::place::template_post_process(t, bb, level, random, chunk_bb, reference);
    if loc == TOP {
        let trapdoor = t.template_position.add(transform(BlockPos::new(3, 0, 5), settings.mirror, settings.rotation, settings.pivot));
        let below = level.block_state(trapdoor.below());
        if !below.is_air() && !crate::structure::block::is(below, "minecraft:ladder") {
            level.set_block(trapdoor, crate::structure::block::default_state("minecraft:snow_block"), 3);
        }
    }
    t.template_position = old;
}

/// vanilla: `IglooPiece.handleDataMarker`.
pub fn handle_data_marker(
    marker: &str,
    pos: BlockPos,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    _chunk_bb: crate::structure::geom::BoundingBox,
) {
    if marker != "chest" {
        return;
    }
    level.set_block(pos, mc_data::BlockState::AIR, 3);
    let below = pos.below();
    if matches!(
        crate::structure::level::block_entity_type(level.block_state(below)),
        Some("minecraft:chest") | Some("minecraft:trapped_chest")
    ) && level.block_entity(below).is_some()
    {
        let seed = random.next_long();
        crate::structure::piece::set_loot_table(level, below, "minecraft:chests/igloo_chest", seed);
    }
}
