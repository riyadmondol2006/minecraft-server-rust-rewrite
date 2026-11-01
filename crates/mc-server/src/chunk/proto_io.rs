//! Proto chunks (generation statuses `terrain` / `features`) ⇄ vanilla chunk NBT.
//!
//! vanilla: `SerializableChunkData.copyOf` / `write` / `parse` for `ProtoChunk`s: sections
//! (blocks + biomes), every heightmap the chunk has (the `*_WG` ones included), `PostProcessing`,
//! `block_entities` (pending `DUMMY` placeholders and generated block entities), proto
//! `entities`, packed ticks (delay 0), `structures`. Keys mcrs does not model are kept.
//!
//! mc-worldgen's `ProtoChunk` has no constructor from saved data; the reverse direction rebuilds
//! it through its public API (`set_raw`, `finish_terrain`, `heightmap_update`), which reproduces
//! the saved state exactly: final heightmaps are recomputed from the blocks (vanilla keeps them
//! equal to the column tops) and the frozen `*_WG` heightmaps are restored value by value.

use std::collections::HashMap;

use mc_anvil::ChunkData;
use mc_data::{Block, BlockState};
use mc_nbt::{Compound, List, Tag};
use mc_world::{ChunkStatus, HeightmapType};
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::proto::{BlockEntity as ProtoBe, GenEntity, Hm, ProtoChunk, ScheduledTick};

/// A chunk between `terrain` and `features` (vanilla `ProtoChunk` + what it carries on disk).
#[derive(Clone)]
pub struct GenChunk {
    pub proto: ProtoChunk,
    /// Persisted status: `Terrain` or `Features`.
    pub status: ChunkStatus,
    /// Proto `entities` read from disk (written back unchanged, spawned at `full`).
    pub raw_entities: Vec<Compound>,
    /// Keys of the stored record mcrs does not model (`blending_data`, `UpgradeData`, ...).
    pub extra: Compound,
    pub inhabited_time: i64,
}

impl GenChunk {
    pub fn new(proto: ProtoChunk) -> GenChunk {
        GenChunk { proto, status: ChunkStatus::Terrain, raw_entities: Vec::new(), extra: Compound::new(), inhabited_time: 0 }
    }
}

/// Generator-internal biome index ⇄ synchronized registry id.
pub struct BiomeMap {
    pub to_registry: Vec<u16>,
    to_internal: HashMap<u16, u16>,
}

impl BiomeMap {
    pub fn new(generator: &NoiseChunkGenerator) -> BiomeMap {
        let to_registry = generator.core.biome_ids.clone();
        let to_internal = to_registry.iter().enumerate().map(|(i, &r)| (r, i as u16)).collect();
        BiomeMap { to_registry, to_internal }
    }
    pub fn internal(&self, registry_id: u16) -> Option<u16> {
        self.to_internal.get(&registry_id).copied()
    }
}

/// Keys of the stored record that [`gen_to_data`] writes itself.
const MODELLED_KEYS: &[&str] = &[
    "DataVersion",
    "xPos",
    "yPos",
    "zPos",
    "Status",
    "LastUpdate",
    "InhabitedTime",
    "isLightOn",
    "sections",
    "Heightmaps",
    "block_entities",
    "block_ticks",
    "fluid_ticks",
    "PostProcessing",
    "entities",
    "structures",
    "CarvingMask",
];

// ---- block entities ----------------------------------------------------------------------------

/// vanilla `BlockEntity.saveWithFullMetadata` for a block entity created during generation:
/// `id`/`x`/`y`/`z`, `components` (always written, empty), what the generator set (loot table,
/// spawner entity, bees, gateway exit) and the defaults vanilla's class writes for it.
pub fn proto_be_nbt(pos: (i32, i32, i32), be: &ProtoBe) -> Compound {
    let mut c = Compound::new();
    let Some(id) = be.id else {
        // vanilla WorldGenRegion.setBlock: pending placeholder, promoted from the block state
        c.insert("id".into(), Tag::String("DUMMY".into()));
        put_pos(&mut c, pos);
        return c;
    };
    let mut extra: Vec<(&str, &str)> = be.extra.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut take = |k: &str| -> Vec<String> {
        let mut out = Vec::new();
        extra.retain(|(ek, v)| {
            if *ek == k {
                out.push(v.to_string());
                false
            } else {
                true
            }
        });
        out
    };
    let bees = take("bee_ticks_in_hive");
    let exit = take("exit_portal");
    let exact = take("exact_teleport");
    // keys a template/structure set verbatim (SNBT); applied last like `loadWithComponents`
    let rest: Vec<(String, Tag)> = extra
        .iter()
        .filter_map(|(k, v)| mc_nbt::parse_snbt(v).ok().map(|t| (k.to_string(), t)))
        .collect();
    match id {
        "minecraft:mob_spawner" => {
            // vanilla BaseSpawner.save with the field defaults
            for (k, v) in [
                ("Delay", 20i16),
                ("MinSpawnDelay", 200),
                ("MaxSpawnDelay", 800),
                ("SpawnCount", 4),
                ("MaxNearbyEntities", 6),
                ("RequiredPlayerRange", 16),
                ("SpawnRange", 4),
            ] {
                c.insert(k.into(), Tag::Short(v));
            }
            if let Some(e) = &be.spawner_entity {
                let mut entity = Compound::new();
                entity.insert("id".into(), Tag::String(e.clone()));
                let mut sd = Compound::new();
                sd.insert("entity".into(), Tag::Compound(entity));
                c.insert("SpawnData".into(), Tag::Compound(sd));
            }
            c.insert("SpawnPotentials".into(), Tag::List(List::Empty));
        }
        "minecraft:beehive" | "minecraft:bee_nest" => {
            // vanilla BeehiveBlockEntity.saveAdditional; Occupant.create(ticks) = bee, min 600
            let list: Vec<Compound> = bees
                .iter()
                .map(|t| {
                    let mut entity = Compound::new();
                    entity.insert("id".into(), Tag::String("minecraft:bee".into()));
                    let mut o = Compound::new();
                    o.insert("entity_data".into(), Tag::Compound(entity));
                    o.insert("min_ticks_in_hive".into(), Tag::Int(600));
                    o.insert("ticks_in_hive".into(), Tag::Int(t.parse().unwrap_or(0)));
                    o
                })
                .collect();
            c.insert("bees".into(), Tag::List(if list.is_empty() { List::Empty } else { List::Compound(list) }));
        }
        "minecraft:end_gateway" => {
            // vanilla TheEndGatewayBlockEntity.saveAdditional
            c.insert("Age".into(), Tag::Long(0));
            if let Some(p) = exit.first().and_then(|s| parse_xyz(s)) {
                c.insert("exit_portal".into(), Tag::IntArray(vec![p.0, p.1, p.2]));
            }
            if exact.first().is_some_and(|s| s == "true") {
                c.insert("ExactTeleport".into(), Tag::Byte(1));
            }
        }
        _ => {}
    }
    if let Some(l) = &be.loot_table {
        // vanilla RandomizableContainer.trySaveLootTable (seed only when non-zero)
        c.insert("LootTable".into(), Tag::String(l.clone()));
        if be.loot_table_seed != 0 {
            c.insert("LootTableSeed".into(), Tag::Long(be.loot_table_seed));
        }
    }
    for (k, v) in rest {
        c.insert(k, v);
    }
    c.entry("components".to_owned()).or_insert(Tag::Compound(Compound::new()));
    c.insert("id".into(), Tag::String(id.into()));
    put_pos(&mut c, pos);
    c
}

fn put_pos(c: &mut Compound, (x, y, z): (i32, i32, i32)) {
    c.insert("x".into(), Tag::Int(x));
    c.insert("y".into(), Tag::Int(y));
    c.insert("z".into(), Tag::Int(z));
}

fn parse_xyz(s: &str) -> Option<(i32, i32, i32)> {
    let mut it = s.split(',').map(|v| v.trim().parse::<i32>());
    Some((it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?))
}

/// The reverse of [`proto_be_nbt`] for a stored block entity of a proto chunk.
fn nbt_to_proto_be(c: &Compound) -> Option<((i32, i32, i32), ProtoBe)> {
    let pos = (c.get("x")?.as_i32()?, c.get("y")?.as_i32()?, c.get("z")?.as_i32()?);
    let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("DUMMY");
    if id == "DUMMY" {
        return Some((pos, ProtoBe::dummy()));
    }
    let id = static_be_id(&mc_registry::qualified(id))?;
    let mut be = ProtoBe::dummy();
    be.id = Some(id);
    be.loot_table = c.get("LootTable").and_then(|t| t.as_str()).map(str::to_string);
    be.loot_table_seed = c.get("LootTableSeed").and_then(|t| t.as_i64()).unwrap_or(0);
    be.spawner_entity = c
        .get("SpawnData")
        .and_then(|t| t.as_compound())
        .and_then(|s| s.get("entity"))
        .and_then(|t| t.as_compound())
        .and_then(|e| e.get("id"))
        .and_then(|t| t.as_str())
        .map(str::to_string);
    for (k, v) in c.iter() {
        if matches!(k.as_str(), "id" | "x" | "y" | "z" | "LootTable" | "LootTableSeed") {
            continue;
        }
        // stored verbatim (SNBT, the structure adapter's convention); `proto_be_nbt` re-applies
        // these after its defaults, so a reloaded spawner/hive/gateway saves unchanged
        be.extra.push((k.clone(), mc_nbt::to_snbt(v)));
    }
    Some((pos, be))
}

fn static_be_id(id: &str) -> Option<&'static str> {
    let i = mc_data::registries::BLOCK_ENTITY_TYPE.id_of(id)?;
    mc_data::registries::BLOCK_ENTITY_TYPE.name_of(i)
}

// ---- entities ----------------------------------------------------------------------------------

/// Entity record of an entity added during generation (vanilla `ProtoChunk.addEntity` →
/// `Entity.save`). mcrs writes the fields generation sets; the entity system fills the rest
/// when the chunk is promoted.
pub fn gen_entity_nbt(e: &GenEntity) -> Compound {
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(e.id.into()));
    c.insert("Pos".into(), Tag::List(List::Double(vec![e.pos.0, e.pos.1, e.pos.2])));
    for (k, v) in &e.extra {
        match k.as_str() {
            // the end spike feature's fields (feature::f_nether_end)
            "yaw" => {
                let yaw = v.parse::<f32>().unwrap_or(0.0);
                c.insert("Rotation".into(), Tag::List(List::Float(vec![yaw, 0.0])));
            }
            "invulnerable" => {
                c.insert("Invulnerable".into(), Tag::Byte((v == "true") as i8));
            }
            "beam_target" => {
                if let Some(p) = parse_xyz(v) {
                    c.insert("beam_target".into(), Tag::IntArray(vec![p.0, p.1, p.2]));
                }
            }
            _ => {
                if let Ok(t) = mc_nbt::parse_snbt(v) {
                    c.insert(k.clone(), t);
                }
            }
        }
    }
    if e.id == "minecraft:end_crystal" {
        // vanilla EndCrystal.addAdditionalSaveData: ShowBottom (default true for spikes)
        c.entry("ShowBottom".to_owned()).or_insert(Tag::Byte(1));
    }
    c
}

// ---- ticks -------------------------------------------------------------------------------------

/// vanilla `SavedTick` codec `{i, x, y, z, t, p}`; proto ticks are saved with delay 0.
fn ticks_nbt(ticks: &[ScheduledTick]) -> List {
    if ticks.is_empty() {
        return List::Empty;
    }
    List::Compound(
        ticks
            .iter()
            .map(|t| {
                let mut c = Compound::new();
                c.insert("i".into(), Tag::String(t.kind.into()));
                c.insert("x".into(), Tag::Int(t.pos.0));
                c.insert("y".into(), Tag::Int(t.pos.1));
                c.insert("z".into(), Tag::Int(t.pos.2));
                c.insert("t".into(), Tag::Int(0));
                c.insert("p".into(), Tag::Int(t.priority));
                c
            })
            .collect(),
    )
}

fn ticks_from_nbt(list: &List, fluid: bool) -> Vec<ScheduledTick> {
    let mut out = Vec::new();
    for c in list.as_compounds() {
        let (Some(id), Some(x), Some(y), Some(z)) = (
            c.get("i").and_then(|v| v.as_str()),
            c.get("x").and_then(|v| v.as_i32()),
            c.get("y").and_then(|v| v.as_i32()),
            c.get("z").and_then(|v| v.as_i32()),
        ) else {
            continue;
        };
        let id = mc_registry::qualified(id);
        let kind = if fluid {
            mc_data::registries::FLUID.id_of(&id).and_then(|i| mc_data::registries::FLUID.name_of(i))
        } else {
            Block::from_name(&id).map(|b| b.name())
        };
        let Some(kind) = kind else { continue };
        let priority = c.get("p").and_then(|v| v.as_i32()).unwrap_or(0);
        out.push(ScheduledTick { pos: (x, y, z), kind, priority });
    }
    out
}

// ---- post-processing ---------------------------------------------------------------------------

/// vanilla `packOffsets`: one short list per section.
pub fn post_processing_nbt(sections: &[Vec<u16>]) -> Tag {
    Tag::List(List::List(
        sections.iter().map(|s| if s.is_empty() { List::Empty } else { List::Short(s.iter().map(|&v| v as i16).collect()) }).collect(),
    ))
}

/// Parse `PostProcessing` (lists of packed `x | y << 4 | z << 8` per section).
pub fn post_processing_from_nbt(raw: &Compound, sections: usize) -> Vec<Vec<u16>> {
    let mut out = vec![Vec::new(); sections];
    if let Some(Tag::List(List::List(lists))) = raw.get("PostProcessing") {
        for (i, l) in lists.iter().enumerate().take(sections) {
            if let List::Short(v) = l {
                out[i] = v.iter().map(|&s| s as u16).collect();
            }
        }
    }
    out
}

// ---- conversion ------------------------------------------------------------------------------

/// A proto chunk as vanilla saves it. `structures` is filled in by the caller.
pub fn gen_to_data(g: &GenChunk, biomes: &BiomeMap) -> ChunkData {
    let p = &g.proto;
    let mut chunk = p.to_chunk(&biomes.to_registry, g.status);
    chunk.inhabited_time = g.inhabited_time;
    let block_entities = p.block_entities.iter().map(|(pos, be)| proto_be_nbt(*pos, be)).collect();
    let mut raw = g.extra.clone();
    raw.insert("PostProcessing".into(), post_processing_nbt(&p.post_processing));
    let mut ents: Vec<Compound> = g.raw_entities.clone();
    ents.extend(p.entities.iter().map(gen_entity_nbt));
    raw.insert("entities".into(), Tag::List(if ents.is_empty() { List::Empty } else { List::Compound(ents) }));
    ChunkData { chunk, block_entities, block_ticks: ticks_nbt(&p.block_ticks), fluid_ticks: ticks_nbt(&p.fluid_ticks), raw_extra: raw }
}

/// Rebuild a proto chunk from a stored record at status `terrain` or `features`.
pub fn data_to_gen(d: ChunkData, generator: &NoiseChunkGenerator, biomes: &BiomeMap) -> Result<GenChunk, String> {
    let pos = d.chunk.pos;
    let core = &generator.core;
    if d.chunk.min_y != core.dim_min_y || d.chunk.height() != core.dim_height as u32 {
        return Err("stored chunk geometry does not match the dimension".into());
    }
    let mut p = generator.new_proto(pos);
    let min_y = core.dim_min_y;
    for (si, sec) in d.chunk.sections.iter().enumerate() {
        if !sec.has_only_air() {
            for (i, v) in sec.blocks.to_values().into_iter().enumerate() {
                if v != BlockState::AIR.0 {
                    let s = BlockState::from_id(v as u32).ok_or_else(|| format!("invalid block state id {v}"))?;
                    p.set_raw((i & 15) as i32, min_y + si as i32 * 16 + (i >> 8) as i32, ((i >> 4) & 15) as i32, s);
                }
            }
        }
        for (i, b) in sec.biomes.to_values().into_iter().enumerate() {
            let internal = biomes.internal(b).ok_or_else(|| {
                format!("chunk {pos}: biome id {b} is not produced by this dimension's generator (data pack changed?)")
            })?;
            let (y, z, x) = (i >> 4, (i >> 2) & 3, i & 3);
            p.biomes[((si * 4 + y) * 4 + z) * 4 + x] = internal;
        }
    }
    let preds = &core.terrain.motion;
    // final heightmaps are live from `terrain` on (vanilla heightmapsAfter); they equal the
    // column tops, so priming reproduces them
    p.finish_terrain(preds);
    // frozen worldgen heightmaps: restore the stored values
    let stone = BlockState::parse("minecraft:stone").unwrap_or(BlockState::AIR);
    for t in Hm::WORLDGEN {
        let Some(h) = d.chunk.heightmap(t.world_type()) else { continue };
        p.create_heightmap_unprimed(t);
        for z in 0..16 {
            for x in 0..16 {
                let first = min_y + h.heights[(x + z * 16) as usize] as i32;
                if first > min_y {
                    p.heightmap_update(t, x, first - 1, z, stone, preds);
                }
            }
        }
    }
    p.post_processing = post_processing_from_nbt(&d.raw_extra, p.post_processing.len());
    for c in &d.block_entities {
        if let Some((bp, be)) = nbt_to_proto_be(c) {
            p.set_block_entity(bp, be);
        }
    }
    p.block_ticks = ticks_from_nbt(&d.block_ticks, false);
    p.fluid_ticks = ticks_from_nbt(&d.fluid_ticks, true);
    let raw_entities = d.raw_extra.get("entities").and_then(|t| t.as_list()).map(|l| l.as_compounds().to_vec()).unwrap_or_default();
    let mut extra = d.raw_extra;
    for k in MODELLED_KEYS {
        extra.shift_remove(*k);
    }
    Ok(GenChunk { proto: p, status: d.chunk.status, raw_entities, extra, inhabited_time: d.chunk.inhabited_time })
}

/// Heightmaps a `full` chunk keeps (vanilla `LevelChunk(level, protoChunk)` copies only
/// `ChunkStatus.FULL.heightmapsAfter()`).
pub fn keep_final_heightmaps(chunk: &mut mc_world::Chunk) {
    chunk.heightmaps.retain(|h| !matches!(h.kind, HeightmapType::WorldSurfaceWg | HeightmapType::OceanFloorWg));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_entity_nbt_round_trip() {
        let mut be = ProtoBe::dummy();
        be.id = Some("minecraft:chest");
        be.loot_table = Some("minecraft:chests/simple_dungeon".into());
        be.loot_table_seed = -42;
        let c = proto_be_nbt((1, 2, 3), &be);
        assert_eq!(c.get("LootTableSeed"), Some(&Tag::Long(-42)));
        assert_eq!(c.get("components"), Some(&Tag::Compound(Compound::new())));
        let (pos, back) = nbt_to_proto_be(&c).unwrap();
        assert_eq!(pos, (1, 2, 3));
        assert_eq!(proto_be_nbt(pos, &back), c, "reloaded block entity saves unchanged");
        let d = proto_be_nbt((0, 0, 0), &ProtoBe::dummy());
        assert_eq!(d.get("id"), Some(&Tag::String("DUMMY".into())));
        assert!(nbt_to_proto_be(&d).unwrap().1.id.is_none());
    }

    #[test]
    fn spawner_hive_gateway_defaults() {
        let mut s = ProtoBe::dummy();
        s.id = Some("minecraft:mob_spawner");
        s.spawner_entity = Some("minecraft:zombie".into());
        let c = proto_be_nbt((0, 0, 0), &s);
        assert_eq!(c.get("Delay"), Some(&Tag::Short(20)));
        assert_eq!(c.get("MaxSpawnDelay"), Some(&Tag::Short(800)));
        let back = nbt_to_proto_be(&c).unwrap().1;
        assert_eq!(proto_be_nbt((0, 0, 0), &back), c);
        let mut h = ProtoBe::dummy();
        h.id = Some("minecraft:bee_nest");
        h.extra.push(("bee_ticks_in_hive".into(), "123".into()));
        let c = proto_be_nbt((0, 0, 0), &h);
        let bees = c.get("bees").and_then(|t| t.as_list()).unwrap().as_compounds();
        assert_eq!(bees[0].get("ticks_in_hive"), Some(&Tag::Int(123)));
        let mut g = ProtoBe::dummy();
        g.id = Some("minecraft:end_gateway");
        g.extra.push(("exit_portal".into(), "1,2,3".into()));
        g.extra.push(("exact_teleport".into(), "true".into()));
        let c = proto_be_nbt((0, 0, 0), &g);
        assert_eq!(c.get("exit_portal"), Some(&Tag::IntArray(vec![1, 2, 3])));
        assert_eq!(c.get("ExactTeleport"), Some(&Tag::Byte(1)));
    }

    #[test]
    fn ticks_and_post_processing_round_trip() {
        let t = vec![ScheduledTick { pos: (1, -5, 3), kind: "minecraft:water", priority: 0 }];
        let back = ticks_from_nbt(&ticks_nbt(&t), true);
        assert_eq!(back, t);
        let pp = vec![vec![1u16, 0x123], Vec::new(), vec![7]];
        let mut raw = Compound::new();
        raw.insert("PostProcessing".into(), post_processing_nbt(&pp));
        assert_eq!(post_processing_from_nbt(&raw, 3), pp);
    }

    #[test]
    fn crystal_entity_fields() {
        let e = GenEntity {
            id: "minecraft:end_crystal",
            pos: (0.5, 77.0, 0.5),
            extra: vec![("yaw".into(), "90.5".into()), ("invulnerable".into(), "true".into()), ("beam_target".into(), "0,128,0".into())],
        };
        let c = gen_entity_nbt(&e);
        assert_eq!(c.get("Rotation"), Some(&Tag::List(List::Float(vec![90.5, 0.0]))));
        assert_eq!(c.get("Invulnerable"), Some(&Tag::Byte(1)));
        assert_eq!(c.get("beam_target"), Some(&Tag::IntArray(vec![0, 128, 0])));
    }
}
