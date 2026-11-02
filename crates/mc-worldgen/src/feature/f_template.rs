//! Template-based feature types (vanilla `FossilFeature`, `TemplateFeature`), placed with the
//! structure module's `StructureTemplate.placeInWorld` port over the decoration region.

use std::sync::Arc;

use serde_json::Value;

use super::{FeatureImpl, FeatureLoader};
use crate::density::DfError;
use crate::density::parse::{PResult, normalize_id};
use crate::random::Rng;
use crate::region::WorldGenRegion;
use crate::structure::geom::{Axis, BlockPos, BoundingBox, Direction, Mirror, Rotation};
use crate::structure::integration::RegionLevel;
use crate::structure::place::place_in_world;
use crate::structure::processor::{Processor, ProcessorRegistry};
use crate::structure::template::{PlaceSettings, Template, load_template};
use crate::valueprov::Weighted;

/// vanilla `Block.UPDATE_NONE` (`UPDATE_INVISIBLE | UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`).
const UPDATE_NONE: i32 = 260;
/// vanilla `Block.UPDATE_ALL`.
const UPDATE_ALL: i32 = 3;

type Processors = Arc<Vec<Arc<Processor>>>;

/// Debug aid: `MCRS_WG_LOG_TEMPLATES=1` logs every template feature placement.
fn log_placement(kind: &str, template: &Template, pos: BlockPos) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("MCRS_WG_LOG_TEMPLATES").is_some()) {
        eprintln!("template feature: {kind} {} at {},{},{}", template.name, pos.x, pos.y, pos.z);
    }
}

/// vanilla `StructureTemplateManager.getOrCreate`: a template that cannot be read is empty
/// (vanilla logs and creates a blank template, whose `placeInWorld` then returns false).
fn template(l: &FeatureLoader, id: &str) -> Arc<Template> {
    let id = normalize_id(id);
    match load_template(l.loader.source(), &id) {
        Ok(t) => Arc::new(t),
        Err(e) => {
            eprintln!("mc-worldgen: couldn't load structure template {id} for a feature: {e}");
            Arc::new(Template { name: id, size: [0; 3], palettes: Vec::new(), entities: Vec::new() })
        }
    }
}

fn id_list(v: &Value, key: &str) -> PResult<Vec<String>> {
    let a = crate::valueprov::get(v, key)?.as_array().ok_or_else(|| DfError(format!("{key} must be a list")))?;
    if a.is_empty() {
        return Err(DfError(format!("{key} must not be empty")));
    }
    a.iter().map(|x| x.as_str().map(normalize_id).ok_or_else(|| DfError(format!("{key} entries must be ids")))).collect()
}

fn processors(l: &FeatureLoader, v: &Value) -> PResult<Processors> {
    ProcessorRegistry::new().resolve(l.loader, v)
}

/// vanilla: `FossilFeature`.
pub struct Fossil {
    fossils: Vec<Arc<Template>>,
    overlays: Vec<Arc<Template>>,
    fossil_processors: Processors,
    overlay_processors: Processors,
    max_empty_corners: i32,
}

impl Fossil {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Fossil> {
        let fossils = id_list(v, "fossil_structures")?;
        let overlays = id_list(v, "overlay_structures")?;
        if fossils.len() != overlays.len() {
            return Err(DfError("Fossil structure lists must be equal lengths".into()));
        }
        let max_empty_corners =
            crate::valueprov::get(v, "max_empty_corners_allowed")?.as_i64().ok_or_else(|| DfError("max_empty_corners_allowed".into()))?;
        if !(0..=7).contains(&max_empty_corners) {
            return Err(DfError("max_empty_corners_allowed out of range [0, 7]".into()));
        }
        Ok(Fossil {
            fossils: fossils.iter().map(|t| template(l, t)).collect(),
            overlays: overlays.iter().map(|t| template(l, t)).collect(),
            fossil_processors: processors(l, crate::valueprov::get(v, "fossil_processors")?)?,
            overlay_processors: processors(l, crate::valueprov::get(v, "overlay_processors")?)?,
            max_empty_corners: max_empty_corners as i32,
        })
    }
}

/// vanilla `FossilFeature.countEmptyCorners` (air, lava or water at the 8 box corners).
fn count_empty_corners(r: &WorldGenRegion, bb: &BoundingBox) -> i32 {
    let blk = super::blocks::blk();
    let mut n = 0;
    for x in [bb.min_x, bb.max_x] {
        for y in [bb.min_y, bb.max_y] {
            for z in [bb.min_z, bb.max_z] {
                let s = r.block(x, y, z);
                if s.is_air() || s.block() == blk.lava || s.block() == blk.water {
                    n += 1;
                }
            }
        }
    }
    n
}

impl FeatureImpl for Fossil {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let rotation = Rotation::random(rnd);
        let index = rnd.next_int_bound(self.fossils.len() as i32) as usize;
        let (base, overlay) = (&self.fossils[index], &self.overlays[index]);
        let (cx, cz) = (o.0 >> 4, o.2 >> 4);
        let bb = BoundingBox::new(cx * 16 - 16, r.min_y(), cz * 16 - 16, cx * 16 + 15 + 16, r.max_y(), cz * 16 + 15 + 16);
        let mut settings = PlaceSettings { rotation, bounding_box: Some(bb), explicit_random: true, ..PlaceSettings::default() };
        let size = base.size_rotated(rotation);
        let low = BlockPos::new(o.0 + (-size[0]) / 2, o.1, o.2 + (-size[2]) / 2);
        let mut lowest = o.1;
        for xs in 0..size[0] {
            for zs in 0..size[2] {
                lowest = lowest.min(r.height(crate::proto::Hm::OceanFloorWg, low.x + xs, low.z + zs));
            }
        }
        let target_y = (lowest - 15 - rnd.next_int_bound(10)).max(r.min_y() + 10);
        let target = base.zero_position_with_transform(BlockPos::new(low.x, target_y, low.z), Mirror::None, rotation);
        if count_empty_corners(r, &base.bounding_box(&settings, target)) > self.max_empty_corners {
            return false;
        }
        let mut level = RegionLevel::for_features(r);
        settings.processors = self.fossil_processors.to_vec();
        place_in_world(base, &mut level, target, target, &settings, rnd, UPDATE_NONE);
        settings.processors = self.overlay_processors.to_vec();
        place_in_world(overlay, &mut level, target, target, &settings, rnd, UPDATE_NONE);
        level.flush();
        r.template_features += 1;
        log_placement("fossil", base, target);
        true
    }
}

/// vanilla: `TemplateFeature.TemplateEntry`.
struct TemplateEntry {
    template: Arc<Template>,
    rotations: Vec<Rotation>,
}

/// vanilla: `TemplateFeature`.
pub struct TemplateFeature {
    templates: Weighted<TemplateEntry>,
    processors: Option<Processors>,
}

impl TemplateFeature {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<TemplateFeature> {
        let templates = Weighted::parse(crate::valueprov::get(v, "templates")?, |e| {
            let id = crate::valueprov::get(e, "id")?.as_str().ok_or_else(|| DfError("template id must be a string".into()))?;
            let rotations = match e.get("rotations") {
                None => Rotation::ALL.to_vec(),
                Some(Value::Array(a)) => {
                    let mut out = Vec::with_capacity(a.len());
                    for r in a {
                        let name = r.as_str().ok_or_else(|| DfError("rotation must be a string".into()))?;
                        out.push(
                            Rotation::ALL
                                .into_iter()
                                .find(|x| x.name() == name)
                                .ok_or_else(|| DfError(format!("unknown rotation {name}")))?,
                        );
                    }
                    out
                }
                Some(_) => return Err(DfError("rotations must be a list".into())),
            };
            Ok(TemplateEntry { template: template(l, id), rotations })
        })?;
        let processors = match v.get("processors") {
            None => None,
            Some(p) => Some(processors(l, p)?),
        };
        Ok(TemplateFeature { templates, processors })
    }
}

/// vanilla `TemplateFeature.getRotatedOffset`: `rotation.rotate(axis.getNegative())` unit vector
/// times half the (unrotated) template size along `axis`.
fn rotated_offset(rotation: Rotation, axis: Axis, t: &Template) -> (i32, i32, i32) {
    let (neg, len) = match axis {
        Axis::X => (Direction::West, t.size[0]),
        Axis::Y => (Direction::Down, t.size[1]),
        Axis::Z => (Direction::North, t.size[2]),
    };
    let (sx, sy, sz) = rotation.rotate(neg).step();
    let m = len / 2;
    (sx * m, sy * m, sz * m)
}

impl FeatureImpl for TemplateFeature {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        // getRandomOrThrow: vanilla throws on an empty list (rejected by its codec)
        let Some(entry) = self.templates.pick(rnd) else { return false };
        if entry.rotations.is_empty() {
            return false;
        }
        let rotation = entry.rotations[rnd.next_int_bound(entry.rotations.len() as i32) as usize];
        let t = &entry.template;
        let ox = rotated_offset(rotation, Axis::X, t);
        let oz = rotated_offset(rotation, Axis::Z, t);
        let pos = BlockPos::new(o.0 + ox.0 + oz.0, o.1 + ox.1 + oz.1, o.2 + ox.2 + oz.2);
        let mut settings = PlaceSettings { rotation, explicit_random: true, ..PlaceSettings::default() };
        if let Some(p) = &self.processors {
            settings.processors = p.to_vec();
        }
        let mut level = RegionLevel::for_features(r);
        let placed = place_in_world(t, &mut level, pos, pos, &settings, rnd, UPDATE_ALL);
        level.flush();
        r.template_features += placed as u32;
        if placed {
            log_placement("template", t, pos);
        }
        placed
    }
}
