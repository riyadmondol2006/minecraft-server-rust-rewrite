# mcrs architecture

Target: Minecraft Java Edition **26.3** (protocol 777, world version 5023). Production binaries
are pure Rust; Java is used only at development time (data extraction, differential tests,
benchmark baseline).

## Binaries

| Binary | Crate | Purpose |
|---|---|---|
| `mcrs` | `mc-server` | Game server. Drop-in for `server.jar`: same directory layout (`server.properties`, `world/`, `ops.json`, `whitelist.json`, `banned-players.json`, `banned-ips.json`, `usercache.json`), same console, same Management Protocol. |
| `mcrs-panel` | `mc-panel` | Web dashboard + supervisor. Manages server *instances* (each a directory running either `mcrs` or the official `server.jar`). |
| `mcrs-bench` | `mc-bench` | Headless bot clients + benchmark orchestrator (drives Java and Rust servers identically). |
| `tools/java-extractor` | (Java, dev only) | Data extraction beyond the reports + worldgen oracle for differential tests. |

## Crates and ownership

| Crate | Responsibility | Owner (agent area) |
|---|---|---|
| `mc-data` | Generated static tables: block states, static registries, packet ids, version. Generator: `tools/datagen/gen_mc_data.py`. | coordinator (+ extractor agent extends with extracted tables) |
| `mc-nbt` | NBT binary/network/SNBT, modified UTF-8, DoS limits. | coordinator (storage agent may extend) |
| `mc-world` | Positions, paletted containers, sections, chunks, heightmaps, light nibbles. | coordinator (changes via cross-team request) |
| `mc-registry` | `ResourceSource` (dir / jar / data packs), dynamic registries, tags, known packs. | storage agent |
| `mc-anvil` | Region files (all compression types), chunk NBT ↔ `mc_world::Chunk`, `level.dat`, player data, world validation. | storage agent |
| `mc-worldgen` | Vanilla-exact generation: RNGs, noise, density functions, biome sources, aquifers, surface rules, carvers, features, structures. | worldgen agents |
| `mc-protocol` | Codec (varint, framing, zlib compression, AES/CFB8), packet structs for all phases, text components, Mojang auth. | protocol agent |
| `mc-server` | Tick loop, chunk manager, players, entities, gameplay, commands, persistence, Management Protocol (JSON-RPC over WebSocket). | protocol/server agent, then gameplay agents |
| `mc-panel` + `web/` | Dashboard backend (axum) and frontend (embedded SPA). | panel agent |
| `mc-bench` | Bot client and benchmark harness, report + charts generation. | bench agent |

## Key interfaces (stable — change only via the coordinator)

- `mc_data::BlockState(u16)`: global palette id (same as the wire). `Block(u16)`: block registry id.
  `BlockState::parse("minecraft:oak_stairs[facing=east]")`, `.get(prop)`, `.with(prop, value)`.
- `mc_data::registries::*`: static registries with vanilla protocol ids (`ITEM`, `ENTITY_TYPE`, ...).
- `mc_data::packets::<phase>::<direction>::<NAME>`: packet ids.
- `mc_world::Chunk` / `ChunkSection` / `PalettedContainer<AXIS_BITS>`: in-memory chunk; biome
  values are ids in the synchronized `minecraft:worldgen/biome` registry as ordered by `mc-registry`.
- `mc_registry::ResourceSource`: read data-pack files by path (`data/minecraft/...`).
- `mc_worldgen::ChunkGenerator`: `generate(pos) -> Chunk`, `Send + Sync`, deterministic.

## Runtime data

The server needs the vanilla data pack (worldgen, tags, loot tables, recipes, ...). It is read at
runtime from the user's own `server.jar` (nested jar read with a zip reader — no JVM) or an
extracted directory, then overlaid by data packs in `world/datapacks`. We do not redistribute
Mojang's data. Static protocol tables (block state ids, registry ids) are generated into `mc-data`.

## Threading model (mc-server)

- Tokio multi-thread runtime for networking: one task per connection handles framing,
  decryption, decompression and packet decoding; outbound packets are encoded/compressed off the
  tick thread.
- One authoritative tick thread per server (vanilla ordering of dimensions, entities and block
  ticks is preserved; all gameplay mutation happens here).
- Worker pools (rayon) for chunk generation, lighting, chunk (de)serialization and compression.
  Generation is parallel only where determinism is preserved (noise/surface/carvers are per-chunk
  pure functions of seed + position; feature decoration follows vanilla's region dependency rules).
- Dedicated IO thread(s) for region files; saves are crash-consistent (write region sectors, then
  fsync; `level.dat` via write-temp + rename, keeping `level.dat_old`).

## Management

The vanilla 26.3 server ships the **Minecraft Server Management Protocol** (JSON-RPC 2.0 over
WebSocket, schema in `reference/generated/reports/json-rpc-api-schema.json`). `mcrs` implements
the same methods and notifications, plus `mcrs:*` extension methods (metrics, pre-generation,
profiling). The panel talks to both Java and Rust instances through this protocol, plus process
control (stdin console, signals) and `/proc` sampling.

## Port allocation for agents (avoid collisions on the shared machine)

| Area | Ports |
|---|---|
| protocol/server | 25601–25619, 25701–25719 |
| worldgen/oracle | 25620–25639 |
| storage | 25640–25659 |
| panel | 8601–8619, 25660–25679 |
| bench | 25680–25699, 25720–25739 |
