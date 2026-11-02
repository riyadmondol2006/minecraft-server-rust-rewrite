# Benchmark results schema (`mcrs-bench/1`)

The benchmark suite writes one JSON file per run into `bench-results/` (the panel's `bench-dir`).
The panel's Benchmarks page lists every `*.json` file, validates it (problems are shown, never
hidden) and renders a Java-vs-mcrs table. Files larger than 16 MiB are ignored. Missing values must
be `null` — never invent numbers.

```jsonc
{
  "schema": "mcrs-bench/1",              // required, exact string
  "suite": "chunk-generation",           // required, short id
  "title": "Chunk generation, radius 32", // optional display name
  "description": "…",                    // optional
  "timestamp": "2026-11-01T12:00:00Z",   // RFC 3339, optional
  "conditions": {                        // free-form; nested objects are shown as key: value lists
    "hardware": { "cpu": "…", "cores": 16, "ram_gb": 32 },
    "os": "Linux 6.x",
    "seed": "12345",
    "java": { "version": "25", "args": "-Xmx4G", "server": "26.3" },
    "rust": { "commit": "abc123", "profile": "release" },
    "world": "fresh, default preset",
    "duration_s": 300,
    "bots": 50
  },
  "metrics": [                           // required
    {
      "name": "chunks_per_sec",          // required, unique in the file
      "label": "Chunks generated / s",   // optional
      "unit": "chunks/s",
      "better": "higher",                // required: "higher" | "lower"
      "java": { "value": 412.5, "samples": [401.0, 415.2, 421.3], "stddev": 8.4 },
      "rust": { "value": 1880.0, "samples": [1850.0, 1902.0, 1888.0], "stddev": 21.0 }
      // either side may be null if it was not measured
    }
  ],
  "series": [                            // optional time series (reserved for charts)
    { "name": "mspt", "unit": "ms", "x_unit": "s", "java": [[0, 12.1], [1, 13.0]], "rust": [[0, 3.2]] }
  ],
  "notes": "…"                           // optional, shown under the table
}
```

The panel adds `comparison: {ratio: rust/java, winner: "rust"|"java"|"tie"|null}` per metric when
both values exist (`winner` respects `better`).

## Additive fields written by `mcrs-bench` (proposed by the bench agent)

All optional; files stay valid for the checks above. Unknown keys are ignored by the panel today.

| Where | Field | Meaning |
|---|---|---|
| side (`java`/`rust`) | `min`, `max` | smallest / largest sample |
| side | `n` | number of samples behind `value` (repetitions) |
| side | `na` | string: why `value` is `null` — the implementation cannot run the workload (e.g. "vanilla 26.3 has no pre-generation command") or every attempt failed (with the error). Show it instead of an empty cell. |
| metric | `group` | sub-section inside a suite (`generation-kernel`, `generation-server`, `correctness`, `join`, `tick-idle`, `players`, `network`, `lifecycle`) |
| metric | `note` | methodology caveat for this row (e.g. "not stage-equivalent: Java runs its full pipeline") — should be shown next to the row |
| `conditions` | `label` | run label that must be displayed prominently (e.g. "preliminary — shared, loaded machine") |
| `conditions` | `noisy_workloads` | workloads during which background load exceeded `noisy_threshold_cores`; non-empty = flag the results as noisy |
| `conditions` | `hardware`, `machine_load`/`load_summary`, `command_lines`, `server_properties`, `memory_limit`, `raw_dir` | environment record (nested objects/arrays) |

Improvement shown by the report generator: higher-is-better `(rust − java) / java`, lower-is-better
`(java − rust) / java`; negative = regression.
