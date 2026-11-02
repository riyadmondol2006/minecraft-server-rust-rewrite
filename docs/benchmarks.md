# Benchmarks: official 26.3 server vs. mcrs

`mcrs-bench` (crate `crates/mc-bench`) drives the official `server.jar` and `mcrs` through
identical workloads and writes results in the `mcrs-bench/1` schema
(docs/bench-results-schema.md) plus a Markdown report with SVG charts. It never invents or
extrapolates numbers: every value is the mean of repetitions recorded in raw output, and a side
that cannot run a workload is reported as N/A with the reason.

## Quick start

```sh
# needs: ./server.jar (official 26.3), Java 25 at /usr/bin/java, systemd user session (optional)
tools/bench/run.sh bench/preliminary.toml        # builds (release) and runs; ~2–3 h
tools/bench/run.sh bench/smoke.toml              # 10-minute harness self-test, NOT a benchmark
# re-render the report from existing result files
$CARGO_TARGET_DIR/release/mcrs-bench report --dir bench-results --prefix preliminary
```

Outputs (scenario `name` = prefix):

| Path | Tracked | Content |
|---|---|---|
| `bench-results/<name>-<suite>.json` | yes | schema `mcrs-bench/1` per suite: generation, correctness, join, tick, network, lifecycle (read by the panel's Benchmarks page) |
| `bench-results/<name>-REPORT.md` | yes | comparison tables (Metric / Original Java / Rust Rewrite / Improvement), conditions, repeatability, command lines |
| `bench-results/charts/<name>-*.svg` | yes | generation throughput, CPU, RAM, TPS, MSPT, player scaling, view-distance scaling, network |
| `bench-results/raw/<run-id>/` | no (gitignored) | console logs with timestamps, `/proc` samples (CSV, 0.5 s), bot reports (JSON), kernel output, tick-query/metrics raw lines, machine load, sysinfo, exact command lines, scenario copy |

## Running the full suite on a quiet machine

1. Use a dedicated machine (no other builds, no desktop session load). Disable CPU frequency
   boost variance if you can (`cpupower frequency-set -g performance`), close browsers.
2. Check free RAM ≥ 16 GiB and disk ≥ 50 GiB (100 k-chunk worlds are several GiB each; every
   world is deleted after its run).
3. Adjust `bench/full.toml`: `server_cpus` (e.g. 8 physical cores for the servers), `bench_cpus`
   (separate cores for bots, set through `BENCH_CPUS`), `memory_max`, `java_args`.
4. `BENCH_CPUS=8-11 tools/bench/run.sh bench/full.toml` — 5 repetitions; kernel and pregen at
   1,000 / 10,000 / 100,000 chunks; join at view distances 8/16/24/32/48/64; 1–200 walking bots.
   Expect 8–12 hours. Workloads can be run alone by copying the file and deleting sections.
5. The report flags every workload during which the host had more than
   `noisy_background_cores` busy cores not used by the server (other processes, including the
   bots). On a quiet machine that list should be empty.

## What each workload does (and does not) compare

`tools/bench/run.sh` measures the committed HEAD. The preliminary run (commit `ee80a4c`) measured
an mcrs that generated biomes, noise terrain (aquifers, ore veins) and surface rules only — **no
carvers, structures, features, mobs/entities, redstone or full lighting**. Later commits add more
of the game (`b31d0f1`: full world pipeline, lighting, fluids, redstone); re-run to measure them
and keep the labels below in mind for whatever the measured commit still lacks. Workloads are therefore split into stage-equivalent ones (identical
work) and end-to-end ones (complete vanilla server vs. partial mcrs), and labelled as such.

| Workload | Java | mcrs | Equivalent? |
|---|---|---|---|
| **kernel** (`kernel_<N>_t<T>_chunks_per_s`) | `tools/bench/java/GenBench.java`: vanilla `doCreateBiomes` (chunk + 1-chunk margin) → `doFill` → `buildSurface` on a fixed pool of T threads, no scheduler, no I/O | `mcrs-bench gen-kernel --stages noise-surface`: mc-worldgen stage API (3×3 biomes memoized → `fill_noise` → `build_surface` → WG heightmaps) on T threads | **Yes** — same stages, same chunk positions (rep r: square of N chunks at x = r·4096), same CPU set, 1 warm-up rep discarded per process |
| kernel, mcrs terrain row | N/A (vanilla carvers need a WorldGenRegion) | `--stages terrain` = `ChunkGenerator::generate` as the server uses it (adds carvers + final chunk conversion) | Rust-only |
| **pregen** (`pregen_<N>_t<T>_*`) | N/A — vanilla has no pre-generation command | `mcrs:pregen/start` radius r ((2r+1)² ≥ N), `--threads T`, saves to disk | Rust-only |
| **explore** (`explore_<N>_*`) | one bot visits a deterministic spiral of waypoints (spacing = view distance 8) and waits at each until every chunk of the view has arrived; the server generates on demand | same bot, same path | **No** — Java runs its full pipeline (structures, carvers, features, light), mcrs terrain only. Measures end-to-end delivery. |
| **correctness** (`gen_exact_*_pct`) | reference: real DedicatedServer pipeline at status `terrain` (`tools/java-extractor/run.sh worldgen --status terrain`) | mcrs pregen output read back from its region files (status `minecraft:terrain`) | compared by `mc-worldgen-diff`; vanilla terrain includes structure terrain adaptation, mcrs does not |
| **join** (`join_v<V>_*`) | fresh world, server view-distance = V, bot requests V; timings from the play `login` packet; cold (generates) then warm (second bot) | same | not like-for-like for cold joins (generation work differs); Java clamps view distance to 32 — the effective radius sent is recorded |
| **lifecycle** / **idle** | startup (new + existing world), RSS/threads after start, 60 s idle tick window, `save-all flush`, `stop` | same | Java does more per tick (mobs, block ticks, light) |
| **players** (`players_<N>_*`) | N bots, each walking a straight line (heading 360°·i/N, 10 blocks/s, y = 300, creative flight), 10 s warm-up, 60 s window | same | not like-for-like (see above) |

Metric definitions:

- **TPS** (both): `time query gametime` before and after the window; Δticks / Δwall-seconds.
- **MSPT**: Java — `tick query` every 5 s (each reports the last 100 ticks; average = mean of
  window averages, P95/P99 = mean of window percentiles); mcrs — `mcrs:metrics` at the end of the
  window (percentiles over its last 1200 ticks = the 60 s window at 20 TPS). The percentile
  definitions differ; avg is comparable. (Cross-team request: `tick query` in mcrs.)
- **CPU / RSS / threads / disk I/O**: `/proc/<pid>/{stat,status,io}` sampled every 0.5 s;
  CPU = Δ(utime+stime); peak RSS = max(VmHWM, sampled VmRSS); disk = Δ`write_bytes`.
- **Bandwidth**: wire bytes (compressed, as received on the socket) per bot.
- **Improvement**: higher-is-better `(rust − java)/java`; lower-is-better `(java − rust)/java`;
  negative values are regressions and are shown as such.

## Conditions applied to both servers

- Same `server.properties` (only ports differ between scenarios): seed, `level-type=minecraft:normal`,
  `online-mode=false`, `white-list=false`, `gamemode=creative`, `allow-flight=true`,
  `pause-when-empty-seconds=0`, `spawn-protection=0`, `max-players=1000`, management server on
  `127.0.0.1` with a random 40-character secret and TLS off. Readiness = Management Protocol
  `minecraft:server/status` → `started: true`.
- CPU pinning with `taskset -c <server_cpus>` for servers and kernel processes; the harness and
  its bots run on `BENCH_CPUS`.
- Memory: each server runs in a transient `systemd-run --user --scope` with `MemoryMax` and
  `MemorySwapMax=0` (falls back to no limit, recorded, when unavailable); Java additionally gets
  `java_args` (heap).
- mcrs instances get `mcrs.toml`: `[limits] view-distance-cap = 64` (only matters above 32) and
  `[skins] enabled = false` (vanilla performs no skin lookups for offline players; with mcrs's
  default skin auto-fetch each offline login waited ~10 s in the smoke test).
- Java and mcrs runs never overlap; their order alternates per repetition.

## Known limitations of the harness

- Bots move once every 2 client ticks (10 Hz) instead of every tick. mcrs resets its
  "one position per tick" guard on its own server tick instead of on `client_tick_end` like
  vanilla 26.3, so a bot (or a real client) that sends one position per client tick is kicked
  with "Invalid move player packet" whenever two positions land in the same server tick.
  Reported as a cross-team request; switch `move_interval_ticks` to 1 once fixed.
- MSPT percentiles are not computed identically on both sides (see above).
- The kernel's Java side uses reflection into vanilla's private worldgen methods (same calls as
  the worldgen oracle); JIT warm-up is excluded by one discarded warm-up repetition.
- Host noise detection uses `/proc/stat` minus the server's own CPU, so bot CPU counts as
  background.

## Realistic personas (survival bots) — `bench/realistic.toml`

`[realistic]` scenarios replace the straight-line walking bots with seeded survival personas
(crates/mc-bench `pbot.rs` engine + `persona.rs` behaviours). Every bot speaks the protocol like
a vanilla 26.3 client at 20 Hz: one position packet per client tick with `client_tick_end`,
`player_input`/sprint commands, vanilla client movement physics (`LivingEntity.travel`, jump,
step-up, `Shapes.collide` with mc-data collision shapes; walking speed 4.317 m/s verified in a
unit test), `player_loaded` after the loading screen and after respawn, chunk batch acks, and a
client world model built from `level_chunk_with_light` + block updates (full sections near its
site, a 1 KiB/chunk surface summary elsewhere, so view 32 stays affordable).

| Persona | Does |
|---|---|
| explorer | sprints in a random heading, jumps steps, turns at walls/water/cliffs, eats; drives chunk generation |
| miner | staircases down to a random depth with survival dig timing (vanilla `getDestroyProgress` with the held tool's `minecraft:tool` rules and the server's block tags), strip-mines, places torches, picks up drops |
| builder | builds a 5×5 plank hut, digs a door, places chest/crafting table/furnace, chest round-trip, crafts sticks (container clicks with predicted hashed stacks), smelts raw iron, tears the hut down, moves on |
| fighter | summons zombies/skeletons/spiders/creepers/husks near its site every 25–55 s, fights with sword cooldown, eats, dies, respawns |
| redstoner | builds a lever→wire→lamp line and a button→wire→piston with `/fill`/`/setblock`, toggles them, checks the lamp/piston follow |
| chatter | strolls near spawn, chats, runs `/time query`, `/list`, `/msg`, `/give`, `/tp @s <player>`, `/me`, `/seed`, `/help` |
| afk | stands, looks around now and then |
| churn | plays 15–90 s, quits, comes back 2–10 s later (player data save/load every time) |
| storm (soak only) | 20 bots log in at the same moment, stay 30–60 s |

Bots are level-2 operators (ops.json, both servers) and fetch their starting kit with `/give`
(survival otherwise). Sites are placed deterministically around the world spawn (identical on
both servers when the world generation is identical), keep 20 blocks from other personas' sites,
and every decision comes from a per-bot SplitMix64 seeded by (scenario seed, bot name).
Natural mob spawning stays on (both servers simulate it; it is not deterministic).

Metrics per (view distance, player count, repetition): TPS (Δgametime), MSPT avg/P95/P99 and the
worst 100-tick P99 from vanilla `tick query` (mcrs implements the same command and window),
CPU avg/peak cores and core-seconds per minute, RSS avg/peak, RSS per player and per
player-view chunk (union of the bots' tracked views), chunk delivery latency (client side: from
the bot entering a chunk to each newly-in-view chunk arriving), downstream KiB/s per player,
login latency, rubber-band corrections, bots kicked, startup / `save-all flush` / stop times and
world size. A side stops scaling after a count where every repetition had mean TPS below
`degrade_tps` or lost more than half its bots (recorded as N/A with the reason).

```sh
# build the working tree (records HEAD + diff) and run; ~3–5 h on 8 server cores
MCRS_SOURCE=worktree BENCH_CPUS=10-15 tools/bench/run.sh bench/realistic.toml
```

## Real-user QA soak — `mcrs-bench soak` / `qa-compare`

```sh
B=$CARGO_TARGET_DIR/release
MIX=explorer=5,miner=5,builder=4,fighter=4,redstoner=3,chatter=3,afk=3,churn=3
taskset -c 10-12 $B/mcrs-bench soak --impl java --minutes 60 --mix $MIX --storm-every 600 --storm-size 20 \
  --restart-at 0.5 --kill-at 0.75 --port 25720 --mgmt-port 25721 --cpus 0-4 --memory-max 6G
taskset -c 13-15 $B/mcrs-bench soak --impl rust --minutes 60 --mix $MIX --storm-every 600 --storm-size 20 \
  --restart-at 0.5 --kill-at 0.75 --port 25722 --mgmt-port 25723 --cpus 5-9 --memory-max 4G --mcrs $B/mcrs
$B/mcrs-bench qa-compare bench-results/raw/qa-java-*/summary.json bench-results/raw/qa-rust-*/summary.json
```

Per bot it records kicks and lost connections (with reasons), rubber-band corrections,
command errors/no reply, chat echo, digs/placements confirmed or rejected, items picked up,
inventory resyncs, attacks/hits, damage, deaths (with death messages), container opens, crafts,
smelts, lever/button toggles, chunk latency, login time, bandwidth and — after every planned
restart, kill -9 and churn rejoin — persistence checks: confirmed block changes (a ledger),
inventory and position compared with what the server restored (losses after kill -9 are labelled
as such). The server side: TPS/MSPT every 15 s, players online, /proc CPU/RSS per server
instance, RSS slope after 10 minutes (leak indicator), restart/stop times, world size, and a scan
of the console log (moved wrongly/too quickly, can't keep up, panics/exceptions, unimplemented,
chunk/save errors, other WARN/ERROR). Findings go to docs/qa-findings.md.
