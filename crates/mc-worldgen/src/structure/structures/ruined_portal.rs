//! vanilla: `RuinedPortalStructure` + `RuinedPortalPiece`.

use std::sync::Arc;

use mc_nbt::{Compound, Tag};
use serde_json::Value;

use crate::density::DfError;
use crate::density::parse::PResult;
use crate::structure::block;
use crate::structure::data;
use crate::structure::geom::{BlockPos, Mirror, Rotation};
use crate::structure::nbt::put;
use crate::structure::piece::PieceType;
use crate::structure::processor::{BeModifier, BlockMask, PosRuleTest, Processor, ProcessorRule, RuleTest};
use crate::structure::rand::{Rng, random_between_inclusive};
use crate::structure::template::{PlaceSettings, TemplateExtra, TemplatePiece, new_template_piece};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StructureRegistry, StubPieces};

/// vanilla: `RuinedPortalPiece.VerticalPlacement`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalPlacement {
    OnLandSurface,
    PartlyBuried,
    OnOceanFloor,
    InMountain,
    Underground,
    InNether,
}

impl VerticalPlacement {
    pub fn parse(s: &str) -> PResult<VerticalPlacement> {
        Ok(match s {
            "on_land_surface" => VerticalPlacement::OnLandSurface,
            "partly_buried" => VerticalPlacement::PartlyBuried,
            "on_ocean_floor" => VerticalPlacement::OnOceanFloor,
            "in_mountain" => VerticalPlacement::InMountain,
            "underground" => VerticalPlacement::Underground,
            "in_nether" => VerticalPlacement::InNether,
            o => return Err(DfError(format!("unknown vertical placement {o}"))),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            VerticalPlacement::OnLandSurface => "on_land_surface",
            VerticalPlacement::PartlyBuried => "partly_buried",
            VerticalPlacement::OnOceanFloor => "on_ocean_floor",
            VerticalPlacement::InMountain => "in_mountain",
            VerticalPlacement::Underground => "underground",
            VerticalPlacement::InNether => "in_nether",
        }
    }
    /// vanilla: `RuinedPortalPiece.getHeightMapType`.
    pub fn heightmap(self) -> Heightmap {
        if self == VerticalPlacement::OnOceanFloor { Heightmap::OceanFloorWg } else { Heightmap::WorldSurfaceWg }
    }
}

/// vanilla: `RuinedPortalStructure.Setup`.
#[derive(Clone, Debug)]
pub struct Setup {
    pub placement: VerticalPlacement,
    pub air_pocket_probability: f32,
    pub mossiness: f32,
    pub overgrown: bool,
    pub vines: bool,
    pub can_be_cold: bool,
    pub replace_with_blackstone: bool,
    pub weight: f32,
}

impl Setup {
    pub fn parse_list(v: &Value) -> PResult<Vec<Setup>> {
        let list = data::get(v, "setups")?.as_array().ok_or_else(|| DfError("setups must be a list".into()))?;
        if list.is_empty() {
            return Err(DfError("setups must not be empty".into()));
        }
        let mut out = Vec::new();
        for s in list {
            out.push(Setup {
                placement: VerticalPlacement::parse(data::get_str(s, "placement")?)?,
                air_pocket_probability: data::get_f32(s, "air_pocket_probability")?,
                mossiness: data::get_f32(s, "mossiness")?,
                overgrown: data::get_bool(s, "overgrown")?,
                vines: data::get_bool(s, "vines")?,
                can_be_cold: data::get_bool(s, "can_be_cold")?,
                replace_with_blackstone: data::get_bool(s, "replace_with_blackstone")?,
                weight: data::get_f32(s, "weight")?,
            });
        }
        Ok(out)
    }
}

/// vanilla: `RuinedPortalPiece.Properties` + vertical placement.
#[derive(Clone, Debug)]
pub struct PieceProps {
    pub placement: VerticalPlacement,
    pub cold: bool,
    pub mossiness: f32,
    pub air_pocket: bool,
    pub overgrown: bool,
    pub vines: bool,
    pub replace_with_blackstone: bool,
}

fn replace_rule(src: &str, prob: Option<f32>, target: &str) -> ProcessorRule {
    ProcessorRule {
        input: match prob {
            Some(p) => RuleTest::RandomBlockMatch(block::block(src), p),
            None => RuleTest::BlockMatch(block::block(src)),
        },
        location: RuleTest::AlwaysTrue,
        position: PosRuleTest::AlwaysTrue,
        output: block::default_state(target),
        modifier: BeModifier::Passthrough,
    }
}

/// vanilla: `RuinedPortalPiece.makeSettings`.
pub fn make_settings(reg: &StructureRegistry, mirror: Mirror, rotation: Rotation, pivot: BlockPos, p: &PieceProps) -> PlaceSettings {
    let ignore = if p.air_pocket {
        vec![block::block("minecraft:structure_block")]
    } else {
        vec![block::block("minecraft:structure_block"), block::block("minecraft:air")]
    };
    let mut rules = vec![replace_rule("minecraft:gold_block", Some(0.3), "minecraft:air")];
    rules.push(if p.placement == VerticalPlacement::OnOceanFloor {
        replace_rule("minecraft:lava", None, "minecraft:magma_block")
    } else if p.cold {
        replace_rule("minecraft:lava", None, "minecraft:netherrack")
    } else {
        replace_rule("minecraft:lava", Some(0.2), "minecraft:magma_block")
    });
    if !p.cold {
        rules.push(replace_rule("minecraft:netherrack", Some(0.07), "minecraft:magma_block"));
    }
    let protected = BlockMask::from_tag(&reg.loader(), "minecraft:features_cannot_replace").unwrap_or_else(|_| BlockMask::from_blocks(&[]));
    let mut processors = vec![
        Arc::new(Processor::BlockIgnore(ignore)),
        Arc::new(Processor::Rule(rules)),
        Arc::new(Processor::BlockAge { mossiness: p.mossiness }),
        Arc::new(Processor::ProtectedBlocks(Arc::new(protected))),
        Arc::new(Processor::LavaSubmergedBlock),
    ];
    if p.replace_with_blackstone {
        processors.push(Arc::new(Processor::BlackstoneReplace));
    }
    PlaceSettings { rotation, mirror, pivot, processors, ..PlaceSettings::default() }
}

fn sample(r: &mut dyn Rng, limit: f32) -> bool {
    if limit == 0.0 { false } else { limit == 1.0 || r.next_float() < limit }
}

fn random_within(r: &mut dyn Rng, min_preferred: i32, max: i32) -> i32 {
    if min_preferred < max { random_between_inclusive(r, min_preferred, max) } else { max }
}

/// vanilla: `RuinedPortalStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>, setups: Arc<Vec<Setup>>) -> Option<GenerationStub<'s>> {
    let r = &mut ctx.random;
    let setup = if setups.len() > 1 {
        let total: f32 = setups.iter().map(|s| s.weight).sum();
        let mut pick = r.next_float();
        let mut chosen = None;
        for s in setups.iter() {
            pick -= s.weight / total;
            if pick < 0.0 {
                chosen = Some(s.clone());
                break;
            }
        }
        chosen?
    } else {
        setups[0].clone()
    };
    let air_pocket = sample(r, setup.air_pocket_probability);
    let location = if r.next_float() < 0.05 {
        format!("minecraft:ruined_portal/giant_portal_{}", r.next_int_bound(3) + 1)
    } else {
        format!("minecraft:ruined_portal/portal_{}", r.next_int_bound(10) + 1)
    };
    let template = ctx.g.reg.templates.get(&location);
    let rotation = Rotation::ALL[r.next_int_bound(4) as usize];
    let mirror = if r.next_float() < 0.5 { Mirror::None } else { Mirror::FrontBack };
    let pivot = BlockPos::new(template.size[0] / 2, 0, template.size[2] / 2);
    let base = BlockPos::new(ctx.min_block_x(), 0, ctx.min_block_z());
    let bb = crate::structure::template::bounding_box_of(base, rotation, pivot, mirror, template.size);
    let center = bb.center();
    let surface_y = ctx.g.base_height(center.x, center.z, setup.placement.heightmap()) - 1;
    // vanilla: findSuitableY
    let min_y = ctx.g.min_y() + 15;
    let y_span = bb.y_span();
    let r = &mut ctx.random;
    let new_y = match setup.placement {
        VerticalPlacement::InNether => {
            if air_pocket {
                random_between_inclusive(r, 32, 100)
            } else if r.next_float() < 0.5 {
                random_between_inclusive(r, 27, 29)
            } else {
                random_between_inclusive(r, 29, 100)
            }
        }
        VerticalPlacement::InMountain => random_within(r, 70, surface_y - y_span),
        VerticalPlacement::Underground => random_within(r, min_y, surface_y - y_span),
        VerticalPlacement::PartlyBuried => surface_y - y_span + random_between_inclusive(r, 2, 8),
        _ => surface_y,
    };
    let corners = [(bb.min_x, bb.min_z), (bb.max_x, bb.min_z), (bb.min_x, bb.max_z), (bb.max_x, bb.max_z)];
    let columns: Vec<(i32, Vec<mc_data::BlockState>)> = corners.iter().map(|&(x, z)| ctx.g.base_column(x, z)).collect();
    let hm = if setup.placement == VerticalPlacement::OnOceanFloor { Heightmap::OceanFloorWg } else { Heightmap::WorldSurfaceWg };
    let tags = &ctx.g.reg.heightmap_tags;
    let mut projected = new_y;
    'outer: while projected > min_y {
        let mut on_solid = 0;
        for (cmin, col) in &columns {
            let i = projected - cmin;
            let s = if i < 0 || i as usize >= col.len() { mc_data::BlockState::AIR } else { col[i as usize] };
            if tags.is_opaque(hm, s) {
                on_solid += 1;
                if on_solid == 3 {
                    break 'outer;
                }
            }
        }
        projected -= 1;
    }
    let origin = BlockPos::new(base.x, projected, base.z);
    Some(GenerationStub {
        position: origin,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let biome = ctx.climate.point(ctx.g.core(), origin.x >> 2, origin.y >> 2, origin.z >> 2);
            let cold = setup.can_be_cold && ctx.g.cold_enough_to_snow(biome, origin);
            let props = PieceProps {
                placement: setup.placement,
                cold,
                mossiness: setup.mossiness,
                air_pocket,
                overgrown: setup.overgrown,
                vines: setup.vines,
                replace_with_blackstone: setup.replace_with_blackstone,
            };
            let settings = make_settings(&ctx.g.reg, mirror, rotation, pivot, &props);
            vec![new_template_piece(
                PieceType::RuinedPortal,
                0,
                &ctx.g.reg.templates,
                &location,
                &location,
                settings,
                origin,
                TemplateExtra::RuinedPortal(props),
            )]
        })),
    })
}

/// Piece NBT (`RuinedPortalPiece.addAdditionalSaveData`).
pub fn save(t: &TemplatePiece, p: &PieceProps, c: &mut Compound) {
    put(c, "Rotation", t.settings.rotation.legacy_name());
    put(c, "Mirror", t.settings.mirror.legacy_name());
    put(c, "VerticalPlacement", p.placement.name());
    let mut props = Compound::new();
    put(&mut props, "cold", p.cold);
    put(&mut props, "mossiness", p.mossiness);
    put(&mut props, "air_pocket", p.air_pocket);
    put(&mut props, "overgrown", p.overgrown);
    put(&mut props, "vines", p.vines);
    put(&mut props, "replace_with_blackstone", p.replace_with_blackstone);
    c.insert("Properties".into(), Tag::Compound(props));
}

// ------------------------------------------------------------------------------------- placement

use crate::structure::level::StructureLevel;

/// vanilla: `RuinedPortalPiece.postProcess` (placed only from the chunk holding the template's
/// center, writing the whole portal; then netherrack spread, drip columns, vines and leaves).
pub fn post_process(
    t: &mut TemplatePiece,
    bb: &mut crate::structure::geom::BoundingBox,
    _g: &crate::structure::StructureGenerator,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: crate::structure::geom::BoundingBox,
    reference: BlockPos,
) {
    let TemplateExtra::RuinedPortal(props) = t.extra.clone() else { return };
    let whole = t.template.bounding_box(&t.settings, t.template_position);
    if !chunk_bb.is_inside_pos(whole.center()) {
        return;
    }
    let chunk_bb = crate::structure::geom::BoundingBox::encapsulating(&chunk_bb, &whole);
    crate::structure::place::template_post_process(t, bb, level, random, chunk_bb, reference);
    let piece_bb = *bb;
    spread_netherrack(&props, piece_bb, random, level);
    for x in piece_bb.min_x + 1..piece_bb.max_x {
        for z in piece_bb.min_z + 1..piece_bb.max_z {
            let p = BlockPos::new(x, piece_bb.min_y, z);
            if crate::structure::block::is(level.block_state(p), "minecraft:netherrack") {
                drip_column(&props, random, level, p.below());
            }
        }
    }
    if props.vines || props.overgrown {
        for z in piece_bb.min_z..=piece_bb.max_z {
            for y in piece_bb.min_y..=piece_bb.max_y {
                for x in piece_bb.min_x..=piece_bb.max_x {
                    let p = BlockPos::new(x, y, z);
                    if props.vines {
                        maybe_add_vines(random, level, p);
                    }
                    if props.overgrown {
                        maybe_add_leaves_above(random, level, p);
                    }
                }
            }
        }
    }
}

fn can_be_replaced_by_netherrack(props: &PieceProps, s: mc_data::BlockState) -> bool {
    use crate::structure::block::is;
    !(is(s, "minecraft:air")
        || is(s, "minecraft:obsidian")
        || crate::structure::processor::tag_contains("minecraft:features_cannot_replace", s)
        || (props.placement != VerticalPlacement::InNether && is(s, "minecraft:lava")))
}

fn place_netherrack_or_magma(props: &PieceProps, random: &mut dyn Rng, level: &mut dyn StructureLevel, p: BlockPos) {
    if !can_be_replaced_by_netherrack(props, level.block_state(p)) {
        return;
    }
    let name = if !props.cold && random.next_float() < 0.07 { "minecraft:magma_block" } else { "minecraft:netherrack" };
    level.set_block(p, crate::structure::block::default_state(name), 3);
}

fn drip_column(props: &PieceProps, random: &mut dyn Rng, level: &mut dyn StructureLevel, p: BlockPos) {
    let mut cur = p;
    place_netherrack_or_magma(props, random, level, cur);
    let mut cap = 8;
    while cap > 0 && random.next_float() < 0.5 {
        cur = cur.below();
        cap -= 1;
        place_netherrack_or_magma(props, random, level, cur);
    }
}

fn maybe_add_leaves_above(random: &mut dyn Rng, level: &mut dyn StructureLevel, p: BlockPos) {
    if random.next_float() < 0.5
        && crate::structure::block::is(level.block_state(p), "minecraft:netherrack")
        && level.block_state(p.above()).is_air()
    {
        let leaves = crate::structure::block::with(crate::structure::block::default_state("minecraft:jungle_leaves"), "persistent", "true");
        level.set_block(p.above(), leaves, 3);
    }
}

fn maybe_add_vines(random: &mut dyn Rng, level: &mut dyn StructureLevel, p: BlockPos) {
    let s = level.block_state(p);
    if s.is_air() || crate::structure::block::is(s, "minecraft:vine") {
        return;
    }
    let d = crate::structure::geom::Direction::random_horizontal(random);
    let n = p.relative(d);
    if !level.block_state(n).is_air() || !crate::structure::block::collision_face_full(s, d, p) {
        return;
    }
    let vine = crate::structure::block::with(crate::structure::block::default_state("minecraft:vine"), d.opposite().name(), "true");
    level.set_block(n, vine, 3);
}

/// vanilla: `RuinedPortalPiece.spreadNetherrack`.
fn spread_netherrack(props: &PieceProps, bb: crate::structure::geom::BoundingBox, random: &mut dyn Rng, level: &mut dyn StructureLevel) {
    const PROB: [f32; 14] = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.9, 0.9, 0.8, 0.7, 0.6, 0.4, 0.2];
    let follow = matches!(props.placement, VerticalPlacement::OnLandSurface | VerticalPlacement::OnOceanFloor);
    let c = bb.center();
    let max_distance = PROB.len() as i32;
    let average_width = (bb.x_span() + bb.z_span()) / 2;
    let adjust = random.next_int_bound(1.max(8 - average_width / 2));
    let hm = if props.placement == VerticalPlacement::OnOceanFloor { Heightmap::OceanFloorWg } else { Heightmap::WorldSurfaceWg };
    for x in c.x - max_distance..=c.x + max_distance {
        for z in c.z - max_distance..=c.z + max_distance {
            let distance = (x - c.x).abs() + (z - c.z).abs();
            let adjusted = 0.max(distance + adjust);
            if adjusted >= max_distance {
                continue;
            }
            if random.next_double() < PROB[adjusted as usize] as f64 {
                let surface = level.height_at(hm, x, z) - 1;
                let y = if follow { surface } else { bb.min_y.min(surface) };
                let p = BlockPos::new(x, y, z);
                if (y - bb.min_y).abs() <= 3 && can_be_replaced_by_netherrack(props, level.block_state(p)) {
                    place_netherrack_or_magma(props, random, level, p);
                    if props.overgrown {
                        maybe_add_leaves_above(random, level, p);
                    }
                    drip_column(props, random, level, p.below());
                }
            }
        }
    }
}
