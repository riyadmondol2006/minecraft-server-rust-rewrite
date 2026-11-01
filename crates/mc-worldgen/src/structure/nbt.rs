//! NBT of structure starts and pieces (vanilla `StructureStart.createTag`,
//! `StructurePiece.createTag` + every `addAdditionalSaveData`), and the chunk `structures` tag.

use mc_nbt::{Compound, List, Tag};
use serde_json::Value;

use super::StructureGenerator;
use super::jigsaw::{JigsawJunction, PoolElement};
use super::piece::{PieceData, StructurePiece};
use super::start::StructureStart;
use super::template::{TemplateExtra, TemplatePiece};

pub fn put(c: &mut Compound, k: &str, v: impl Into<Tag>) {
    c.insert(k.to_string(), v.into());
}

/// vanilla: `StructureStart.createTag` for a valid start.
pub fn start_to_nbt(g: &StructureGenerator, s: &StructureStart) -> Compound {
    let mut c = Compound::new();
    put(&mut c, "id", g.reg.structures[s.structure].name.as_str());
    put(&mut c, "ChunkX", s.chunk.x);
    put(&mut c, "ChunkZ", s.chunk.z);
    put(&mut c, "references", s.references);
    let children: Vec<Compound> = s.pieces.iter().map(piece_to_nbt).collect();
    c.insert("Children".into(), Tag::List(if children.is_empty() { List::Empty } else { List::Compound(children) }));
    c
}

/// vanilla: `StructurePiece.createTag`.
pub fn piece_to_nbt(p: &StructurePiece) -> Compound {
    let mut c = Compound::new();
    put(&mut c, "id", format!("minecraft:{}", p.ty.id()));
    c.insert("BB".into(), Tag::IntArray(p.frame.bb.to_array().to_vec()));
    put(&mut c, "O", p.frame.orientation.map(|d| d.data_2d()).unwrap_or(-1));
    put(&mut c, "GD", p.gen_depth);
    match &p.data {
        PieceData::Jigsaw(d) => {
            put(&mut c, "PosX", d.position.x);
            put(&mut c, "PosY", d.position.y);
            put(&mut c, "PosZ", d.position.z);
            put(&mut c, "ground_level_delta", d.ground_level_delta);
            c.insert("pool_element".into(), Tag::Compound(pool_element_to_nbt(&d.element)));
            put(&mut c, "rotation", d.rotation.legacy_name());
            let j: Vec<Compound> = d.junctions.iter().map(junction_to_nbt).collect();
            c.insert("junctions".into(), Tag::List(if j.is_empty() { List::Empty } else { List::Compound(j) }));
            if d.liquid != super::template::LiquidSettings::ApplyWaterlogging {
                put(&mut c, "liquid_settings", d.liquid.name());
            }
        }
        PieceData::Template(t) => template_to_nbt(t, &mut c),
        PieceData::Stronghold(d) => super::structures::stronghold::save(p, d, &mut c),
        PieceData::Fortress(d) => super::structures::fortress::save(p, d, &mut c),
        PieceData::Mineshaft(d) => super::structures::mineshaft::save(p, d, &mut c),
        PieceData::Monument(d) => super::structures::monument::save(p, d, &mut c),
        PieceData::Scattered(d) => super::structures::scattered::save(p, d, &mut c),
        PieceData::BuriedTreasure => {}
    }
    c
}

fn junction_to_nbt(j: &JigsawJunction) -> Compound {
    let mut c = Compound::new();
    put(&mut c, "source_x", j.source_x);
    put(&mut c, "source_ground_y", j.source_ground_y);
    put(&mut c, "source_z", j.source_z);
    put(&mut c, "delta_y", j.delta_y);
    put(&mut c, "dest_proj", j.dest_projection.name());
    c
}

/// vanilla: `StructurePoolElement.CODEC` encoding.
pub fn pool_element_to_nbt(e: &PoolElement) -> Compound {
    let mut c = Compound::new();
    put(&mut c, "element_type", e.element_type());
    match e {
        PoolElement::Empty => {}
        PoolElement::Single { template, processors, projection, override_liquid, .. } => {
            put(&mut c, "location", template.as_str());
            c.insert("processors".into(), json_to_nbt(processors));
            put(&mut c, "projection", projection.name());
            if let Some(l) = override_liquid {
                put(&mut c, "override_liquid_settings", l.name());
            }
        }
        PoolElement::List { elements, projection } => {
            let list: Vec<Compound> = elements.iter().map(|e| pool_element_to_nbt(e)).collect();
            c.insert("elements".into(), Tag::List(List::Compound(list)));
            put(&mut c, "projection", projection.name());
        }
        PoolElement::Feature { feature, projection } => {
            c.insert("feature".into(), json_to_nbt(feature));
            put(&mut c, "projection", projection.name());
        }
    }
    c
}

/// Generic JSON → NBT (codec-encoded data: strings, ints, floats, objects and lists).
pub fn json_to_nbt(v: &Value) -> Tag {
    match v {
        Value::String(s) => Tag::String(s.clone()),
        Value::Bool(b) => Tag::Byte(*b as i8),
        Value::Number(n) => {
            if let Some(i) = n.as_i64()
                && let Ok(i) = i32::try_from(i)
            {
                Tag::Int(i)
            } else if let Some(i) = n.as_i64() {
                Tag::Long(i)
            } else {
                Tag::Float(n.as_f64().unwrap_or(0.0) as f32)
            }
        }
        Value::Array(a) => Tag::List(List::from_tags(a.iter().map(json_to_nbt).collect())),
        Value::Object(o) => {
            let mut c = Compound::new();
            for (k, v) in o {
                c.insert(k.clone(), json_to_nbt(v));
            }
            Tag::Compound(c)
        }
        Value::Null => Tag::Compound(Compound::new()),
    }
}

/// vanilla: `TemplateStructurePiece.addAdditionalSaveData` + subclass fields.
fn template_to_nbt(t: &TemplatePiece, c: &mut Compound) {
    put(c, "TPX", t.template_position.x);
    put(c, "TPY", t.template_position.y);
    put(c, "TPZ", t.template_position.z);
    put(c, "Template", t.template_name.as_str());
    match &t.extra {
        TemplateExtra::Igloo => put(c, "Rot", t.settings.rotation.legacy_name()),
        TemplateExtra::Shipwreck { beached, height_adjusted } => {
            put(c, "isBeached", *beached);
            put(c, "Rot", t.settings.rotation.legacy_name());
            put(c, "height_adjusted", *height_adjusted);
        }
        TemplateExtra::OceanRuin { biome_temp_warm, integrity, is_large } => {
            put(c, "Rot", t.settings.rotation.legacy_name());
            put(c, "Integrity", *integrity);
            put(c, "BiomeType", if *biome_temp_warm { "WARM" } else { "COLD" });
            put(c, "IsLarge", *is_large);
        }
        TemplateExtra::RuinedPortal(p) => super::structures::ruined_portal::save(t, p, c),
        TemplateExtra::EndCity { overwrite } => {
            put(c, "Rot", t.settings.rotation.legacy_name());
            put(c, "OW", *overwrite);
        }
        TemplateExtra::Mansion => {
            put(c, "Rot", t.settings.rotation.legacy_name());
            put(c, "Mi", t.settings.mirror.legacy_name());
        }
        TemplateExtra::NetherFossil => put(c, "Rot", t.settings.rotation.legacy_name()),
    }
}

/// Canonical text of a tag for comparisons (compound keys sorted; numbers compared by value).
pub fn canonical(t: &Tag) -> String {
    let mut s = String::new();
    canon_into(t, &mut s);
    s
}

fn canon_into(t: &Tag, s: &mut String) {
    use std::fmt::Write;
    match t {
        Tag::Compound(c) => {
            let mut keys: Vec<&String> = c.keys().collect();
            keys.sort();
            s.push('{');
            for k in keys {
                let _ = write!(s, "{k}:");
                canon_into(&c[k], s);
                s.push(',');
            }
            s.push('}');
        }
        Tag::List(l) => {
            s.push('[');
            for e in l.iter() {
                canon_into(&e, s);
                s.push(',');
            }
            s.push(']');
        }
        Tag::String(v) => {
            let _ = write!(s, "{v:?}");
        }
        Tag::IntArray(v) => {
            let _ = write!(s, "I{v:?}");
        }
        Tag::LongArray(v) => {
            let _ = write!(s, "L{v:?}");
        }
        Tag::ByteArray(v) => {
            let _ = write!(s, "B{v:?}");
        }
        other => {
            let _ = write!(s, "{}", other.as_f64().unwrap_or(f64::NAN));
        }
    }
}

// ------------------------------------------------------------------------------------- loading

/// NBT → JSON, the inverse of [`json_to_nbt`] for codec-encoded data (pool elements).
pub fn nbt_to_json(t: &Tag) -> Value {
    match t {
        Tag::String(s) => Value::String(s.clone()),
        Tag::Byte(b) => Value::from(*b as i64),
        Tag::Short(v) => Value::from(*v as i64),
        Tag::Int(v) => Value::from(*v as i64),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => Value::from(*v as f64),
        Tag::Double(v) => Value::from(*v),
        Tag::Compound(c) => Value::Object(c.iter().map(|(k, v)| (k.clone(), nbt_to_json(v))).collect()),
        Tag::List(l) => Value::Array(l.iter().map(|t| nbt_to_json(&t)).collect()),
        Tag::IntArray(a) => Value::Array(a.iter().map(|v| Value::from(*v as i64)).collect()),
        Tag::LongArray(a) => Value::Array(a.iter().map(|v| Value::from(*v)).collect()),
        Tag::ByteArray(a) => Value::Array(a.iter().map(|v| Value::from(*v as i64)).collect()),
    }
}

fn geti(c: &Compound, k: &str) -> i32 {
    c.get(k).and_then(|t| t.as_i32()).unwrap_or(0)
}

fn gets<'a>(c: &'a Compound, k: &str) -> &'a str {
    c.get(k).and_then(|t| t.as_str()).unwrap_or("")
}

fn getb(c: &Compound, k: &str) -> bool {
    c.get(k).and_then(|t| t.as_bool()).unwrap_or(false)
}

/// vanilla: `StructurePieceType.load` for every piece type (`None` = unknown or broken piece,
/// which vanilla logs and skips).
pub fn piece_from_nbt(g: &StructureGenerator, c: &Compound, chunk: mc_world::ChunkPos) -> Option<StructurePiece> {
    use super::geom::{BlockPos, BoundingBox, Direction, Mirror, Rotation};
    use super::piece::{Frame, PieceType};
    use super::structures::*;
    let id = gets(c, "id").strip_prefix("minecraft:").unwrap_or(gets(c, "id")).to_string();
    let ty = PieceType::from_id(&id)?;
    let bb = c.get("BB").and_then(|t| t.as_int_array()).and_then(BoundingBox::from_array)?;
    let o = geti(c, "O");
    let orientation = if o < 0 { None } else { Some(Direction::from_2d(o)) };
    let gen_depth = geti(c, "GD");
    let tm = &g.reg.templates;
    let rot = |k: &str| Rotation::from_legacy_name(gets(c, k)).unwrap_or(Rotation::None);
    let tp = BlockPos::new(geti(c, "TPX"), geti(c, "TPY"), geti(c, "TPZ"));
    let name = gets(c, "Template").to_string();
    let template = |location: &str, settings: super::template::PlaceSettings, extra: TemplateExtra| {
        let mut p = super::template::new_template_piece(ty, gen_depth, tm, location, &name, settings, tp, extra);
        p.frame.bb = bb;
        p
    };
    let data = match ty {
        PieceType::Jigsaw => {
            let element = super::jigsaw::PoolElement::parse(&nbt_to_json(c.get("pool_element")?), None).ok()?;
            let junctions = c
                .get("junctions")
                .and_then(|t| t.as_list())
                .map(|l| {
                    l.as_compounds()
                        .iter()
                        .filter_map(|j| {
                            Some(JigsawJunction {
                                source_x: geti(j, "source_x"),
                                source_ground_y: geti(j, "source_ground_y"),
                                source_z: geti(j, "source_z"),
                                delta_y: geti(j, "delta_y"),
                                dest_projection: super::jigsaw::Projection::parse(gets(j, "dest_proj")).ok()?,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let liquid = c
                .get("liquid_settings")
                .and_then(|t| t.as_str())
                .and_then(super::template::LiquidSettings::parse)
                .unwrap_or(super::template::LiquidSettings::ApplyWaterlogging);
            PieceData::Jigsaw(Box::new(super::jigsaw::PoolPiece {
                element: std::sync::Arc::new(element),
                position: BlockPos::new(geti(c, "PosX"), geti(c, "PosY"), geti(c, "PosZ")),
                ground_level_delta: geti(c, "ground_level_delta"),
                rotation: rot("rotation"),
                junctions,
                liquid,
            }))
        }
        PieceType::Igloo => return Some(template(&name, igloo::make_settings(rot("Rot"), &name), TemplateExtra::Igloo)),
        PieceType::ShipwreckPiece => {
            let extra = TemplateExtra::Shipwreck { beached: getb(c, "isBeached"), height_adjusted: getb(c, "height_adjusted") };
            return Some(template(&name, shipwreck::make_settings(rot("Rot")), extra));
        }
        PieceType::OceanRuin => {
            let warm = gets(c, "BiomeType") == "WARM";
            let integrity = c.get("Integrity").and_then(|t| t.as_f64()).map(|v| v as f32).unwrap_or(1.0);
            let extra = TemplateExtra::OceanRuin { biome_temp_warm: warm, integrity, is_large: getb(c, "IsLarge") };
            return Some(template(&name, ocean_ruin::make_settings(rot("Rot"), integrity, warm), extra));
        }
        PieceType::RuinedPortal => {
            let props = c.get("Properties").and_then(|t| t.as_compound())?;
            let pp = ruined_portal::PieceProps {
                placement: ruined_portal::VerticalPlacement::parse(gets(c, "VerticalPlacement")).ok()?,
                cold: getb(props, "cold"),
                mossiness: props.get("mossiness").and_then(|t| t.as_f64()).map(|v| v as f32).unwrap_or(0.0),
                air_pocket: getb(props, "air_pocket"),
                overgrown: getb(props, "overgrown"),
                vines: getb(props, "vines"),
                replace_with_blackstone: getb(props, "replace_with_blackstone"),
            };
            let size = tm.get(&name).size;
            let pivot = BlockPos::new(size[0] / 2, 0, size[2] / 2);
            let mirror = Mirror::from_legacy_name(gets(c, "Mirror")).unwrap_or(Mirror::None);
            let settings = ruined_portal::make_settings(&g.reg, mirror, rot("Rotation"), pivot, &pp);
            return Some(template(&name, settings, TemplateExtra::RuinedPortal(pp)));
        }
        PieceType::EndCityPiece => {
            let ow = getb(c, "OW");
            return Some(template(
                &format!("minecraft:end_city/{name}"),
                end_city::make_settings(ow, rot("Rot")),
                TemplateExtra::EndCity { overwrite: ow },
            ));
        }
        PieceType::WoodlandMansionPiece => {
            let mirror = Mirror::from_legacy_name(gets(c, "Mi")).unwrap_or(Mirror::None);
            return Some(template(
                &format!("minecraft:woodland_mansion/{name}"),
                mansion::make_settings(mirror, rot("Rot")),
                TemplateExtra::Mansion,
            ));
        }
        PieceType::NetherFossil => return Some(template(&name, nether_fossil::make_settings(rot("Rot")), TemplateExtra::NetherFossil)),
        PieceType::OceanMonumentBuilding => {
            let (nbb, no, data) = monument::regenerate(g.seed, chunk.x, chunk.z, &bb, orientation);
            return Some(StructurePiece {
                ty,
                frame: super::piece::Frame::new(nbb, Some(no)),
                gen_depth,
                data: PieceData::Monument(Box::new(data)),
            });
        }
        PieceType::BuriedTreasurePiece => PieceData::BuriedTreasure,
        PieceType::DesertPyramidPiece | PieceType::JunglePyramidPiece | PieceType::SwamplandHut => {
            PieceData::Scattered(scattered::load(ty, c)?)
        }
        _ if id.starts_with("ms") => PieceData::Mineshaft(mineshaft::load(c)?),
        _ if id.starts_with("sh") => PieceData::Stronghold(stronghold::load(&id, c)?),
        _ if id.starts_with("ne") => PieceData::Fortress(fortress::load(&id, c)?),
        _ => return None,
    };
    Some(StructurePiece { ty, frame: Frame::new(bb, orientation), gen_depth, data })
}

/// vanilla: `StructureStart.loadStaticStart` (`None` for `INVALID` or unknown structures).
pub fn start_from_nbt(g: &StructureGenerator, c: &Compound) -> Option<StructureStart> {
    let id = gets(c, "id");
    if id == "INVALID" {
        return None;
    }
    let structure = *g.reg.by_name.get(id)?;
    let chunk = mc_world::ChunkPos::new(geti(c, "ChunkX"), geti(c, "ChunkZ"));
    let pieces = c
        .get("Children")
        .and_then(|t| t.as_list())
        .map(|l| {
            l.as_compounds()
                .iter()
                .filter_map(|p| {
                    let piece = piece_from_nbt(g, p, chunk);
                    if piece.is_none() {
                        eprintln!("mc-worldgen: unknown or broken structure piece {} in {id}", gets(p, "id"));
                    }
                    piece
                })
                .collect()
        })
        .unwrap_or_default();
    Some(StructureStart { structure, chunk, references: geti(c, "references"), pieces })
}
