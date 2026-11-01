# mc-registry

Runtime resources from the user's own official 26.3 server and data packs. No vanilla data is redistributed and no JVM is used in production.

- `ResourceSource` and `DirSource` remain compatible; `read_stack` is an additive method for tag merging.
- `JarSource::new(path)` accepts the bundler, the inner server jar, or a datapack ZIP. Resources are decompressed once into bounded memory (256 MiB per archive entry; 768 MiB total, 200,000 entries).
- `PackStack::new(Arc<dyn ResourceSource>)`, `push`, and `from_world(vanilla, world, enabled, disabled)` overlay sources in enabled order. Pack metadata, format 121.0 ranges (including minor versions), selected overlays, and namespace/path filters are supported. Feature-flag activation and built-in experimental packs return explicit errors. Directory source reads are contained beneath their root; traversal and symlink escapes are refused.
- `DataRegistries::load(&dyn ResourceSource)` loads the 52 `WORLD_REGISTRIES` + `DIMENSION_REGISTRIES` listed in the local 26.3 `RegistryDataLoader`. Entries are ordered by path then namespace (`Identifier.compareTo`). Use `entry_names`, `id_of`, `biome_id`, `biome_name`, `get_json`.
- `tags_for_sync()` returns registry → tag → protocol IDs. Static IDs come from mc-data; dynamic IDs use this load's entry order. Tag stacks support replace, nested references, optional references, deduplication, and cycle/depth rejection.
- `CORE_PACK` is minecraft:core version 26.3. `synced()` returns the 32 synchronized registries in vanilla order with `data: None`; **call only after the client acknowledges the known core pack, and only for unmodified vanilla resources**. No generic JSON-to-NBT encoding is passed off as codec-correct. `synced_with_data()` explicitly returns an unimplemented error. Custom/overridden synchronized entries and clients without the known pack are not supported yet.

JSON resources are retained, not decoded/validated through all vanilla registry codecs; cross-registry validation and exact feature-flag handling remain incomplete. `ResourceSource`'s existing Option interface cannot distinguish read errors from missing resources. Java regex filters outside Rust regex syntax are rejected. Datapack ID/order parity beyond vanilla has focused synthetic tests rather than a complete vanilla differential suite.

Run `cargo test -p mc-registry`. With the user's local reference tree and jar, run `cargo test -p mc-registry --test vanilla -- --include-ignored --nocapture`: both sources produced identical 52 registries, 1,995 JSON entries and tags for 20 registries. No client connection test has been performed.
