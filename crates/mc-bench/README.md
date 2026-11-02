# mc-bench (`mcrs-bench`)

Java-vs-Rust benchmark harness: drives the official 26.3 `server.jar` and `mcrs` through the same
workloads with the same protocol bots and writes `mcrs-bench/1` result files, a Markdown report and
SVG charts. Methodology, workload definitions and how to run the full suite: **docs/benchmarks.md**.

```sh
tools/bench/run.sh bench/preliminary.toml            # build (git HEAD snapshot) + run + report
mcrs-bench report --dir bench-results --prefix preliminary
mcrs-bench gen-kernel --vanilla server.jar --seed 12345 --threads 8 --chunks 1000 [--stages noise-surface|terrain]
mcrs-bench bots --port 25565 --count 10 --view 8 --secs 30 [--walk]   # ad-hoc load against any server
mcrs-bench rpc --port 25681 --secret <40 chars> mcrs:metrics           # Management Protocol call
mcrs-bench region-dump world/dimensions/minecraft/overworld/region -8 -8 8 8 out/ [HEIGHTMAPS]
mcrs-bench sysinfo
```

## Modules

| File | What |
|---|---|
| `server.rs` | Server driver: isolated instance dir, identical `server.properties`, `systemd-run --user --scope` (MemoryMax, MemorySwapMax=0) + `taskset`, timestamped console capture, console commands with reply matching, readiness via Management Protocol `minecraft:server/status`, stop/kill |
| `mgmt.rs` | JSON-RPC 2.0 over WebSocket client (Bearer secret, TLS off) |
| `procmon.rs` | `/proc/<pid>/{stat,status,io}` sampler (CPU ticks, RSS, VmHWM, threads, read/write bytes) + host CPU (background-load detection) |
| `bot.rs` | tokio protocol bot (offline login, configuration, keep-alive/ping/teleport/chunk-batch answers, vanilla `ChunkTrackingView` geometry for view completion, walk / waypoint plans, wire byte and latency accounting) |
| `kernel.rs` | Rust side of the generation kernel (mc-worldgen stage API, same positions as `tools/bench/java/GenBench.java`) |
| `regiondump.rs` | Region files → mc-worldgen-diff dump format (correctness check) |
| `workloads.rs` | kernel, lifecycle (+ idle tick), join, players, explore, pregen, correctness |
| `results.rs`, `stats.rs` | schema types, recorder, mean/stddev/min/max, improvement formula |
| `report.rs`, `svg.rs` | Markdown report and hand-written SVG charts |
| `scenario.rs` | scenario TOML (`bench/*.toml`), spiral waypoints, pregen radius |

Java side: `tools/bench/java/GenBench.java` (built by `tools/bench/genbench.sh` against the user's
jar; development tool only). Correctness uses `tools/java-extractor/run.sh worldgen --status terrain`
and `mc-worldgen-diff`.

Tests: `cargo test -p mc-bench` (statistics, improvement formulas, view geometry vs vanilla counts,
spiral, scenario files parse, `/proc` sampling of itself, SVG well-formedness, schema output).
The end-to-end check is `tools/bench/run.sh bench/smoke.toml` (≈6 min, both servers).
