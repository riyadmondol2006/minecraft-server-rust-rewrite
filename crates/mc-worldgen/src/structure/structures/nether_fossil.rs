//! vanilla: `NetherFossilStructure` + `NetherFossilPieces`.

use std::sync::Arc;

use crate::structure::block;
use crate::structure::data::HeightProvider;
use crate::structure::geom::{BlockPos, Direction, Mirror, Rotation};
use crate::structure::piece::PieceType;
use crate::structure::processor::Processor;
use crate::structure::rand::Rng;
use crate::structure::template::{PlaceSettings, TemplateExtra, new_template_piece};
use crate::structure::{GenCtx, GenerationStub, StubPieces};

/// vanilla: `NetherFossilPiece.makeSettings`.
pub fn make_settings(rotation: Rotation) -> PlaceSettings {
    PlaceSettings {
        rotation,
        mirror: Mirror::None,
        processors: vec![Arc::new(Processor::BlockIgnore(vec![block::block("minecraft:structure_block"), block::block("minecraft:air")]))],
        ..PlaceSettings::default()
    }
}

/// vanilla: `NetherFossilStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>, height: HeightProvider) -> Option<GenerationStub<'s>> {
    let bx = ctx.min_block_x() + ctx.random.next_int_bound(16);
    let bz = ctx.min_block_z() + ctx.random.next_int_bound(16);
    let sea = ctx.g.sea_level();
    let gc = ctx.g.gen_context();
    let mut y = height.sample(&mut ctx.random, &gc);
    let (col_min, col) = ctx.g.base_column(bx, bz);
    let get = |y: i32| -> mc_data::BlockState {
        let i = y - col_min;
        if i < 0 || i as usize >= col.len() { mc_data::BlockState::AIR } else { col[i as usize] }
    };
    while y > sea {
        let current = get(y);
        y -= 1;
        let below = get(y);
        if current.is_air()
            && (block::is(below, "minecraft:soul_sand") || block::face_sturdy_at(below, Direction::Up, BlockPos::new(bx, y, bz)))
        {
            break;
        }
    }
    if y <= sea {
        return None;
    }
    let position = BlockPos::new(bx, y, bz);
    Some(GenerationStub {
        position,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let rotation = Rotation::random(&mut ctx.random);
            let idx = ctx.random.next_int_bound(14) + 1;
            let name = format!("minecraft:nether_fossils/fossil_{idx}");
            let tm = &ctx.g.reg.templates;
            vec![new_template_piece(
                PieceType::NetherFossil,
                0,
                tm,
                &name,
                &name,
                make_settings(rotation),
                position,
                TemplateExtra::NetherFossil,
            )]
        })),
    })
}

/// vanilla: `NetherFossilPiece.postProcess` (the writable box grows to the whole fossil) +
/// `placeDriedGhast`.
pub fn post_process(
    t: &mut crate::structure::template::TemplatePiece,
    bb: &mut crate::structure::geom::BoundingBox,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: crate::structure::geom::BoundingBox,
    reference: BlockPos,
) {
    let fossil = t.template.bounding_box(&t.settings, t.template_position);
    let chunk_bb = crate::structure::geom::BoundingBox::encapsulating(&chunk_bb, &fossil);
    crate::structure::place::template_post_process(t, bb, level, random, chunk_bb, reference);
    let c = fossil.center();
    let mut r = crate::structure::rand::legacy(level.seed()).fork_positional().at(c.x, c.y, c.z);
    if r.next_float() < 0.5 {
        let x = fossil.min_x + r.next_int_bound(fossil.x_span());
        let y = fossil.min_y;
        let z = fossil.min_z + r.next_int_bound(fossil.z_span());
        let p = BlockPos::new(x, y, z);
        if level.block_state(p).is_air() && chunk_bb.is_inside_pos(p) {
            let ghast = block::rotate(block::default_state("minecraft:dried_ghast"), Rotation::random(&mut r));
            level.set_block(p, ghast, 2);
        }
    }
}
