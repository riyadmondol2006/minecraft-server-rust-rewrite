//! Dispatch for the feature types implemented outside `kinds.rs`.

use serde_json::Value;

use super::FeatureLoader;
use crate::density::parse::PResult;
use crate::random::Rng;
use crate::region::WorldGenRegion;

/// A feature type implementation (vanilla `Feature.place`).
pub trait FeatureImpl: Send + Sync {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool;
}

/// Parse a feature of type `t`; `None` = not implemented.
pub fn parse(l: &FeatureLoader, t: &str, v: &Value) -> PResult<Option<Box<dyn FeatureImpl>>> {
    use super::{f_misc as m, f_patch as p, f_simple as s};
    Ok(Some(match t {
        "minecraft:vegetation_patch" => Box::new(p::VegetationPatch::parse(l, v, false)?),
        "minecraft:waterlogged_vegetation_patch" => Box::new(p::VegetationPatch::parse(l, v, true)?),
        "minecraft:disk" => Box::new(p::Disk::parse(l, v)?),
        "minecraft:block_column" => Box::new(p::BlockColumn::parse(l, v)?),
        "minecraft:multiface_growth" => Box::new(p::MultifaceGrowth::parse(l, v)?),
        "minecraft:random_neighbor_spread" => Box::new(p::RandomNeighborSpread::parse(l, v)?),
        "minecraft:projected_random_patchy_square" => Box::new(p::ProjectedPatchySquare::parse(l, v)?),
        "minecraft:single_block_pillar" => Box::new(p::SingleBlockPillar::parse(l, v)?),
        "minecraft:lake" => Box::new(m::Lake::parse(l, v)?),
        "minecraft:spring_feature" => Box::new(m::Spring::parse(l, v)?),
        "minecraft:freeze_top_layer" => Box::new(m::FreezeTopLayer),
        "minecraft:monster_room" => Box::new(m::MonsterRoom),
        "minecraft:geode" => Box::new(m::Geode::parse(l, v)?),
        "minecraft:underwater_magma" => Box::new(s::UnderwaterMagma::parse(v)?),
        "minecraft:vines" => Box::new(s::Vines),
        "minecraft:bamboo" => Box::new(s::Bamboo::parse(v)?),
        "minecraft:block_blob" => Box::new(s::BlockBlob::parse(l, v)?),
        "minecraft:block_pile" => Box::new(s::BlockPile::parse(l, v)?),
        "minecraft:blue_ice" => Box::new(s::BlueIce),
        "minecraft:netherrack_replace_blobs" => Box::new(s::ReplaceBlobs::parse(l, v)?),
        "minecraft:replace_single_block" => Box::new(s::ReplaceSingleBlock::parse(l, v)?),
        "minecraft:fill_layer" => Box::new(s::FillLayer::parse(l, v)?),
        "minecraft:root_system" => Box::new(s::RootSystem::parse(l, v)?),
        "minecraft:tree" => Box::new(super::tree::Tree::parse(l, v)?),
        "minecraft:fallen_tree" => Box::new(super::tree::FallenTree::parse(l, v)?),
        "minecraft:sculk_patch" => Box::new(super::f_sculk::SculkPatch::parse(v)?),
        "minecraft:huge_fungus" => Box::new(super::f_nether_end::HugeFungus::parse(l, v)?),
        "minecraft:delta_feature" => Box::new(super::f_nether_end::Delta::parse(l, v)?),
        "minecraft:stepped_column_cluster" => Box::new(super::f_nether_end::SteppedColumnCluster::parse(l, v)?),
        "minecraft:end_spike" => Box::new(super::f_nether_end::EndSpike::parse(v)?),
        "minecraft:end_island" => Box::new(super::f_nether_end::EndIsland),
        "minecraft:chorus_plant" => Box::new(super::f_nether_end::ChorusPlant),
        "minecraft:end_gateway" => Box::new(super::f_nether_end::EndGateway::parse(v)?),
        "minecraft:end_platform" => Box::new(super::f_nether_end::EndPlatform),
        "minecraft:end_podium" => Box::new(super::f_nether_end::EndPodium::parse(v)?),
        "minecraft:void_start_platform" => Box::new(super::f_nether_end::VoidStartPlatform),
        "minecraft:huge_brown_mushroom" => Box::new(super::f_more::HugeMushroom::parse(l, v, false)?),
        "minecraft:huge_red_mushroom" => Box::new(super::f_more::HugeMushroom::parse(l, v, true)?),
        "minecraft:spike" => Box::new(super::f_more::Spike::parse(l, v)?),
        "minecraft:iceberg" => Box::new(super::f_more::Iceberg::parse(l, v)?),
        "minecraft:coral_tree" => Box::new(super::f_more::CoralTree::parse(l, v)?),
        "minecraft:coral_claw" => Box::new(super::f_more::CoralClaw::parse(l, v)?),
        "minecraft:speleothem" => Box::new(super::f_more::Speleothem::parse(l, v)?),
        "minecraft:speleothem_cluster" => Box::new(super::f_more::SpeleothemCluster::parse(l, v)?),
        "minecraft:large_dripstone" => Box::new(super::f_more::LargeDripstone::parse(l, v)?),
        "minecraft:fossil" => Box::new(super::f_template::Fossil::parse(l, v)?),
        "minecraft:template" => Box::new(super::f_template::TemplateFeature::parse(l, v)?),
        "minecraft:bonus_chest" => Box::new(super::f_bonus::BonusChest),
        _ => return Ok(None),
    }))
}
