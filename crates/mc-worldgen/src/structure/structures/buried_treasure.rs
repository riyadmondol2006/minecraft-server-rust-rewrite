//! vanilla: `BuriedTreasureStructure` + `BuriedTreasurePieces`.

use crate::structure::block;
use crate::structure::geom::{BlockPos, BoundingBox, Direction};
use crate::structure::level::StructureLevel;
use crate::structure::piece::{Frame, PieceData, PieceType, StructurePiece, create_chest_at};
use crate::structure::rand::Rng;
use crate::structure::{GenCtx, GenerationStub, Heightmap, StubPieces};

/// vanilla: `BuriedTreasureStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    if !ctx.could_valid_biome_exist_on_top_of_chunk_center() {
        return None;
    }
    let pos = ctx.top_of_chunk_center(Heightmap::OceanFloorWg);
    let offset = BlockPos::new(ctx.block_x(9), 90, ctx.block_z(9));
    Some(GenerationStub {
        position: pos,
        pieces: StubPieces::Built(vec![StructurePiece {
            ty: PieceType::BuriedTreasurePiece,
            frame: Frame::new(BoundingBox::at(offset), None),
            gen_depth: 0,
            data: PieceData::BuriedTreasure,
        }]),
    })
}

fn is_liquid(s: mc_data::BlockState) -> bool {
    block::is(s, "minecraft:water") || block::is(s, "minecraft:lava")
}

/// vanilla: `BuriedTreasurePiece.postProcess`.
pub fn post_process(p: &mut StructurePiece, level: &mut dyn StructureLevel, random: &mut dyn Rng, chunk_bb: BoundingBox) {
    let bb = p.frame.bb;
    let y = level.height_at(Heightmap::OceanFloorWg, bb.min_x, bb.min_z);
    let mut pos = BlockPos::new(bb.min_x, y, bb.min_z);
    while pos.y > level.min_y() {
        let current = level.block_state(pos);
        let below = level.block_state(pos.below());
        let n = below.block().name();
        if matches!(n, "minecraft:sandstone" | "minecraft:stone" | "minecraft:andesite" | "minecraft:granite" | "minecraft:diorite") {
            let soft = if current.is_air() || is_liquid(current) { block::default_state("minecraft:sand") } else { current };
            for d in Direction::ALL {
                let rel = pos.relative(d);
                let rs = level.block_state(rel);
                if rs.is_air() || is_liquid(rs) {
                    let brs = level.block_state(rel.below());
                    if (brs.is_air() || is_liquid(brs)) && d != Direction::Up {
                        level.set_block(rel, below, 3);
                    } else {
                        level.set_block(rel, soft, 3);
                    }
                }
            }
            p.frame.bb = BoundingBox::at(pos);
            create_chest_at(level, chunk_bb, random, pos, "minecraft:chests/buried_treasure", None);
            return;
        }
        pos = pos.below();
    }
}
