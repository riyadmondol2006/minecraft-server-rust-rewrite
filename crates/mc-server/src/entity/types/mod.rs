//! Entity type registry: which vanilla types are simulated, and how to construct them.
//!
//! OWNERSHIP: agent A. Add a type = a file here + one arm in [`create`].

pub mod area_effect_cloud;
pub mod arrow;
pub mod experience_orb;
pub mod falling_block;
pub mod firework;
pub mod item;
pub mod minecart;
pub mod primed_tnt;
pub mod projectile;
pub mod thrown;
pub mod unknown;

use mc_data::EntityKind;

use super::EntityLogic;

/// A fresh logic object for `kind`, or `None` if mcrs does not simulate that type (callers keep
/// such entities as [`unknown::UnknownEntity`], preserved verbatim).
pub fn create(kind: EntityKind, seed: i64) -> Option<Box<dyn EntityLogic>> {
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32)?;
    Some(match name {
        "minecraft:item" => Box::new(item::ItemEntity::new(seed)),
        "minecraft:arrow" => Box::new(arrow::ArrowEntity::new(seed)),
        "minecraft:tnt" => Box::new(primed_tnt::PrimedTnt::default()),
        "minecraft:experience_orb" => Box::new(experience_orb::ExperienceOrb::new(seed)),
        "minecraft:falling_block" => Box::new(falling_block::FallingBlockEntity::default()),
        "minecraft:minecart" => Box::new(minecart::Minecart::default()),
        "minecraft:area_effect_cloud" => Box::new(area_effect_cloud::AreaEffectCloud::default()),
        "minecraft:firework_rocket" => Box::new(firework::FireworkRocket::new(seed)),
        "minecraft:trident" => Box::new(arrow::ArrowEntity::new_trident(seed)),
        other => {
            if let Some(k) = thrown::ThrownKind::from_entity(other) {
                return Some(Box::new(thrown::Thrown::new(k, seed)));
            }
            return crate::entity::mobs::create(other, seed);
        }
    })
}

pub fn kind(name: &str) -> EntityKind {
    EntityKind::from_name(name).unwrap_or_else(|| panic!("unknown vanilla entity type {name}"))
}
