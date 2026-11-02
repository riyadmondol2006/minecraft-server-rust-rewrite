//! Trees, huge mushrooms and huge fungi grown on a live level: vanilla `TreeGrower` (weighted
//! tree / mega-tree / flower-tree lists, `growTree`, `canGrow`, `getMinimumHeight`),
//! `MushroomBlock.growMushroom` and `FungusBlock.performBonemeal`, placing mc-worldgen's
//! configured features (`Feature.place` with the level random) through [`place_feature`].
//!
//! [`place_feature`] is the level-backed region adapter: the 3x3 chunks around the origin are
//! copied into proto chunks, mc-worldgen places the feature there with live-level semantics
//! (`NoiseChunkGenerator::place_feature_live`: real block entities, every write recorded) and the
//! writes are replayed on the level in order with their flags (vanilla `ServerLevel.setBlock`),
//! followed by scheduled ticks and block-entity data (beehive occupants).
//!
//! OWNERSHIP: gameplay (blocks).

use std::sync::Arc;

use mc_data::{Block, BlockState};
use mc_protocol::types::BlockPos;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;

use crate::block::PosExt;
use crate::block::flags;
use crate::block::ids as B;
use crate::game::ctx::Ctx;

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::warn!("unimplemented: {what}");
    }
}

/// vanilla `TreeGrower` (weighted feature lists + the shortest tree type).
pub struct Grower {
    pub trees: &'static [(&'static str, i32)],
    pub mega: &'static [(&'static str, i32)],
    pub flowers: &'static [(&'static str, i32)],
    pub shortest: Option<&'static str>,
}

pub static OAK: Grower = Grower {
    trees: &[("minecraft:oak", 9), ("minecraft:fancy_oak", 1)],
    mega: &[],
    flowers: &[("minecraft:oak_bees_005", 9), ("minecraft:fancy_oak_bees_005", 1)],
    shortest: Some("minecraft:oak"),
};
pub static SPRUCE: Grower = Grower {
    trees: &[("minecraft:spruce", 1)],
    mega: &[("minecraft:mega_spruce", 1), ("minecraft:mega_pine", 1)],
    flowers: &[],
    shortest: Some("minecraft:spruce"),
};
pub static MANGROVE: Grower = Grower {
    trees: &[("minecraft:mangrove", 15), ("minecraft:tall_mangrove", 85)],
    mega: &[],
    flowers: &[],
    shortest: Some("minecraft:mangrove"),
};
pub static AZALEA: Grower =
    Grower { trees: &[("minecraft:azalea_tree", 1)], mega: &[], flowers: &[], shortest: Some("minecraft:azalea_tree") };
pub static BIRCH: Grower =
    Grower { trees: &[("minecraft:birch", 1)], mega: &[], flowers: &[("minecraft:birch_bees_005", 1)], shortest: Some("minecraft:birch") };
pub static JUNGLE: Grower = Grower {
    trees: &[("minecraft:jungle_tree_no_vine", 1)],
    mega: &[("minecraft:mega_jungle_tree", 1)],
    flowers: &[],
    shortest: Some("minecraft:jungle_tree_no_vine"),
};
pub static ACACIA: Grower = Grower { trees: &[("minecraft:acacia", 1)], mega: &[], flowers: &[], shortest: Some("minecraft:acacia") };
pub static CHERRY: Grower = Grower {
    trees: &[("minecraft:cherry", 1)],
    mega: &[],
    flowers: &[("minecraft:cherry_bees_005", 1)],
    shortest: Some("minecraft:cherry"),
};
pub static DARK_OAK: Grower = Grower { trees: &[], mega: &[("minecraft:dark_oak", 1)], flowers: &[], shortest: None };
pub static PALE_OAK: Grower = Grower { trees: &[], mega: &[("minecraft:pale_oak_bonemeal", 1)], flowers: &[], shortest: None };
pub static POPLAR: Grower = Grower {
    trees: &[("minecraft:red_poplar", 1), ("minecraft:orange_poplar", 1), ("minecraft:yellow_poplar", 1)],
    mega: &[],
    flowers: &[],
    shortest: Some("minecraft:red_poplar"),
};

/// The `TreeGrower` of a sapling / propagule block (`Blocks` registrations).
pub fn grower_of(b: Block) -> Option<&'static Grower> {
    Some(match b.name() {
        "minecraft:oak_sapling" => &OAK,
        "minecraft:spruce_sapling" => &SPRUCE,
        "minecraft:birch_sapling" => &BIRCH,
        "minecraft:jungle_sapling" => &JUNGLE,
        "minecraft:acacia_sapling" => &ACACIA,
        "minecraft:cherry_sapling" => &CHERRY,
        "minecraft:dark_oak_sapling" => &DARK_OAK,
        "minecraft:pale_oak_sapling" => &PALE_OAK,
        "minecraft:mangrove_propagule" => &MANGROVE,
        "minecraft:poplar_sapling" => &POPLAR,
        "minecraft:azalea" | "minecraft:flowering_azalea" => &AZALEA,
        _ => return None,
    })
}

/// vanilla `WeightedList.getRandom` (`nextInt(totalWeight)`, nothing drawn when empty).
fn weighted(list: &'static [(&'static str, i32)], ctx: &mut Ctx) -> Option<&'static str> {
    let total: i32 = list.iter().map(|e| e.1).sum();
    if list.is_empty() || total <= 0 {
        return None;
    }
    let mut pick = ctx.level.random.next_int_bound(total);
    for (id, w) in list {
        pick -= w;
        if pick < 0 {
            return Some(id);
        }
    }
    None
}

/// vanilla `TreeGrower.hasFlowers`: a `#flowers` block in `pos ± (2, 1, 2)`.
fn has_flowers(ctx: &Ctx, pos: BlockPos) -> bool {
    for x in -2..=2 {
        for y in -1..=1 {
            for z in -2..=2 {
                if ctx.block_in_tag("minecraft:flowers", ctx.block_state(pos.offset(x, y, z)).block()) {
                    return true;
                }
            }
        }
    }
    false
}

/// The four saplings of a 2×2 square with their positions.
type Square = [(BlockState, BlockPos); 4];

/// vanilla `TreeGrower.findTwoByTwoSaplingPos` → (dx, dz, the four positions with their states).
fn two_by_two(ctx: &Ctx, state: BlockState, pos: BlockPos) -> Option<(i32, i32, Square)> {
    for dx in [0, -1] {
        for dz in [0, -1] {
            let ps = [pos.offset(dx, 0, dz), pos.offset(dx + 1, 0, dz), pos.offset(dx, 0, dz + 1), pos.offset(dx + 1, 0, dz + 1)];
            let around = ps.map(|p| (ctx.block_state(p), p));
            if around.iter().all(|(s, _)| s.block() == state.block()) {
                return Some((dx, dz, around));
            }
        }
    }
    None
}

/// vanilla `TreeGrower.canGrow` (draws the tree and mega-tree choices from the level random).
pub fn can_grow(ctx: &mut Ctx, g: &Grower, pos: BlockPos, state: BlockState) -> bool {
    let flowers = has_flowers(ctx, pos);
    let feature = if flowers && !g.flowers.is_empty() { weighted(g.flowers, ctx) } else { weighted(g.trees, ctx) };
    let mega = weighted(g.mega, ctx);
    if feature.is_none() && mega.is_some() {
        return two_by_two(ctx, state, pos).is_some();
    }
    true
}

/// vanilla `TreeGrower.getMinimumHeight`: the trunk placer's base height of the shortest tree
/// type (a `minecraft:tree` feature).
pub fn minimum_height(ctx: &Ctx, g: &Grower) -> Option<i32> {
    let id = g.shortest?;
    let j = ctx.data().registries.get_json("minecraft:worldgen/feature", id)?;
    if j.get("type").and_then(|t| t.as_str()).map(mc_registry::qualified).as_deref() != Some("minecraft:tree") {
        return None;
    }
    let cfg = j.get("config").unwrap_or(j);
    cfg.get("trunk_placer").and_then(|t| t.get("base_height")).and_then(|v| v.as_i64()).map(|v| v as i32)
}

/// vanilla `TreeGrower.growTree(level, generator, pos, state, level.random)`
pub fn grow_tree(ctx: &mut Ctx, g: &Grower, pos: BlockPos, state: BlockState) -> bool {
    if let Some(mega) = weighted(g.mega, ctx)
        && let Some((dx, dz, around)) = two_by_two(ctx, state, pos)
    {
        for (_, p) in around {
            remove_sapling(ctx, p);
        }
        if place_feature(ctx, mega, pos.offset(dx, 0, dz)) {
            return true;
        }
        for (s, p) in around {
            ctx.set_block(p, s, flags::UPDATE_NONE);
        }
        return false;
    }
    let flowers = has_flowers(ctx, pos);
    let feature = if flowers && !g.flowers.is_empty() { weighted(g.flowers, ctx) } else { weighted(g.trees, ctx) };
    let Some(feature) = feature else { return false };
    remove_sapling(ctx, pos);
    if place_feature(ctx, feature, pos) {
        return true;
    }
    ctx.set_block(pos, state, flags::UPDATE_NONE);
    false
}

/// vanilla `TreeGrower.removeSapling`: the fluid's legacy block, flags 818.
fn remove_sapling(ctx: &mut Ctx, pos: BlockPos) {
    let s = ctx.fluid_state(pos).create_legacy_block();
    ctx.set_block(pos, s, flags::UPDATE_SKIP_ALL_SIDEEFFECTS | flags::UPDATE_CLIENTS);
}

/// vanilla `MushroomBlock.growMushroom`
pub fn grow_mushroom(ctx: &mut Ctx, pos: BlockPos, state: BlockState) -> bool {
    let feature = if state.block() == B::BROWN_MUSHROOM { "minecraft:huge_brown_mushroom" } else { "minecraft:huge_red_mushroom" };
    // level.removeBlock(pos, false): the fluid's legacy block, flags 3
    let s = ctx.fluid_state(pos).create_legacy_block();
    ctx.set_block(pos, s, flags::UPDATE_ALL);
    if place_feature(ctx, feature, pos) {
        return true;
    }
    ctx.set_block(pos, state, flags::UPDATE_ALL);
    false
}

/// vanilla `FungusBlock.performBonemeal`: the planted huge fungus feature.
pub fn grow_fungus(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let feature = if state.block() == B::WARPED_FUNGUS { "minecraft:warped_fungus_planted" } else { "minecraft:crimson_fungus_planted" };
    place_feature(ctx, feature, pos);
}

// ---- the live-level adapter ------------------------------------------------------------------------

/// A noise generator for feature placement in levels without one (superflat overworld): the
/// level's dimension with the world seed, built once.
fn fallback_generator(ctx: &Ctx) -> Option<Arc<NoiseChunkGenerator>> {
    static CACHE: parking_lot::Mutex<Vec<(String, i64, Arc<NoiseChunkGenerator>)>> = parking_lot::Mutex::new(Vec::new());
    let dim = ctx.level.name.clone();
    let seed = ctx.world.seed;
    if let Some((_, _, g)) = CACHE.lock().iter().find(|(d, s, _)| *d == dim && *s == seed) {
        return Some(g.clone());
    }
    let source = crate::item::resources::source()?;
    let data = ctx.data();
    let g = match NoiseChunkGenerator::new(source.as_ref(), &dim, seed, |b| data.registries.biome_id(b)) {
        Ok(g) => Arc::new(g),
        Err(e) => {
            tracing::error!("feature placement generator for {dim}: {e}");
            return None;
        }
    };
    CACHE.lock().push((dim, seed, g.clone()));
    Some(g)
}

/// Copy a loaded chunk of the level into a proto chunk (blocks only; empty sections skipped).
fn snapshot(ctx: &Ctx, wgen: &NoiseChunkGenerator, cp: ChunkPos) -> mc_worldgen::proto::ProtoChunk {
    let mut proto = wgen.new_proto(cp);
    let min_y = ctx.level.dim.min_y;
    if let Some(c) = ctx.level.chunks.get(&cp) {
        for (si, sec) in c.data.chunk.sections.iter().enumerate() {
            if sec.non_empty_count == 0 {
                continue;
            }
            let y0 = min_y + si as i32 * 16;
            for y in 0..16u32 {
                for z in 0..16u32 {
                    for x in 0..16u32 {
                        let s = sec.get_block(x, y, z);
                        if !s.is_air() {
                            proto.set_raw(cp.x * 16 + x as i32, y0 + y as i32, cp.z * 16 + z as i32, s);
                        }
                    }
                }
            }
        }
    }
    proto.finish_terrain(&wgen.core.terrain.motion);
    proto
}

/// vanilla `ConfiguredFeature.place(level, generator, level.random, origin)` on the live level.
pub fn place_feature(ctx: &mut Ctx, id: &str, origin: BlockPos) -> bool {
    let wg = ctx.level.wg.clone();
    let fallback;
    let wgen: &NoiseChunkGenerator = match wg.noise.as_ref() {
        Some(g) => g,
        None => match fallback_generator(ctx) {
            Some(g) => {
                fallback = g;
                &fallback
            }
            None => return false,
        },
    };
    let Some(source) = crate::item::resources::source() else {
        once("feature placement without a resource source");
        return false;
    };
    let center = ChunkPos::new(origin.x >> 4, origin.z >> 4);
    let mut chunks: Vec<mc_worldgen::proto::ProtoChunk> = Vec::with_capacity(9);
    for dz in -1..=1 {
        for dx in -1..=1 {
            chunks.push(snapshot(ctx, wgen, ChunkPos::new(center.x + dx, center.z + dz)));
        }
    }
    let mut it = chunks.iter_mut();
    let refs: [&mut mc_worldgen::proto::ProtoChunk; 9] = std::array::from_fn(|_| it.next().expect("nine chunks"));
    let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    let result = wgen.place_feature_live(source.as_ref(), id, refs, &mut rng, (origin.x, origin.y, origin.z));
    ctx.level.random = rng;
    let (placed, writes, bes) = match result {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("feature {id}: {}", e.0);
            return false;
        }
    };
    replay(ctx, &writes, &bes);
    placed
}

/// Replay recorded feature writes on the live level (vanilla's `ServerLevel` calls, in order).
fn replay(ctx: &mut Ctx, writes: &[mc_worldgen::region::RegionWrite], bes: &[((i32, i32, i32), mc_worldgen::proto::BlockEntity)]) {
    use mc_worldgen::region::RegionWrite;
    for w in writes {
        match w {
            RegionWrite::Block { pos, state, flags } => {
                ctx.set_block(BlockPos::new(pos.0, pos.1, pos.2), *state, *flags);
            }
            RegionWrite::BlockTick { pos, block } => {
                ctx.schedule_tick(BlockPos::new(pos.0, pos.1, pos.2), *block, 0);
            }
            RegionWrite::FluidTick { pos, fluid } => {
                let kind = if fluid.contains("lava") { crate::fluid::FluidKind::Lava } else { crate::fluid::FluidKind::Water };
                ctx.schedule_fluid_tick(BlockPos::new(pos.0, pos.1, pos.2), kind.tick_type(), 0);
            }
            RegionWrite::Destroy { pos } => {
                ctx.destroy_block(BlockPos::new(pos.0, pos.1, pos.2), true, None, flags::UPDATE_LIMIT);
            }
        }
    }
    for (pos, be) in bes {
        let bees: Vec<i32> = be.extra.iter().filter(|(k, _)| k == "bee_ticks_in_hive").filter_map(|(_, v)| v.parse().ok()).collect();
        if bees.is_empty() {
            continue;
        }
        // BeehiveBlockEntity.Occupant.create(ticks): a bee, ticks in hive, min 600
        let p = BlockPos::new(pos.0, pos.1, pos.2);
        let Some(current) = ctx.level.block_entity(p).map(|b| b.save_without_metadata()) else { continue };
        let mut tag = current;
        let list: Vec<mc_nbt::Compound> = bees
            .iter()
            .map(|t| {
                let mut entity = mc_nbt::Compound::new();
                entity.insert("id".into(), mc_nbt::Tag::String("minecraft:bee".into()));
                let mut o = mc_nbt::Compound::new();
                o.insert("entity_data".into(), mc_nbt::Tag::Compound(entity));
                o.insert("ticks_in_hive".into(), mc_nbt::Tag::Int(*t));
                o.insert("min_ticks_in_hive".into(), mc_nbt::Tag::Int(600));
                o
            })
            .collect();
        tag.insert("bees".into(), mc_nbt::Tag::List(mc_nbt::List::Compound(list)));
        crate::block_entity::load_with_components(ctx, p, &tag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::InteractionResult;
    use crate::block::testkit::TestWorld;
    use mc_protocol::types::Direction;

    fn bonemeal_until(w: &mut TestWorld, p: usize, pos: BlockPos, gone: impl Fn(&TestWorld) -> bool) -> usize {
        for n in 1..=60 {
            w.give_main_hand(p, crate::item::ItemStack::of("minecraft:bone_meal", 64).unwrap());
            let r = w.use_item_on(p, pos, Direction::Up);
            assert!(r != InteractionResult::Fail);
            if gone(w) {
                return n;
            }
        }
        panic!("did not grow at {pos:?}");
    }

    fn count(w: &TestWorld, min: (i32, i32, i32), max: (i32, i32, i32), f: impl Fn(BlockState) -> bool) -> usize {
        let mut n = 0;
        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                for z in min.2..=max.2 {
                    if f(w.block(x, y, z)) {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    /// Bone meal grows saplings into trees (logs and leaves on the live level, sapling gone),
    /// 2×2 dark oak saplings into a dark oak, mushrooms into huge mushrooms, fungi into huge fungi.
    #[test]
    fn bonemeal_grows_trees_mushrooms_and_fungi() {
        let Some(mut w) = TestWorld::flat(2) else { return };
        let p = w.add_player("Gardener", (8.5, -60.0, 8.5), "creative");
        let y = -60;
        // oak (or fancy oak / bee variants without flowers around)
        w.set(0, y, 0, "minecraft:oak_sapling");
        bonemeal_until(&mut w, p, BlockPos::new(0, y, 0), |w| w.block(0, y, 0).block() != B::OAK_SAPLING);
        assert_eq!(w.block(0, y, 0).block(), B::OAK_LOG, "trunk at the sapling");
        let leaves = count(&w, (-4, y, -4), (4, y + 12, 4), |s| s.block() == B::OAK_LEAVES);
        assert!(leaves > 20, "{leaves} leaves");
        let s = w.block(0, y + 3, 0);
        assert!(s.block() == B::OAK_LOG || s.block() == B::OAK_LEAVES);
        // dark oak: four saplings
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            w.set(12 + dx, y, dz, "minecraft:dark_oak_sapling");
        }
        bonemeal_until(&mut w, p, BlockPos::new(12, y, 0), |w| w.block(12, y, 0).block() != B::DARK_OAK_SAPLING);
        let trunk = count(&w, (12, y, 0), (13, y, 1), |s| s.block() == B::DARK_OAK_LOG);
        assert_eq!(trunk, 4, "2×2 trunk");
        // huge red mushroom on mycelium
        w.set(0, y - 1, 14, "minecraft:mycelium");
        w.set(0, y, 14, "minecraft:red_mushroom");
        bonemeal_until(&mut w, p, BlockPos::new(0, y, 14), |w| w.block(0, y, 14).block() != B::RED_MUSHROOM);
        assert_eq!(w.block(0, y, 14).block(), B::MUSHROOM_STEM);
        assert!(count(&w, (-3, y, 11), (3, y + 15, 17), |s| s.block() == B::RED_MUSHROOM_BLOCK) > 10);
        // planted crimson fungus on crimson nylium
        w.set(14, y - 1, 14, "minecraft:crimson_nylium");
        w.set(14, y, 14, "minecraft:crimson_fungus");
        bonemeal_until(&mut w, p, BlockPos::new(14, y, 14), |w| w.block(14, y, 14).block() != B::CRIMSON_FUNGUS);
        assert_eq!(w.block(14, y, 14).block(), B::CRIMSON_STEM);
        assert!(count(&w, (11, y, 11), (17, y + 30, 17), |s| s.block() == B::NETHER_WART_BLOCK) > 5);
    }
}
