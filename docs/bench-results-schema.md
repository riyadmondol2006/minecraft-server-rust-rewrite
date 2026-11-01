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
