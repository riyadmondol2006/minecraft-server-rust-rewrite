# `mcrs.toml` — mcrs engine configuration

Lives next to `server.properties` in the server directory. `server.properties` keeps all vanilla
settings; `mcrs.toml` holds engine-only tuning. The panel edits it format-preservingly (comments,
order and unknown sections such as `[skins]` are kept) and validates the keys below. Proposed by the
panel agent; the server agent owns the implementation (see the cross-team request in STATUS.md).
Missing keys mean "engine default".

```toml
[threads]
worker-threads = 0        # async network workers; 0 = number of CPU cores
chunk-gen-threads = 0     # world generation workers; 0 = cores - 1 (min 1)
io-threads = 2            # region file IO threads (1-64)
lighting-threads = 0      # accepted but NOT effective (mcrs lights on the tick thread)

[cache]
chunk-cache-size = 4096   # chunks kept after leaving every player's view (0-1000000)
region-cache-size = 256   # open region file handles (8-65536)

[storage]
compression-level = 6     # deflate level for chunk data, 1-9 (algorithm = region-file-compression)
network-compression-level = 6 # zlib level for compressed packets, 1-9

[limits]
view-distance-cap = 32    # max view/simulation distance accepted, 2-64 (vanilla clamps at 32)
max-pregen-radius = 4000  # largest radius (chunks) accepted by mcrs:pregen/start

[world]
bonus-chest = false       # bonus chest at spawn when mcrs creates a NEW world

[metrics]
enabled = true            # serve mcrs:metrics

[logging]                 # docs/logging.md (MCRS_LOG / MCRS_DEBUG_LOG override the levels)
console-level = "info"    # console filter: a level or directives ("info,mc_server::net=debug")
file-level = "info"       # logs/latest.log filter (vanilla format, rotated like vanilla)
debug-file = true         # write logs/debug.log (module, thread, ms timestamps)
debug-level = "debug"     # logs/debug.log filter (noisy dependencies are capped at info)
debug-max-size-mb = 32    # rotate debug.log at this size (1-1024) ...
debug-max-files = 5       # ... keeping debug-1.log.gz .. debug-N.log.gz (1-100)
archive-max-files = 0     # YYYY-MM-DD-N.log.gz archives kept; 0 = all (vanilla)
repeat-limit = 10         # same-location warnings/errors per window before a summary (0 = off)
repeat-window-secs = 60
[logging.modules]         # per-module levels, applied to every output
# "mc_server::chunk" = "debug"

[skins]                   # see docs/skins.md (owned by the skins/server agents)
enabled = true
```

The panel uses `limits.view-distance-cap` to validate `view-distance` / `simulation-distance` for
mcrs instances (Java instances stay at vanilla's 2-32).
