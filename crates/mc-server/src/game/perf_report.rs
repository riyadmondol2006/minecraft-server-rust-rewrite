//! `mcrs:perf/report` (feature D, performance advisor): the tick monitor's phase timing and
//! profiles (`crate::perf_monitor`) plus a snapshot of the game state that explains load —
//! entity / block-entity counts per type and per chunk, loaded chunks per dimension and per
//! player, the generation pipeline, pending saves, network totals and the tunable settings.
//! Built on the tick thread (the panel polls it every few seconds; cost is O(entities +
//! block entities + players × view area)).

use std::collections::HashMap;

use mc_world::ChunkPos;
use serde_json::{Value, json};

use super::Game;

const TOP: usize = 10;

fn entity_name(k: u16) -> String {
    mc_data::registries::ENTITY_TYPE.name_of(k as u32).unwrap_or("unknown").to_string()
}

fn block_entity_name(k: i32) -> String {
    u32::try_from(k).ok().and_then(|k| mc_data::registries::BLOCK_ENTITY_TYPE.name_of(k)).unwrap_or("unknown").to_string()
}

fn by_count<K: Clone>(m: &HashMap<K, u64>) -> Vec<(K, u64)> {
    let mut v: Vec<(K, u64)> = m.iter().map(|(k, n)| (k.clone(), *n)).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1));
    v
}

pub fn report(g: &Game) -> Value {
    let names: Vec<String> = g.levels.iter().map(|l| l.name.clone()).collect();
    let tick = g.shared.perf.tick_report(entity_name, |li| names.get(li).cloned().unwrap_or_default());

    // ---- entities ----
    let mut ent_types: HashMap<u16, u64> = HashMap::new();
    let mut ent_chunks: HashMap<(usize, ChunkPos), (u64, HashMap<u16, u64>)> = HashMap::new();
    let mut ent_dims = serde_json::Map::new();
    for (li, l) in g.levels.iter().enumerate() {
        let mut n = 0u64;
        for h in l.entities.tick_snapshot() {
            let Some(e) = l.entities.get(h) else { continue };
            if e.base.removed.is_some() {
                continue;
            }
            n += 1;
            *ent_types.entry(e.base.kind.0).or_default() += 1;
            let c = ent_chunks.entry((li, e.base.chunk_pos())).or_default();
            c.0 += 1;
            *c.1.entry(e.base.kind.0).or_default() += 1;
        }
        ent_dims.insert(l.name.clone(), json!(n));
    }
    let ent_total: u64 = ent_types.values().sum();
    let mut hot: Vec<_> = ent_chunks.iter().collect();
    hot.sort_by_key(|x| std::cmp::Reverse(x.1.0));
    let entity_hotspots: Vec<Value> = hot
        .iter()
        .take(TOP)
        .map(|((li, c), (n, kinds))| {
            let top: Vec<Value> = by_count(kinds).into_iter().take(3).map(|(k, n)| json!({"type": entity_name(k), "count": n})).collect();
            json!({
                "dimension": names[*li], "chunk_x": c.x, "chunk_z": c.z, "block_x": c.x * 16 + 8, "block_z": c.z * 16 + 8,
                "count": n, "top_types": top,
                "entity_ticking": g.levels[*li].is_entity_ticking(*c),
            })
        })
        .collect();

    // ---- block entities ----
    let mut be_types: HashMap<i32, u64> = HashMap::new();
    let mut be_chunks: Vec<(usize, ChunkPos, u64, HashMap<i32, u64>)> = Vec::new();
    for (li, l) in g.levels.iter().enumerate() {
        for (cp, c) in l.chunks.iter() {
            if c.block_entities.is_empty() {
                continue;
            }
            let mut kinds: HashMap<i32, u64> = HashMap::new();
            for be in c.block_entities.values() {
                *be_types.entry(be.kind).or_default() += 1;
                *kinds.entry(be.kind).or_default() += 1;
            }
            be_chunks.push((li, *cp, c.block_entities.len() as u64, kinds));
        }
    }
    be_chunks.sort_by_key(|x| std::cmp::Reverse(x.2));
    let be_total: u64 = be_types.values().sum();

    // ---- chunks ----
    let mut loaded = serde_json::Map::new();
    let mut ticking = serde_json::Map::new();
    let mut in_flight = serde_json::Map::new();
    let mut pending_saves = 0usize;
    let mut pending_entity_saves = 0usize;
    for l in &g.levels {
        loaded.insert(l.name.clone(), json!(l.chunks.len()));
        ticking.insert(l.name.clone(), json!(l.entity_ticking_chunks().len()));
        in_flight.insert(l.name.clone(), json!(l.in_flight()));
        pending_saves += l.pending_saves.lock().len();
        pending_entity_saves += l.pending_entity_saves.lock().len();
    }
    let per_player: Vec<Value> = g
        .players
        .iter()
        .filter(|p| !p.removed)
        .map(|p| {
            let l = &g.levels[p.level];
            let (center, r) = p.view.unwrap_or((p.chunk_pos(), g.view_distance));
            let mut n = 0u64;
            for dx in -r..=r {
                for dz in -r..=r {
                    if l.chunks.contains_key(&ChunkPos::new(center.x + dx, center.z + dz)) {
                        n += 1;
                    }
                }
            }
            let cp = p.chunk_pos();
            json!({
                "name": p.profile.name, "uuid": p.profile.id, "dimension": l.name,
                "chunk_x": cp.x, "chunk_z": cp.z, "view_distance": r,
                "loaded_chunks_in_view": n, "view_area": (2 * r as i64 + 1).pow(2),
                "chunks_waiting_to_send": p.sender.pending.len(),
                "ping_ms": p.latency, "outbound_queued_bytes": p.out.queued_bytes(),
            })
        })
        .collect();

    // ---- configuration that the advisor may recommend changing ----
    let props = g.shared.props.read();
    let eng = &g.shared.engine;
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let metrics = g.shared.metrics.snapshot();
    let pregen: Vec<Value> = g.pregen.tasks.iter().map(|t| t.json()).collect();
    json!({
        "version": 1,
        "tick_number": g.tick,
        "paused": g.is_paused(),
        "tps": metrics["tps"],
        "mspt": metrics["mspt"],
        "tick": tick,
        "players_online": g.players.len(),
        "entities": {
            "total": ent_total,
            "players": g.players.len(),
            "by_dimension": ent_dims,
            "by_type": by_count(&ent_types).into_iter().take(TOP * 2).map(|(k, n)| json!({"type": entity_name(k), "count": n})).collect::<Vec<_>>(),
            "hotspots": entity_hotspots,
        },
        "block_entities": {
            "total": be_total,
            "by_type": by_count(&be_types).into_iter().take(TOP * 2).map(|(k, n)| json!({"type": block_entity_name(k), "count": n})).collect::<Vec<_>>(),
            "hotspots": be_chunks.iter().take(TOP).map(|(li, c, n, kinds)| json!({
                "dimension": names[*li], "chunk_x": c.x, "chunk_z": c.z, "block_x": c.x * 16 + 8, "block_z": c.z * 16 + 8, "count": n,
                "top_types": by_count(kinds).into_iter().take(3).map(|(k, n)| json!({"type": block_entity_name(k), "count": n})).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        },
        "chunks": {
            "loaded": loaded,
            "entity_ticking": ticking,
            "per_player": per_player,
        },
        "chunk_gen": {
            "in_flight": in_flight,
            "per_second": metrics["chunk_gen"]["per_second"],
            "completed_total": metrics["chunk_gen"]["completed_total"],
            "loaded_from_disk_total": metrics["chunks_loaded_from_disk_total"],
            "pregen_tasks": pregen,
        },
        "io": {
            "pending_chunk_saves": pending_saves,
            "pending_entity_saves": pending_entity_saves,
            "write_latency": Value::Null,
            "unavailable": ["region write/read latency (not instrumented yet)"],
        },
        "network": {
            "bytes_in_per_sec": metrics["net"]["bytes_in_per_sec"],
            "bytes_out_per_sec": metrics["net"]["bytes_out_per_sec"],
            "unavailable": ["per-player byte counters (not instrumented yet; per-player outbound backlog is in chunks.per_player)"],
        },
        "memory": { "rss_bytes": metrics["memory_rss_bytes"] },
        "config": {
            "view_distance": g.view_distance,
            "simulation_distance": g.simulation_distance,
            "view_distance_cap": eng.limits.view_distance_cap,
            "pause_when_empty_seconds": props.pause_when_empty_seconds,
            "network_compression_threshold": props.network_compression_threshold,
            "max_players": props.max_players,
            "cpu_cores": cores,
            "threads": {
                "chunk_gen_threads": eng.threads.chunk_gen_threads,
                "chunk_gen_threads_effective": eng.gen_threads(cores),
                "worker_threads": eng.threads.worker_threads,
                "io_threads": eng.threads.io_threads,
            },
            "cache": { "chunk_cache_size": eng.cache.chunk_cache_size, "region_cache_size": eng.cache.region_cache_size },
            "max_pregen_radius": eng.limits.max_pregen_radius,
        },
    })
}
