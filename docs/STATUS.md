# Implementation status

Honest, per-area status. Each agent updates only its own section. Legend:
✅ done & verified · 🟡 partial · ❌ not started · 🔬 verified against vanilla (differential)

## Foundation (coordinator)
- ✅ Workspace, data extraction script (`tools/extract-data.sh`), generated `mc-data` tables
  (1286 blocks, 35 723 states — every state round-trips name⇄id; 95 static registries; packet ids).
- ✅ `mc-nbt`: binary file/network NBT, modified UTF-8, depth/size limits, SNBT core grammar.
- ✅ `mc-world`: positions (vanilla packing), paletted containers (vanilla bit strategies, network
  and disk encoding), sections (incl. 26.3 fluid count), chunks, heightmaps, light nibbles.
- 🟡 `BlockState::has_fluid` is name/property-derived; replace with extracted table.

## Protocol & server core
❌ not started

## World generation
❌ not started

## Storage & registries
❌ not started

## Java extractor & worldgen oracle
❌ not started

## Dashboard
❌ not started

## Benchmarks
❌ not started

## Cross-team requests
(append-only: `- [from area → to area] request`)

## Known issues
