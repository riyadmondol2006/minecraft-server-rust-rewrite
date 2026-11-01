//! vanilla: `OceanRuinStructure` + `OceanRuinPieces`.

use std::sync::Arc;

use serde_json::Value;

use crate::density::DfError;
use crate::density::parse::PResult;
use crate::structure::block;
use crate::structure::data;
use crate::structure::geom::{BlockPos, BoundingBox, Mirror, Rotation};
use crate::structure::piece::{PieceType, StructurePiece};
use crate::structure::processor::{BeModifier, IntProvider, PosRuleTest, Processor, ProcessorRule, RuleTest};
use crate::structure::rand::{Rng, mth_next_int};
use crate::structure::template::{PlaceSettings, TemplateExtra, TemplateManager, new_template_piece, transform};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StubPieces};

/// vanilla: `OceanRuinStructure` codec fields.
#[derive(Clone, Copy, Debug)]
pub struct OceanRuinConfig {
    pub warm: bool,
    pub large_probability: f32,
    pub cluster_probability: f32,
}

impl OceanRuinConfig {
    pub fn parse(v: &Value) -> PResult<OceanRuinConfig> {
        let warm = match data::get_str(v, "biome_temp")? {
            "warm" => true,
            "cold" => false,
            o => return Err(DfError(format!("unknown biome_temp {o}"))),
        };
        Ok(OceanRuinConfig {
            warm,
            large_probability: data::get_f32(v, "large_probability")?,
            cluster_probability: data::get_f32(v, "cluster_probability")?,
        })
    }
}

fn names(prefix: &str, ids: &[i32]) -> Vec<String> {
    ids.iter().map(|i| format!("minecraft:underwater_ruin/{prefix}_{i}")).collect()
}

/// vanilla: `OceanRuinPieces.archyRuleProcessor` (capped at 5 suspicious blocks).
fn archy_processor(warm: bool) -> Processor {
    let (cand, repl, loot) = if warm {
        ("minecraft:sand", "minecraft:suspicious_sand", "minecraft:archaeology/ocean_ruin_warm")
    } else {
        ("minecraft:gravel", "minecraft:suspicious_gravel", "minecraft:archaeology/ocean_ruin_cold")
    };
    Processor::Capped {
        delegate: Box::new(Processor::Rule(vec![ProcessorRule {
            input: RuleTest::BlockMatch(block::block(cand)),
            location: RuleTest::AlwaysTrue,
            position: PosRuleTest::AlwaysTrue,
            output: block::default_state(repl),
            modifier: BeModifier::AppendLoot(loot.to_string()),
        }])),
        limit: IntProvider::Constant(5),
    }
}

/// vanilla: `OceanRuinPiece.makeSettings`.
pub fn make_settings(rotation: Rotation, integrity: f32, warm: bool) -> PlaceSettings {
    PlaceSettings {
        rotation,
        mirror: Mirror::None,
        processors: vec![
            Arc::new(Processor::BlockRot { rottable: None, integrity }),
            Arc::new(Processor::BlockIgnore(vec![block::block("minecraft:structure_block"), block::block("minecraft:air")])),
            Arc::new(archy_processor(warm)),
        ],
        ..PlaceSettings::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn piece(tm: &TemplateManager, loc: &str, pos: BlockPos, rotation: Rotation, integrity: f32, warm: bool, is_large: bool) -> StructurePiece {
    new_template_piece(
        PieceType::OceanRuin,
        0,
        tm,
        loc,
        loc,
        make_settings(rotation, integrity, warm),
        pos,
        TemplateExtra::OceanRuin { biome_temp_warm: warm, integrity, is_large },
    )
}

/// vanilla: `OceanRuinPieces.addPiece`.
#[allow(clippy::too_many_arguments)]
fn add_piece(
    tm: &TemplateManager,
    pos: BlockPos,
    rotation: Rotation,
    out: &mut Vec<StructurePiece>,
    r: &mut dyn Rng,
    warm: bool,
    is_large: bool,
    integrity: f32,
) {
    if warm {
        let list = if is_large { names("big_warm", &[4, 5, 6, 7]) } else { names("warm", &[1, 2, 3, 4, 5, 6, 7, 8]) };
        let loc = &list[r.next_int_bound(list.len() as i32) as usize];
        out.push(piece(tm, loc, pos, rotation, integrity, warm, is_large));
    } else {
        let big = [1, 2, 3, 8];
        let small = [1, 2, 3, 4, 5, 6, 7, 8];
        let (bricks, cracked, mossy) = if is_large {
            (names("big_brick", &big), names("big_cracked", &big), names("big_mossy", &big))
        } else {
            (names("brick", &small), names("cracked", &small), names("mossy", &small))
        };
        let idx = r.next_int_bound(bricks.len() as i32) as usize;
        out.push(piece(tm, &bricks[idx], pos, rotation, integrity, warm, is_large));
        out.push(piece(tm, &cracked[idx], pos, rotation, 0.7, warm, is_large));
        out.push(piece(tm, &mossy[idx], pos, rotation, 0.5, warm, is_large));
    }
}

/// vanilla: `OceanRuinPieces.allPositions`.
fn all_positions(r: &mut dyn Rng, o: BlockPos) -> Vec<BlockPos> {
    let mut v = Vec::new();
    let mut n = |a: i32, b: i32| mth_next_int(r, a, b);
    let a = -16 + n(1, 8);
    let b = 16 + n(1, 7);
    v.push(o.offset(a, 0, b));
    let a = -16 + n(1, 8);
    let b = n(1, 7);
    v.push(o.offset(a, 0, b));
    let a = -16 + n(1, 8);
    let b = -16 + n(4, 8);
    v.push(o.offset(a, 0, b));
    let a = n(1, 7);
    let b = 16 + n(1, 7);
    v.push(o.offset(a, 0, b));
    let a = n(1, 7);
    let b = -16 + n(4, 6);
    v.push(o.offset(a, 0, b));
    let a = 16 + n(1, 7);
    let b = 16 + n(3, 8);
    v.push(o.offset(a, 0, b));
    let a = 16 + n(1, 7);
    let b = n(1, 7);
    v.push(o.offset(a, 0, b));
    let a = 16 + n(1, 7);
    let b = -16 + n(4, 8);
    v.push(o.offset(a, 0, b));
    v
}

/// vanilla: `OceanRuinStructure.findGenerationPoint` + `OceanRuinPieces.addPieces`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>, c: OceanRuinConfig) -> Option<GenerationStub<'s>> {
    if !ctx.could_valid_biome_exist_on_top_of_chunk_center() {
        return None;
    }
    let pos = ctx.top_of_chunk_center(Heightmap::OceanFloorWg);
    let (cx, cz) = (ctx.min_block_x(), ctx.min_block_z());
    Some(GenerationStub {
        position: pos,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let tm = &ctx.g.reg.templates;
            let r = &mut ctx.random;
            let position = BlockPos::new(cx, 90, cz);
            let rotation = Rotation::random(r);
            let mut out = Vec::new();
            let is_large = r.next_float() <= c.large_probability;
            let integrity = if is_large { 0.9 } else { 0.8 };
            add_piece(tm, position, rotation, &mut out, r, c.warm, is_large, integrity);
            if is_large && r.next_float() <= c.cluster_probability {
                // vanilla: `addClusterRuins`
                let parent = BlockPos::new(position.x, 90, position.z);
                let corner = transform(BlockPos::new(15, 0, 15), Mirror::None, rotation, BlockPos::ZERO).add(parent);
                let parent_bb = BoundingBox::from_corners(parent, corner);
                let bottom_left = BlockPos::new(parent.x.min(corner.x), parent.y, parent.z.min(corner.z));
                let mut positions = all_positions(r, bottom_left);
                let ruins = mth_next_int(r, 4, 8);
                for _ in 0..ruins {
                    if !positions.is_empty() {
                        let idx = r.next_int_bound(positions.len() as i32) as usize;
                        let p = positions.remove(idx);
                        let next_rot = Rotation::random(r);
                        let next_corner = transform(BlockPos::new(5, 0, 6), Mirror::None, next_rot, BlockPos::ZERO).add(p);
                        let next_bb = BoundingBox::from_corners(p, next_corner);
                        if !next_bb.intersects(&parent_bb) {
                            add_piece(tm, p, next_rot, &mut out, r, c.warm, false, 0.8);
                        }
                    }
                }
            }
            out
        })),
    })
}

/// vanilla: `OceanRuinPiece.postProcess` (template moved onto the ocean floor).
pub fn post_process(
    t: &mut crate::structure::template::TemplatePiece,
    bb: &mut BoundingBox,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
    reference: BlockPos,
) {
    let tp = t.template_position;
    let height = level.height_at(Heightmap::OceanFloorWg, tp.x, tp.z);
    t.template_position = BlockPos::new(tp.x, height, tp.z);
    let size = t.template.size;
    let corner =
        transform(BlockPos::new(size[0] - 1, 0, size[2] - 1), Mirror::None, t.settings.rotation, BlockPos::ZERO).add(t.template_position);
    let y = ruin_height(t.template_position, level, corner);
    t.template_position = BlockPos::new(t.template_position.x, y, t.template_position.z);
    crate::structure::place::template_post_process(t, bb, level, random, chunk_bb, reference);
}

/// vanilla: `OceanRuinPiece.getHeight`.
fn ruin_height(pos: BlockPos, level: &mut dyn crate::structure::level::StructureLevel, corner: BlockPos) -> i32 {
    let mut new_y = pos.y;
    let mut min_y = 512;
    let top_y = new_y - 1;
    let mut area = 0;
    let (x0, x1) = (pos.x.min(corner.x), pos.x.max(corner.x));
    let (z0, z1) = (pos.z.min(corner.z), pos.z.max(corner.z));
    let lowest = level.min_y() + 1;
    for z in z0..=z1 {
        for x in x0..=x1 {
            let mut floor_y = pos.y - 1;
            loop {
                let s = level.block_state(BlockPos::new(x, floor_y, z));
                let water = crate::structure::place::fluid_of(s).is_some_and(|f| f.0 == "minecraft:water");
                let ice = crate::structure::processor::tag_contains("minecraft:ice", s);
                if (!s.is_air() && !water && !ice) || floor_y <= lowest {
                    break;
                }
                floor_y -= 1;
            }
            min_y = min_y.min(floor_y);
            if floor_y < top_y - 2 {
                area += 1;
            }
        }
    }
    let width = (pos.x - corner.x).abs();
    if top_y - min_y > 2 && area > width - 2 {
        new_y = min_y + 1;
    }
    new_y
}

/// vanilla: `OceanRuinPiece.handleDataMarker`.
pub fn handle_data_marker(
    t: &crate::structure::template::TemplatePiece,
    marker: &str,
    pos: BlockPos,
    level: &mut dyn crate::structure::level::StructureLevel,
    random: &mut dyn Rng,
    _chunk_bb: BoundingBox,
) {
    let TemplateExtra::OceanRuin { is_large, .. } = t.extra else { return };
    if marker == "chest" {
        let water = crate::structure::place::fluid_of(level.block_state(pos)).is_some_and(|f| f.0 == "minecraft:water");
        let chest = block::with(block::default_state("minecraft:chest"), "waterlogged", if water { "true" } else { "false" });
        level.set_block(pos, chest, 2);
        if level.block_entity(pos).is_some() {
            let loot = if is_large { "minecraft:chests/underwater_ruin_big" } else { "minecraft:chests/underwater_ruin_small" };
            let seed = random.next_long();
            crate::structure::piece::set_loot_table(level, pos, loot, seed);
        }
    } else if marker == "drowned" {
        let mut e = mc_nbt::Compound::new();
        crate::structure::nbt::put(&mut e, "id", "minecraft:drowned");
        e.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5])));
        crate::structure::nbt::put(&mut e, "PersistenceRequired", true);
        level.add_entity(e);
        let s = if pos.y > level.sea_level() { mc_data::BlockState::AIR } else { block::default_state("minecraft:water") };
        level.set_block(pos, s, 2);
    }
}
