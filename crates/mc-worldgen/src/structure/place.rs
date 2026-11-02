//! Structure placement in the `features` step. vanilla: `StructureStart.placeInChunk`, the
//! `StructurePiece.postProcess` dispatch, `StructureTemplate.placeInWorld`,
//! `TemplateStructurePiece.postProcess` and `StructurePoolElement.place`.

use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};
use mc_world::ChunkPos;

use super::block::{self, default_state};
use super::geom::{BlockPos, BoundingBox, Direction, Mirror, Rotation};
use super::jigsaw::{PoolElement, PoolPiece, Projection};
use super::level::{ScheduledTick, StructureLevel, block_entity_type};
use super::piece::{PieceData, StructurePiece};
use super::processor::{Processor, process_block_infos};
use super::rand::Rng;
use super::start::StructureStart;
use super::template::{LiquidSettings, PlaceSettings, SettingsRng, Template, TemplateExtra, TemplatePiece, transform, transform_vec};
use super::{StructureGenerator, StructureKind, structures};

/// Fluid of a block state (vanilla `BlockState.getFluidState`): `(fluid id, is_source)`.
pub fn fluid_of(s: BlockState) -> Option<(&'static str, bool)> {
    if s.get("waterlogged") == Some("true") {
        return Some(("minecraft:water", true));
    }
    let b = s.block();
    if block::is(s, "minecraft:water") || block::is(s, "minecraft:lava") {
        let id = if block::is(s, "minecraft:water") { "minecraft:water" } else { "minecraft:lava" };
        return Some((id, s.get("level") == Some("0")));
    }
    let always_water =
        ["minecraft:bubble_column", "minecraft:kelp", "minecraft:kelp_plant", "minecraft:seagrass", "minecraft:tall_seagrass"];
    if always_water.iter().any(|n| b == block::block(n)) {
        return Some(("minecraft:water", true));
    }
    None
}

fn is_source(f: Option<(&'static str, bool)>) -> bool {
    f.is_some_and(|f| f.1)
}

/// vanilla: `LiquidBlockContainer.placeLiquid` (only `SimpleWaterloggedBlock` changes state:
/// water source into a non-waterlogged block).
fn place_liquid(level: &mut dyn StructureLevel, pos: BlockPos, s: BlockState, fluid: Option<(&'static str, bool)>) -> bool {
    if s.get("waterlogged") == Some("false") && fluid == Some(("minecraft:water", true)) {
        level.set_block(pos, block::with(s, "waterlogged", "true"), 3);
        level.schedule_tick(ScheduledTick { pos, kind: "minecraft:water".into(), delay: 5 });
        return true;
    }
    false
}

/// Block entity types that implement vanilla `RandomizableContainer`.
fn randomizable_container(id: &str) -> bool {
    matches!(
        id,
        "minecraft:chest"
            | "minecraft:trapped_chest"
            | "minecraft:barrel"
            | "minecraft:dispenser"
            | "minecraft:dropper"
            | "minecraft:crafter"
            | "minecraft:decorated_pot"
            | "minecraft:hopper"
            | "minecraft:shulker_box"
    )
}

/// vanilla: `DiscreteVoxelShape.forAllFaces` over the placed cells (z faces, then y, then x).
fn for_all_faces(cells: &std::collections::HashSet<(i32, i32, i32)>, size: (i32, i32, i32), mut f: impl FnMut(Direction, i32, i32, i32)) {
    let full = |x: i32, y: i32, z: i32| cells.contains(&(x, y, z));
    type Map = fn(i32, i32, i32) -> (i32, i32, i32);
    let (xs, ys, zs) = size;
    let passes: [(i32, i32, i32, Map, Direction, Direction); 3] = [
        (xs, ys, zs, |a, b, c| (a, b, c), Direction::North, Direction::South),
        (zs, xs, ys, |a, b, c| (b, c, a), Direction::Down, Direction::Up),
        (ys, zs, xs, |a, b, c| (c, a, b), Direction::West, Direction::East),
    ];
    for (asz, bsz, csz, map, neg, pos) in passes {
        for a in 0..asz {
            for b in 0..bsz {
                let mut last = false;
                for c in 0..=csz {
                    let now = c != csz && {
                        let (x, y, z) = map(a, b, c);
                        full(x, y, z)
                    };
                    if !last && now {
                        let (x, y, z) = map(a, b, c);
                        f(neg, x, y, z);
                    }
                    if last && !now {
                        let (x, y, z) = map(a, b, c - 1);
                        f(pos, x, y, z);
                    }
                    last = now;
                }
            }
        }
    }
}

/// vanilla `Block.UPDATE_SHAPE_ORDER`.
const UPDATE_SHAPE_ORDER: [Direction; 6] =
    [Direction::West, Direction::East, Direction::North, Direction::South, Direction::Down, Direction::Up];

/// vanilla: `StructureTemplate.placeInWorld`.
pub fn place_in_world(
    t: &Template,
    level: &mut dyn StructureLevel,
    position: BlockPos,
    reference: BlockPos,
    settings: &PlaceSettings,
    random: &mut dyn Rng,
    update_mode: i32,
) -> bool {
    // vanilla `settings.getRandom(pos)`: with `setRandom` it is the `random` passed here
    let mut srng = if settings.explicit_random { SettingsRng::Explicit(&mut *random) } else { SettingsRng::Positional };
    let Some(palette) = t.palette_with(position, &mut srng, settings) else { return false };
    let blocks = &palette.blocks;
    if (blocks.is_empty() && (settings.ignore_entities || t.entities.is_empty())) || t.size[0] < 1 || t.size[1] < 1 || t.size[2] < 1 {
        return false;
    }
    let bb = settings.bounding_box;
    let waterlog = settings.should_apply_waterlogging();
    let mut to_fill: Vec<BlockPos> = Vec::new();
    let mut locked: Vec<BlockPos> = Vec::new();
    let mut placed: Vec<(BlockPos, bool)> = Vec::new();
    let (mut min, mut max) = ((i32::MAX, i32::MAX, i32::MAX), (i32::MIN, i32::MIN, i32::MIN));
    let processed = process_block_infos(level, position, reference, settings, blocks, &mut srng);
    let barrier = default_state("minecraft:barrier");
    for info in processed {
        let p = info.pos;
        if bb.is_some_and(|b| !b.is_inside_pos(p)) {
            continue;
        }
        let previous = if waterlog { Some(fluid_of(level.block_state(p))) } else { None };
        let state = block::rotate(block::mirror(info.state, settings.mirror), settings.rotation);
        if info.nbt.is_some() {
            level.set_block(p, barrier, 820);
        }
        if !level.set_block(p, state, update_mode) {
            continue;
        }
        min = (min.0.min(p.x), min.1.min(p.y), min.2.min(p.z));
        max = (max.0.max(p.x), max.1.max(p.y), max.2.max(p.z));
        placed.push((p, info.nbt.is_some()));
        if let Some(mut nbt) = info.nbt {
            let container = block_entity_type(level.block_state(p)).is_some_and(randomizable_container);
            if let Some(be) = level.block_entity(p) {
                if container {
                    nbt.insert("LootTableSeed".into(), Tag::Long(random.next_long()));
                }
                load_block_entity(be, &nbt);
            }
        }
        if let Some(prev) = previous {
            let f = fluid_of(state);
            if is_source(f) {
                locked.push(p);
            } else if block::is_liquid_container(state) {
                place_liquid(level, p, state, prev);
                if !is_source(prev) {
                    to_fill.push(p);
                }
            }
        }
    }
    let dirs = [Direction::Up, Direction::North, Direction::East, Direction::South, Direction::West];
    let mut filled = true;
    while filled && !to_fill.is_empty() {
        filled = false;
        let mut i = 0;
        while i < to_fill.len() {
            let p = to_fill[i];
            let mut to_place = fluid_of(level.block_state(p));
            for d in dirs {
                if is_source(to_place) {
                    break;
                }
                let n = p.relative(d);
                let nf = fluid_of(level.block_state(n));
                if is_source(nf) && !locked.contains(&n) {
                    to_place = nf;
                }
            }
            if is_source(to_place) {
                let s = level.block_state(p);
                if block::is_liquid_container(s) {
                    place_liquid(level, p, s, to_place);
                    filled = true;
                    to_fill.remove(i);
                    continue;
                }
            }
            i += 1;
        }
    }
    if min.0 <= max.0 && !settings.known_shape {
        {
            let cells: std::collections::HashSet<(i32, i32, i32)> =
                placed.iter().map(|(p, _)| (p.x - min.0, p.y - min.1, p.z - min.2)).collect();
            let size = (max.0 - min.0 + 1, max.1 - min.1 + 1, max.2 - min.2 + 1);
            let mut faces = Vec::new();
            for_all_faces(&cells, size, |d, x, y, z| faces.push((d, x, y, z)));
            let flags = update_mode & -2;
            for (d, x, y, z) in faces {
                let p = BlockPos::new(min.0 + x, min.1 + y, min.2 + z);
                let n = p.relative(d);
                let (s, ns) = (level.block_state(p), level.block_state(n));
                let new_s = level.update_shape(s, p, d, n, ns);
                if new_s != s {
                    level.set_block(p, new_s, flags);
                }
                let new_n = level.update_shape(ns, n, d.opposite(), p, new_s);
                if new_n != ns {
                    level.set_block(n, new_n, flags);
                }
            }
            for (p, _) in &placed {
                let s = level.block_state(*p);
                let mut new_s = s;
                for d in UPDATE_SHAPE_ORDER {
                    let n = p.relative(d);
                    let ns = level.block_state(n);
                    new_s = level.update_shape(new_s, *p, d, n, ns);
                }
                if new_s != s {
                    level.set_block(*p, new_s, (update_mode & -2) | 16);
                }
            }
        }
    }
    if !settings.ignore_entities {
        place_entities(t, level, position, settings);
    }
    true
}

/// `BlockEntity.loadWithComponents` approximated on NBT: the template's fields replace the
/// block entity's (vanilla drops `LootTableSeed` when no `LootTable` is set).
fn load_block_entity(be: &mut Compound, nbt: &Compound) {
    for (k, v) in nbt.iter() {
        if matches!(k.as_str(), "x" | "y" | "z" | "id") {
            continue;
        }
        be.insert(k.clone(), v.clone());
    }
    if !be.contains_key("LootTable") {
        be.shift_remove("LootTableSeed");
    }
}

/// vanilla: `StructureTemplate.placeEntities` (entity NBT recorded with the transformed `Pos`,
/// `UUID` removed and `block_pos` of block-attached entities rewritten; the yaw adjustment and
/// mob finalisation of the created entity are not reproduced).
fn place_entities(t: &Template, level: &mut dyn StructureLevel, position: BlockPos, settings: &PlaceSettings) {
    for e in &t.entities {
        let bp = transform(e.block_pos, settings.mirror, settings.rotation, settings.pivot).add(position);
        if settings.bounding_box.is_some_and(|b| !b.is_inside_pos(bp)) {
            continue;
        }
        let mut tag = e.nbt.clone();
        let rel = transform_vec(e.pos, settings.mirror, settings.rotation, settings.pivot);
        let pos = [rel[0] + position.x as f64, rel[1] + position.y as f64, rel[2] + position.z as f64];
        tag.insert("Pos".into(), Tag::List(List::Double(pos.to_vec())));
        tag.shift_remove("UUID");
        if tag.contains_key("block_pos") {
            tag.insert("block_pos".into(), Tag::IntArray(vec![bp.x, bp.y, bp.z]));
        }
        place_rotation(&mut tag, settings.rotation, settings.mirror);
        level.add_entity(tag);
    }
}

/// vanilla `Mth.wrapDegrees(float)`.
fn wrap_degrees(a: f32) -> f32 {
    let mut n = a % 360.0;
    if n >= 180.0 {
        n -= 360.0;
    }
    if n < -180.0 {
        n += 360.0;
    }
    n
}

fn rotation_offset(r: Rotation) -> f32 {
    match r {
        Rotation::Clockwise180 => 180.0,
        Rotation::CounterClockwise90 => 270.0,
        Rotation::Clockwise90 => 90.0,
        Rotation::None => 0.0,
    }
}

/// Entities whose class extends `HangingEntity` (`rotate`/`mirror` also turn their direction):
/// `(id, facing key, 3D data values?)`.
const HANGING: [(&str, &str, bool); 3] =
    [("minecraft:item_frame", "Facing", true), ("minecraft:glow_item_frame", "Facing", true), ("minecraft:painting", "facing", false)];

/// The entity's `Rotation` as vanilla stores it after `placeEntities`: `Entity.load` (yaw/pitch
/// `% 360`, pitch clamped; hanging entities take the yaw of their direction), then
/// `yRot = rotate(rotation) + (mirror(mirror) - getYRot())` and `snapTo`. Hanging entities also get
/// their rotated direction. (`Mob.finalizeSpawn` is not reproduced.)
fn place_rotation(tag: &mut Compound, rotation: Rotation, mirror: Mirror) {
    let rot = |i: usize| -> f32 {
        match tag.get("Rotation") {
            Some(Tag::List(List::Float(v))) => v.get(i).copied().unwrap_or(0.0),
            _ => 0.0,
        }
    };
    // Entity.load: setYRot / setXRot (clamped), then setRot(y % 360, x % 360)
    let mut y = rot(0) % 360.0;
    let mut x = (rot(1) % 360.0).clamp(-90.0, 90.0) % 360.0;
    let id = tag.get("id").and_then(|t| t.as_str()).unwrap_or("").to_string();
    let hanging = HANGING.iter().find(|h| h.0 == id).copied();
    let y_rot = if let Some((_, key, three_d)) = hanging {
        let data = tag.get(key).and_then(|t| t.as_i32()).unwrap_or(if three_d { 0 } else { 3 });
        let mut dir = if three_d { Direction::from_3d(data) } else { Direction::from_2d(data) };
        // setDirection (ItemFrame: vertical frames have yaw 0 and pitch -+90)
        let set_dir = |d: Direction, y: &mut f32, x: &mut f32| {
            if d.is_horizontal() {
                *x = 0.0;
                *y = (d.data_2d() * 90) as f32;
            } else {
                *x = if d == Direction::Up { -90.0 } else { 90.0 };
                *y = 0.0;
            }
        };
        set_dir(dir, &mut y, &mut x);
        // HangingEntity.rotate(rotation)
        let turn = |r: Rotation, dir: &mut Direction, y: &mut f32, x: &mut f32| -> f32 {
            if dir.is_horizontal() {
                *dir = r.rotate(*dir);
                set_dir(*dir, y, x);
            }
            wrap_degrees(*y) + rotation_offset(r)
        };
        let a = turn(rotation, &mut dir, &mut y, &mut x);
        let mr = mirror.rotation_for(dir);
        let m = turn(mr, &mut dir, &mut y, &mut x);
        tag.insert(key.to_string(), Tag::Byte(if three_d { dir.data_3d() } else { dir.data_2d() } as i8));
        a + (m - y)
    } else {
        let a = wrap_degrees(y) + rotation_offset(rotation);
        let w = wrap_degrees(y);
        let m = match mirror {
            Mirror::FrontBack => -w,
            Mirror::LeftRight => 180.0 - w,
            Mirror::None => w,
        };
        a + (m - y)
    };
    tag.insert("Rotation".into(), Tag::List(List::Float(vec![y_rot, x])));
}

// ------------------------------------------------------------------------------------- pieces

/// vanilla: `SinglePoolElement.getSettings` (+ `LegacySinglePoolElement`: air ignored too).
#[allow(clippy::too_many_arguments)]
fn pool_settings(
    g: &StructureGenerator,
    legacy: bool,
    processors: &serde_json::Value,
    projection: Projection,
    rotation: Rotation,
    chunk_bb: BoundingBox,
    liquid: LiquidSettings,
    keep_jigsaws: bool,
) -> PlaceSettings {
    let mut ps: Vec<std::sync::Arc<Processor>> =
        vec![std::sync::Arc::new(Processor::BlockIgnore(vec![block::block("minecraft:structure_block")]))];
    if !keep_jigsaws {
        ps.push(std::sync::Arc::new(Processor::JigsawReplacement));
    }
    match g.reg.processors.resolve(&g.reg.loader(), processors) {
        Ok(list) => ps.extend(list.iter().cloned()),
        Err(e) => eprintln!("mc-worldgen: structure processor list: {}", e.0),
    }
    if projection == Projection::TerrainMatching {
        ps.push(std::sync::Arc::new(Processor::Gravity { heightmap: super::Heightmap::WorldSurfaceWg, offset: -1 }));
    }
    if legacy {
        // popProcessor(STRUCTURE_BLOCK) then addProcessor(STRUCTURE_AND_AIR)
        ps.remove(0);
        ps.push(std::sync::Arc::new(Processor::BlockIgnore(vec![
            block::block("minecraft:structure_block"),
            block::block("minecraft:air"),
        ])));
    }
    PlaceSettings {
        rotation,
        bounding_box: Some(chunk_bb),
        known_shape: true,
        ignore_entities: false,
        finalize_entities: true,
        liquid,
        processors: ps,
        ..PlaceSettings::default()
    }
}

/// vanilla: `StructurePoolElement.place` for every element type.
#[allow(clippy::too_many_arguments)]
pub fn place_pool_element(
    e: &PoolElement,
    g: &StructureGenerator,
    level: &mut dyn StructureLevel,
    position: BlockPos,
    reference: BlockPos,
    rotation: Rotation,
    chunk_bb: BoundingBox,
    random: &mut dyn Rng,
    liquid: LiquidSettings,
    keep_jigsaws: bool,
) -> bool {
    match e {
        PoolElement::Empty => true,
        PoolElement::Single { legacy, template, processors, projection, override_liquid } => {
            let t = g.reg.templates.get(template);
            let settings =
                pool_settings(g, *legacy, processors, *projection, rotation, chunk_bb, override_liquid.unwrap_or(liquid), keep_jigsaws);
            place_in_world(&t, level, position, reference, &settings, random, 18)
        }
        PoolElement::List { elements, .. } => {
            for el in elements {
                if !place_pool_element(el, g, level, position, reference, rotation, chunk_bb, random, liquid, keep_jigsaws) {
                    return false;
                }
            }
            true
        }
        PoolElement::Feature { feature, .. } => {
            let name = feature.as_str().unwrap_or("");
            match level.place_feature(name, random, position) {
                Ok(b) => b,
                Err(err) => {
                    eprintln!("mc-worldgen: feature pool element {name}: {err}");
                    false
                }
            }
        }
    }
}

/// vanilla: `TemplateStructurePiece.postProcess` (data markers dispatched to the piece type).
pub fn template_post_process(
    t: &mut TemplatePiece,
    frame_bb: &mut BoundingBox,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
    reference: BlockPos,
) {
    t.settings.bounding_box = Some(chunk_bb);
    *frame_bb = t.template.bounding_box(&t.settings, t.template_position);
    if !place_in_world(&t.template, level, t.template_position, reference, &t.settings, random, 2) {
        return;
    }
    for m in t.template.filter_blocks(t.template_position, &t.settings, block::block("minecraft:structure_block"), true) {
        let Some(nbt) = &m.nbt else { continue };
        if nbt.get("mode").and_then(|t| t.as_str()) == Some("DATA") {
            let marker = nbt.get("metadata").and_then(|t| t.as_str()).unwrap_or("").to_string();
            handle_data_marker(t, &marker, m.pos, level, random, chunk_bb);
        }
    }
    for j in t.template.filter_blocks(t.template_position, &t.settings, block::block("minecraft:jigsaw"), true) {
        let Some(nbt) = &j.nbt else { continue };
        let s = nbt.get("final_state").and_then(|t| t.as_str()).unwrap_or("minecraft:air");
        let state = super::processor::parse_state_string(s).unwrap_or_else(|| {
            eprintln!("mc-worldgen: bad jigsaw final_state {s}");
            BlockState::AIR
        });
        level.set_block(j.pos, state, 3);
    }
}

/// vanilla: `TemplateStructurePiece.handleDataMarker` overrides.
fn handle_data_marker(
    t: &TemplatePiece,
    marker: &str,
    pos: BlockPos,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
) {
    match &t.extra {
        TemplateExtra::Mansion => structures::mansion::handle_data_marker(marker, pos, t.settings.rotation, level, random, chunk_bb),
        TemplateExtra::Igloo => structures::igloo::handle_data_marker(marker, pos, level, random, chunk_bb),
        TemplateExtra::Shipwreck { .. } => structures::shipwreck::handle_data_marker(marker, pos, level, random, chunk_bb),
        TemplateExtra::OceanRuin { .. } => structures::ocean_ruin::handle_data_marker(t, marker, pos, level, random, chunk_bb),
        TemplateExtra::EndCity { .. } => structures::end_city::handle_data_marker(t, marker, pos, level, random, chunk_bb),
        TemplateExtra::RuinedPortal(_) | TemplateExtra::NetherFossil => {}
    }
}

/// vanilla: `StructurePiece.postProcess` dispatch.
pub fn post_process_piece(
    p: &mut StructurePiece,
    g: &StructureGenerator,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
    chunk: ChunkPos,
    reference: BlockPos,
) {
    let _ = chunk;
    match &mut p.data {
        PieceData::Jigsaw(pp) => {
            let PoolPiece { element, position, rotation, liquid, .. } = &**pp;
            place_pool_element(element, g, level, *position, reference, *rotation, chunk_bb, random, *liquid, false);
        }
        PieceData::Template(_) => structures::template_post_process(p, g, level, random, chunk_bb, reference),
        PieceData::Stronghold(_) => structures::stronghold::post_process(p, level, random, chunk_bb),
        PieceData::Fortress(_) => structures::fortress::post_process(p, level, random, chunk_bb),
        PieceData::Mineshaft(_) => structures::mineshaft::post_process(p, g, level, random, chunk_bb),
        PieceData::Monument(_) => structures::monument::post_process(p, level, random, chunk_bb),
        PieceData::Scattered(_) => structures::scattered::post_process(p, level, random, chunk_bb),
        PieceData::BuriedTreasure => structures::buried_treasure::post_process(p, level, random, chunk_bb),
    }
}

/// vanilla: `StructureStart.placeInChunk` (+ `Structure.afterPlace`).
pub fn place_in_chunk(
    start: &mut StructureStart,
    g: &StructureGenerator,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
    chunk: ChunkPos,
) {
    if start.pieces.is_empty() {
        return;
    }
    let first = start.pieces[0].frame.bb;
    let c = first.center();
    let reference = BlockPos::new(c.x, first.min_y, c.z);
    for p in start.pieces.iter_mut() {
        if p.frame.bb.intersects(&chunk_bb) {
            post_process_piece(p, g, level, random, chunk_bb, chunk, reference);
        }
    }
    match &g.reg.structures[start.structure].kind {
        StructureKind::Mansion => structures::mansion::after_place(&start.pieces, level, chunk_bb),
        StructureKind::DesertPyramid => structures::scattered::desert_pyramid_after_place(&start.pieces, level, random, chunk_bb),
        _ => {}
    }
}

/// A rotation helper shared by the template piece wrappers.
pub fn rotation_of(t: &TemplatePiece) -> (Rotation, Mirror) {
    (t.settings.rotation, t.settings.mirror)
}

/// vanilla: `RandomizableContainer.setBlockEntityLootTable` (the seed is drawn only when the block
/// entity is a randomizable container).
pub fn set_block_entity_loot_table(level: &mut dyn StructureLevel, random: &mut dyn Rng, pos: BlockPos, loot: &str) {
    let container = block_entity_type(level.block_state(pos)).is_some_and(randomizable_container);
    if container && level.block_entity(pos).is_some() {
        let seed = random.next_long();
        super::piece::set_loot_table(level, pos, loot, seed);
    }
}
