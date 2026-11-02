//! Entity NBT (vanilla `Entity.saveWithoutId` / `load` + `EntityType.loadEntityRecursive`) and
//! the `entities/r.x.z.mca` chunk records (vanilla `EntityStorage`).
//!
//! Every key that mcrs does not model is kept in `EntityBase::raw` and written back, so
//! entities of any type (including ones mcrs does not simulate) round-trip without loss.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, List, Tag};
use mc_protocol::types::Vec3;
use uuid::Uuid;

use super::types::unknown::UnknownEntity;
use super::{Entity, EntityBase};

/// vanilla UUIDUtil.CODEC: int array of 4
pub fn uuid_tag(u: &Uuid) -> Tag {
    let v = u.as_u128();
    Tag::IntArray(vec![(v >> 96) as i32, (v >> 64) as i32, (v >> 32) as i32, v as i32])
}

pub fn uuid_from_tag(t: &Tag) -> Option<Uuid> {
    let a = t.as_int_array()?;
    if a.len() != 4 {
        return None;
    }
    let v = ((a[0] as u32 as u128) << 96) | ((a[1] as u32 as u128) << 64) | ((a[2] as u32 as u128) << 32) | (a[3] as u32 as u128);
    Some(Uuid::from_u128(v))
}

/// Keys of vanilla `Entity` (base) handled here.
const BASE_KEYS: &[&str] = &[
    "id",
    "Pos",
    "Motion",
    "Rotation",
    "fall_distance",
    "Fire",
    "Air",
    "OnGround",
    "Invulnerable",
    "PortalCooldown",
    "InvulnerableTime",
    "UUID",
    "Silent",
    "NoGravity",
    "Tags",
    "CustomNameVisible",
];

/// vanilla Entity.saveWithId (`id` + base + type-specific + preserved raw keys).
pub fn save(e: &Entity) -> Option<Compound> {
    if e.base.removed.is_some_and(|r| r.should_destroy()) {
        return None;
    }
    save_parts(&e.base, &*e.logic)
}

/// vanilla Entity.saveWithoutId-style NBT of an entity given as parts (also for entities that
/// are currently taken out of the store, e.g. a mob dying during its own tick).
pub fn save_parts<L: super::EntityLogic + ?Sized>(b: &super::EntityBase, logic: &L) -> Option<Compound> {
    let mut c = b.raw.clone();
    c.insert("id".into(), Tag::String(mc_data::registries::ENTITY_TYPE.name_of(b.kind.0 as u32)?.into()));
    c.insert("Pos".into(), Tag::List(List::Double(vec![b.pos.x, b.pos.y, b.pos.z])));
    c.insert("Motion".into(), Tag::List(List::Double(vec![b.delta.x, b.delta.y, b.delta.z])));
    c.insert("Rotation".into(), Tag::List(List::Float(vec![b.y_rot, b.x_rot])));
    c.insert("fall_distance".into(), Tag::Double(b.fall_distance));
    c.insert("Fire".into(), Tag::Short(b.remaining_fire_ticks as i16));
    c.insert("Air".into(), Tag::Short(b.data.int(super::data::base::AIR_SUPPLY) as i16));
    c.insert("OnGround".into(), Tag::Byte(b.on_ground as i8));
    c.insert("Invulnerable".into(), Tag::Byte(b.permanently_invulnerable as i8));
    c.insert("PortalCooldown".into(), Tag::Int(b.portal_cooldown));
    if b.invulnerable_time > 0 {
        c.insert("InvulnerableTime".into(), Tag::Int(b.invulnerable_time));
    } else {
        c.shift_remove("InvulnerableTime");
    }
    c.insert("UUID".into(), uuid_tag(&b.uuid));
    // vanilla CustomName (text component; the stored tag is kept when the name is unchanged)
    match b.data.get(super::data::base::CUSTOM_NAME) {
        Some(super::DataValue::OptComponent(Some(name))) => {
            let unchanged = c.get("CustomName").and_then(|t| mc_protocol::Component::from_nbt(t).ok()).is_some_and(|old| old == *name);
            if !unchanged {
                c.insert("CustomName".into(), name.to_nbt());
            }
        }
        _ => {
            c.shift_remove("CustomName");
        }
    }
    if b.data.bool(super::data::base::CUSTOM_NAME_VISIBLE) {
        c.insert("CustomNameVisible".into(), Tag::Byte(1));
    } else {
        c.shift_remove("CustomNameVisible");
    }
    if b.data.bool(super::data::base::SILENT) {
        c.insert("Silent".into(), Tag::Byte(1));
    } else {
        c.shift_remove("Silent");
    }
    if b.is_no_gravity() {
        c.insert("NoGravity".into(), Tag::Byte(1));
    } else {
        c.shift_remove("NoGravity");
    }
    if !b.tags.is_empty() {
        c.insert("Tags".into(), Tag::List(List::String(b.tags.clone())));
    } else {
        c.shift_remove("Tags");
    }
    logic.save(b, &mut c);
    Some(c)
}

fn vec3(c: &Compound, k: &str) -> Option<Vec3> {
    match c.get(k)? {
        Tag::List(List::Double(v)) if v.len() == 3 => Some(Vec3::new(v[0], v[1], v[2])),
        _ => None,
    }
}

/// vanilla EntityType.create + Entity.load. Unknown types become inert [`UnknownEntity`]s that
/// keep all their data. `None` if the record is unusable (no/unknown `id`, bad position).
pub fn load(c: &Compound, id: i32, seed: i64) -> Option<Entity> {
    let name = mc_registry::qualified(c.get("id")?.as_str()?);
    let kind = mc_data::EntityKind::from_name(&name)?;
    if name == "minecraft:player" {
        return None;
    }
    let pos = vec3(c, "Pos").unwrap_or(Vec3::ZERO);
    if !(pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite()) {
        tracing::warn!("skipping entity {name} with invalid position");
        return None;
    }
    // vanilla clamps to ±3.0000512E7 / ±2.0E7
    let pos = Vec3::new(pos.x.clamp(-3.0000512E7, 3.0000512E7), pos.y.clamp(-2.0E7, 2.0E7), pos.z.clamp(-3.0000512E7, 3.0000512E7));
    let (logic, simulated) = match super::types::create(kind, seed) {
        Some(l) => (l, true),
        None => (Box::new(UnknownEntity) as Box<dyn super::EntityLogic>, false),
    };
    let uuid = c.get("UUID").and_then(uuid_from_tag).unwrap_or_else(Uuid::new_v4);
    let mut base = EntityBase::new(kind, id, uuid, pos);
    logic.define_data(&mut base.data);
    let m = vec3(c, "Motion").unwrap_or(Vec3::ZERO);
    let clampm = |v: f64| if v.abs() > 10.0 { 0.0 } else { v };
    base.delta = Vec3::new(clampm(m.x), clampm(m.y), clampm(m.z));
    base.needs_sync = true;
    if let Some(Tag::List(List::Float(r))) = c.get("Rotation")
        && r.len() == 2
        && r.iter().all(|v| v.is_finite())
    {
        base.y_rot = r[0];
        base.x_rot = r[1];
        base.y_head_rot = r[0];
    }
    base.fall_distance = c.get("fall_distance").and_then(|v| v.as_f64()).unwrap_or(0.0);
    base.remaining_fire_ticks = c.get("Fire").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
    if let Some(a) = c.get("Air").and_then(|v| v.as_i32()) {
        base.data.set(super::data::base::AIR_SUPPLY, super::DataValue::Int(a));
    }
    base.on_ground = c.get("OnGround").and_then(|v| v.as_bool()).unwrap_or(false);
    base.permanently_invulnerable = c.get("Invulnerable").and_then(|v| v.as_bool()).unwrap_or(false);
    base.invulnerable_time = c.get("InvulnerableTime").and_then(|v| v.as_i32()).unwrap_or(0);
    base.portal_cooldown = c.get("PortalCooldown").and_then(|v| v.as_i32()).unwrap_or(0);
    if let Some(name) = c.get("CustomName").and_then(|t| mc_protocol::Component::from_nbt(t).ok()) {
        base.data.set(super::data::base::CUSTOM_NAME, super::DataValue::OptComponent(Some(name)));
    }
    if c.get("CustomNameVisible").and_then(|v| v.as_bool()).unwrap_or(false) {
        base.data.set(super::data::base::CUSTOM_NAME_VISIBLE, super::DataValue::Bool(true));
    }
    if c.get("Silent").and_then(|v| v.as_bool()).unwrap_or(false) {
        base.data.set(super::data::base::SILENT, super::DataValue::Bool(true));
    }
    if c.get("NoGravity").and_then(|v| v.as_bool()).unwrap_or(false) {
        base.set_no_gravity(true);
    }
    if let Some(Tag::List(List::String(t))) = c.get("Tags") {
        base.tags = t.clone();
    }
    let mut raw = c.clone();
    if simulated {
        for k in BASE_KEYS {
            raw.shift_remove(*k);
        }
        for k in logic.owned_keys() {
            raw.shift_remove(*k);
        }
        if logic.mob().is_some() {
            // vanilla LivingEntity + Mob keys (written back by save_mob_common)
            for k in super::living::LIVING_KEYS.iter().chain(super::ai::MOB_KEYS) {
                raw.shift_remove(*k);
            }
        }
    } else {
        // inert entities keep their whole record; only base keys are refreshed on save
        for k in ["id", "UUID"] {
            raw.shift_remove(k);
        }
    }
    base.raw = raw;
    let mut e = Entity { base, logic };
    if simulated {
        e.logic.load(&mut e.base, c);
    } else {
        tracing::debug!("unimplemented: entity type {name} is loaded inert (not simulated, saved unchanged)");
    }
    // vanilla clears the data dirty flags after load; spawn packets use non-default values
    let _ = e.base.data.pack_dirty();
    Some(e)
}

/// Parse an `entities/` chunk record (vanilla `EntityStorage.loadEntities`).
pub fn chunk_entities(record: &Compound) -> Vec<Compound> {
    match record.get("Entities") {
        Some(Tag::List(List::Compound(v))) => v.clone(),
        _ => Vec::new(),
    }
}

/// vanilla 26.3 `BlockState.CODEC`: the block id for a default state, else
/// `{id, properties}` (`FULL_CODEC`). Reading also accepts the pre-26.3 `{Name, Properties}`.
pub fn block_state_tag(s: mc_data::BlockState) -> Tag {
    let name = s.block().name().to_owned();
    if s == s.block().default_state() {
        return Tag::String(name);
    }
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(name));
    let props: Compound = s.properties().map(|(k, v)| (k.to_owned(), Tag::String(v.to_owned()))).collect();
    if !props.is_empty() {
        c.insert("properties".into(), Tag::Compound(props));
    }
    Tag::Compound(c)
}

/// Inverse of [`block_state_tag`] (unknown properties are ignored like a lenient decode).
pub fn block_state_from_tag(t: &Tag) -> Option<mc_data::BlockState> {
    let (name, props) = match t {
        Tag::String(n) => (n.as_str(), None),
        Tag::Compound(c) => {
            let n = c.get("id").or_else(|| c.get("Name"))?.as_str()?;
            let p = match c.get("properties").or_else(|| c.get("Properties")) {
                Some(Tag::Compound(p)) => Some(p),
                _ => None,
            };
            (n, p)
        }
        _ => return None,
    };
    let block = mc_data::Block::from_name(&mc_registry::qualified(name))?;
    let mut s = block.default_state();
    if let Some(p) = props {
        for (k, v) in p {
            if let Some(v) = v.as_str() {
                s = s.with(k, v).unwrap_or(s);
            }
        }
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_tags() {
        let u = Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap();
        assert_eq!(uuid_from_tag(&uuid_tag(&u)), Some(u));
    }

    #[test]
    fn unknown_entities_round_trip_verbatim() {
        // a type mcrs does not simulate (zombies are simulated since the gameplay-A mobs)
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:warden".into()));
        c.insert("Pos".into(), Tag::List(List::Double(vec![1.5, 64.0, -3.5])));
        c.insert("Health".into(), Tag::Float(17.0));
        c.insert("Brain".into(), Tag::Compound(Compound::new()));
        c.insert("UUID".into(), uuid_tag(&Uuid::from_u128(42)));
        let e = load(&c, 7, 1).unwrap();
        assert!(!e.logic.ticks());
        let s = save(&e).unwrap();
        for k in ["Health", "Brain", "id", "UUID"] {
            assert_eq!(s.get(k), c.get(k), "{k}");
        }
        assert_eq!(s.get("Pos"), c.get("Pos"));
    }

    #[test]
    fn simulated_zombie_round_trip() {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:zombie".into()));
        c.insert("Pos".into(), Tag::List(List::Double(vec![1.5, 64.0, -3.5])));
        c.insert("Health".into(), Tag::Float(17.0));
        c.insert("CanBreakDoors".into(), Tag::Byte(1));
        c.insert("UUID".into(), uuid_tag(&Uuid::from_u128(42)));
        let e = load(&c, 7, 1).unwrap();
        assert!(e.logic.ticks());
        assert!(e.logic.mob().is_some());
        assert_eq!(e.base.health(), 17.0);
        let s = save(&e).unwrap();
        for k in ["Health", "CanBreakDoors", "id", "UUID", "Pos"] {
            assert_eq!(s.get(k), c.get(k), "{k}");
        }
    }

    #[test]
    fn item_entity_round_trip() {
        let mut item = Compound::new();
        item.insert("id".into(), Tag::String("minecraft:dirt".into()));
        item.insert("count".into(), Tag::Int(3));
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:item".into()));
        c.insert("Pos".into(), Tag::List(List::Double(vec![0.5, 64.0, 0.5])));
        c.insert("Item".into(), Tag::Compound(item.clone()));
        c.insert("PickupDelay".into(), Tag::Short(7));
        c.insert("Age".into(), Tag::Short(100));
        c.insert("SomethingNew".into(), Tag::Int(1));
        let e = load(&c, 1, 1).unwrap();
        let it = e.logic_as::<super::super::types::item::ItemEntity>().unwrap();
        assert_eq!((it.item.count, it.pickup_delay, it.age), (3, 7, 100));
        let s = save(&e).unwrap();
        assert_eq!(s.get("Item"), Some(&Tag::Compound(item)));
        assert_eq!(s.get("SomethingNew"), Some(&Tag::Int(1)), "unknown keys survive");
    }
}
