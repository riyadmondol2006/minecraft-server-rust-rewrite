# Feature D — Performance advisor (read-only)

Owner's spec section 6, "intelligent performance management". Scope as built after the coordinator's
scope cut: server-side tick instrumentation + `mcrs:perf/report`, and a **read-only** Performance page
in the panel with rule-based bottleneck detection and recommendations. **Approved automatic
optimizations (Apply / revert buttons) are NOT done** (dropped for time).

## Server: `mcrs:perf/report` (mcrs only)

Code: `crates/mc-server/src/perf_monitor.rs` (recording), `crates/mc-server/src/game/perf_report.rs`
(report), hooks in `game/mod.rs::{run, tick_server}` and `game/tick.rs::{tick_levels, tick_level,
tick_entities}` (one `lap.mark(...)` per phase, no behaviour change), route in `game/rpc.rs`, name in
`mgmt.rs::METHODS`. `mcrs:metrics` is unchanged.

Recording: each phase adds its wall time to a relaxed atomic. At the end of the tick, one short lock
stores the sample. Kept: the last 1,200 ticks, 900 per-second aggregates (15 min), the last 32 slow
ticks (> 50 ms) and the 10 worst of the last 15 minutes. Entities are timed one by one (type and
chunk) only on every 20th tick, and on every tick after a slow one, so a sustained overload is always
profiled.

Phases (`tick.phases[].key`, summed over dimensions; `other` = remainder): `messages`, `time_weather`,
`chunk_pipeline` (load/generation scheduling + results), `functions`, `ticking_update`, `block_ticks`,
`fluid_ticks`, `chunk_ticks` (spawning + random ticks), `tracking` (block-change broadcast + entity /
player tracking), `block_events`, `entities`, `block_entities`, `light`, `players` (connection ticks +
deferred actions), `pregen`, `unload`, `send_chunks` (chunk encoding/queueing = network flush),
`autosave`.

Report (JSON, top level): `tps`, `mspt` (from `mcrs:metrics`), `tick` {`mspt` avg 5 s / 1 m / 5 m / 15 m,
max; `phases` [{key, label, avg_ms_5s/1m/5m/15m, p95_ms_1m, max_ms_1m, share_1m}]; `slow_ticks`
{threshold_ms, last_1m, total, recent[], worst_15m[] each {tick, at_ms, total_ms, dominant,
dominant_ms, dominant_share, phases, entities, profiled, top_entity_types?, top_chunks?}};
`entity_profile` {by_type [{type, avg_count, avg_ms, us_per_entity, share}], by_chunk [...]}},
`entities` {total, by_dimension, by_type, hotspots [{dimension, chunk_x/z, block_x/z, count,
top_types, entity_ticking}]}, `block_entities` {total, by_type, hotspots}, `chunks` {loaded,
entity_ticking per dimension, per_player [{name, uuid, dimension, chunk_x/z, view_distance,
loaded_chunks_in_view, view_area, chunks_waiting_to_send, ping_ms, outbound_queued_bytes}]},
`chunk_gen` {in_flight per dimension, per_second, completed_total, loaded_from_disk_total,
pregen_tasks}, `io` {pending_chunk_saves, pending_entity_saves}, `network` {bytes in/out per s},
`memory`, `config` {view/simulation distance, cap, pause-when-empty, compression threshold,
threads (configured + effective), cache, max_pregen_radius}.

## Panel: advisor

Code: `crates/mc-panel/src/advisor.rs` (`collect` gathers the inputs, `analyze` is a pure rules
function, `markdown` writes the report), `crates/mc-panel/src/api/performance.rs`,
`web/src/pages/instance/Performance.tsx` (tab "Performance").

- `GET /api/v1/instances/{id}/performance` (viewer) → `{analysis {status, summary, bottlenecks[{severity,
  area, title, evidence[]}], recommendations[{severity, id, area, title, explanation, expected_effect,
  change}], unavailable[]}, perf, sample, host, memory_limit, java_tick}`.
- `GET /api/v1/instances/{id}/performance/report?format=md|json` → download.

Inputs: the latest `/proc` sample and the last 15 minutes of stored samples; host CPU split from two
`/proc/stat` reads 500 ms apart (busy, **steal**, iowait); `/proc/meminfo`; free disk; memory limit
(the cgroup limit, else Java `-Xmx`); `mcrs:perf/report` (mcrs) or the `tick query` result (Java);
world spawn from `level.dat`.

| Detection | Rule (thresholds) |
|---|---|
| Tick overload | 1-min avg MSPT > 50 ms critical; > 40 ms or p95 > 50 ms warning |
| Dominant phase | when overloaded: the top phases with ms |
| Slow-tick analysis | the worst 15-min ticks, each attributed to its dominant phase, weighted by ms |
| CPU steal (VPS) | steal ≥ 10 % warning, ≥ 25 % critical, plus a recommendation |
| Host CPU / iowait | busy ≥ 90 % critical; iowait ≥ 20 % warning |
| Tick thread CPU-bound | process at 85–150 % of one core while MSPT > 40 ms |
| Memory | RSS ≥ 70 % / 90 % of limit; host available < 10 %; growth: least-squares slope > 8 MiB/min over ≥ 5 min and +10 %, with the time until the limit is reached |
| Disk | free < 2 GiB or < 5 % critical; < 10 GiB or < 10 % warning; > 2,000 pending saves |
| Entity hotspot | ≥ 100 entities in a chunk (or ≥ 40 with > 10 ms entity ticking): position, types, measured ms |
| Chunk generation | players online, no pregen running, > 5 chunks/s generated and (queue ≥ 200 or busy in most recent samples) |
| Slow clients | > 4 MiB outbound backlog for a player |
| Block-entity hotspot | block entities > 5 ms per tick: busiest chunk |

Recommendations (each with explanation and expected effect, computed from the measurements):
lower **simulation-distance** S→S′ (when world simulation is > 30 % of an overloaded tick; S′ = the
largest distance whose area removes the excess over a 35 ms target, saving ≈ cost × (1 − area ratio));
lower **view-distance** V→V′ (same, from chunk sending / pipeline / light / tracking / unload cost,
with the number of loaded chunks saved); **pre-generate** radius R around spawn (R = farthest
overworld player + view + 16, rounded up to 16; chunk count and ETA at the current rate); raise
**chunk-gen-threads** (when fewer than cores − 1 and the host has spare CPU); **pause-when-empty**
(empty server still using CPU with pause = 0); **network-compression-threshold** (compression off
with > 1 MB/s out, or < 64 on a busy host); inspect an **entity hotspot** (farm) at x,z; **io-threads**
when autosave dominates the worst ticks; move off a host with CPU steal. Only these settings are ever
proposed; world generation and gameplay rules are never touched.

Official `server.jar` instances get process CPU/RAM, host CPU/steal, disk, and TPS/MSPT from
`tick query`. The rest is listed under "Not available" (tick phases, entity/chunk hotspots, chunk
queue, server-side network, slow-tick analysis).

## Evidence

- Unit tests: `cargo test -p mc-server --lib perf_monitor` (3: windows, slow-tick dominant phase,
  profiling after a slow tick) and `cargo test -p mc-panel --lib advisor` (10: healthy → no findings;
  view-bound overload → view-distance 16→11 that covers the excess; entity hotspot named with
  coordinates and measured saving + simulation-distance; exploring players → pregen radius 144 /
  83,521 chunks + gen threads 3→7; steal + memory critical + memory growth + low disk; idle server →
  pause-when-empty; Java → honest "unavailable" list + Markdown; idle pipeline ring ≠ exploration;
  slow-tick attribution by time; helpers).
- Live run (`run/featD/verify.sh`; panel on 127.0.0.1:8639 supervising a real debug mcrs on 25965/25966,
  view 16, sim 10, normal world): see "Live verification" below.

### Live verification (2026-11-02, this machine: 16 cores, other agents' load present)

Reports saved in `run/featD/out-run1/` (scenarios 1–2) and `run/featD/out/` (scenario 3), both as JSON
plus the downloaded Markdown report.

1. **Idle** (no players): MSPT 0.06 ms (1-min avg), no tick bottleneck; the only finding is real: the
   shared disk had 10.6 GiB free (< 5 % of the volume → critical).
2. **Entity load**: one bot at spawn, then 700 `summon minecraft:cow` through the panel console.
   The advisor reported **"Entity hotspot at x=-8 z=8 (191 entities)"**, evidence "158 × cow in chunk
   (-1, 0) … they cost 1.4 ms per tick (measured) … 843 entities in total; entity ticking 5.6 ms per
   tick", plus the recommendation "Check the cow farm / mob pile at x=-8 z=8" (expected −1.3 ms).
   The entity profile measured cows at 78 % of entity tick time (13 µs each). `entities` was the top
   phase (5.56 ms of 12.3 ms). The server was not overloaded (12 ms ticks), so correctly no
   view/simulation-distance change was proposed. Slow ticks were attributed per tick (219 ms 90 % in
   `chunk_pipeline`, 218 ms 89 % in `chunk_ticks`, 93 ms 74 % in `entities`).
3. **Fresh terrain**: a new world (seed 777001), 4 walking protocol bots (`mcrs-bench bots --walk
   --view 16`, `allow-flight=true`). After 40 s: **"Players are exploring new terrain faster than it is
   generated"**, with 1,457 queued chunks, 69 chunks/s and 500 chunks waiting to be sent, and
   "Pre-generate a radius of 48 chunks around spawn (9,409 chunks, ≈ 2 min)". After 65 s: 4,209 queued,
   140 chunks/s, 2,683 waiting, radius 64 (bots 22–23 chunks out + view 16 + margin). Top phases:
   `chunk_ticks` 5.4 ms, `chunk_pipeline` 1.9 ms (p95 10.8 ms). Process CPU 205–326 % with host
   busy 66–81 %, so no gen-threads increase was proposed (15 of 16 cores already).

Bugs found by the live run and fixed (each with a regression test): a "most slow ticks in X"
attribution that broke ties alphabetically (now weighted by ms); a false "exploring" finding from
the permanent ring of partly generated chunks in the pipeline at 0 chunks/s (now requires real
throughput); the pregen proposal used block instead of chunk coordinates for the centre. The runs
before these fixes still show the old wording ("mostly in `messages`", a spurious exploration
finding in scenario 2).

Not verified live: an overload (MSPT > 50 ms sustained) to trigger the view/simulation-distance
proposals on a real server. This machine stayed under budget with these loads; those rules are
covered by unit tests only. A Java instance on the page: covered by the unit test of the honest
"unavailable" output, not a live run.

## Not done / known gaps

- **Approved automatic optimizations** (Apply button, admin-only, audit log, one-click revert): not
  built (dropped by the scope cut). Recommendations carry a machine-readable `change` object
  (`file`, `key`, `current`, `proposed`, `live`) or a pregen `action`, ready for that step.
- Per-player network bytes and region-file read/write latency are not instrumented. That needs
  counters in `net/conn.rs` (`Outbound` / writer task) and timing around `RegionStorage::write_batch`
  in `game/level.rs` and the reads in `chunk/jobs.rs`. The report lists them under
  `network.unavailable` / `io.unavailable`.
- Per-type cost is measured for entities only; block entities and scheduled ticks have counts and
  hotspots but no per-type timing.
- Host-CPU steal is sampled over 500 ms when the page is requested, not as a stored history.
