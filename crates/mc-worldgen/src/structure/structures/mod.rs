//! The hand-written (non-jigsaw) structure types.

pub mod buried_treasure;
pub mod end_city;
pub mod fortress;
pub mod igloo;
pub mod mansion;
pub mod mineshaft;
pub mod monument;
pub mod nether_fossil;
pub mod ocean_ruin;
pub mod ruined_portal;
pub mod scattered;
pub mod shipwreck;
pub mod stronghold;

use crate::structure::StructureGenerator;
use crate::structure::geom::{BlockPos, BoundingBox};
use crate::structure::level::StructureLevel;
use crate::structure::piece::{PieceData, StructurePiece};
use crate::structure::place::template_post_process as base_post_process;
use crate::structure::rand::Rng;
use crate::structure::template::TemplateExtra;

/// `postProcess` of the template-based hand-written pieces (vanilla `TemplateStructurePiece`
/// subclasses), each wrapping the shared template placement.
pub fn template_post_process(
    p: &mut StructurePiece,
    g: &StructureGenerator,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
    reference: BlockPos,
) {
    let StructurePiece { frame, data, .. } = p;
    let PieceData::Template(t) = data else { return };
    let bb = &mut frame.bb;
    match &t.extra {
        TemplateExtra::Igloo => igloo::post_process(t, bb, level, random, chunk_bb, reference),
        TemplateExtra::Shipwreck { .. } => shipwreck::post_process(t, bb, level, random, chunk_bb, reference),
        TemplateExtra::OceanRuin { .. } => ocean_ruin::post_process(t, bb, level, random, chunk_bb, reference),
        TemplateExtra::NetherFossil => nether_fossil::post_process(t, bb, level, random, chunk_bb, reference),
        TemplateExtra::RuinedPortal(_) => ruined_portal::post_process(t, bb, g, level, random, chunk_bb, reference),
        TemplateExtra::EndCity { .. } | TemplateExtra::Mansion => base_post_process(t, bb, level, random, chunk_bb, reference),
    }
}
