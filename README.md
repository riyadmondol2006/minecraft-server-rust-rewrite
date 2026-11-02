# mcrs

A from-scratch **Rust implementation of the Minecraft Java Edition 26.3 dedicated server**
(protocol 777, world format version 5023), plus **mcrs-panel**, a web dashboard that supervises
mcrs (or the official Java server) instances. Production needs no Java.

> **Status: early, fast-moving, not yet a drop-in replacement for the vanilla server.** Protocol, world
> storage, world generation (terrain, caves, features, structures, lighting), the admin panel and a large part
> of gameplay exist and are checked against the official server where possible; other parts do not
> (portals, vehicles, several item types, villager trading, rcon/query, …) and **no real Minecraft client has
> been run against it yet** — everything was exercised with a protocol-level test client. Read
> [Feature status](#feature-status) and [docs/STATUS.md](docs/STATUS.md) before pointing players at it.

mcrs is an independent project. It is **not affiliated with Mojang or Microsoft**. It does not
contain or distribute any Mojang code or data; see [Licensing](#licensing-and-the-minecraft-eula).

## Feature status

The authoritative, per-area list (what is verified, how, and what is missing) is
[docs/STATUS.md](docs/STATUS.md); it changes daily. Summary as of this writing:

| Area | State |
|---|---|
| Protocol 777: handshake, status, login (offline + online mode, encryption, compression), configuration, play | Working; checked with a protocol-level test client and against packets from the official server (registries and tags byte-identical). **No real GUI client run yet.** |
| World storage (`level.dat`, region files, entities, POI, player data in the 26.3 layout) and upgrades of 1.18+ worlds (`mc-datafix`) | Working; compared against worlds written by the official server. Unreadable data is never regenerated or overwritten. |
| World generation (overworld, Nether, End) | Full vanilla pipeline ported: terrain, carvers, features, structures, lighting. Differentially verified against the official server on hundreds of chunks (blocks, biomes, heightmaps, structure starts/pieces, block entities). A few features (e.g. fossils, desert well) are still missing. |
| Gameplay | Blocks, fluids, much of redstone, entities and mob AI (zombies, creepers, skeletons, spiders, farm animals, villagers…), combat, hunger, items/crafting/loot/advancements, ~60 commands. **Missing / partial:** portals (dimension travel only via `/execute in`), vehicles, dispensers/hoppers/crafters, bows/crossbows/tridents, villager trading menu, wandering traders, several spawners, signed chat. |
| Management Protocol (JSON-RPC over WebSocket) | All `minecraft:*` methods of the 26.3 schema plus `mcrs:metrics`, `mcrs:pregen/*`, `mcrs:players/*`, `mcrs:skins/*`. TLS not supported (loopback only). |
| RCON, Query, JMX | Not implemented. |
| Admin panel (`mcrs-panel`) | Accounts + 2FA + RBAC, supervisor, console, metrics, settings, worlds, backups, scheduler, alerts, files, players, skins, benchmarks page. Verified end-to-end against the real official server and against mcrs. |
| Benchmarks (Java vs Rust) | Harness built and run once at small scale on a shared machine (preliminary); full-scale run not done. |
| Deployment (Docker, systemd, release builds) | Built and exercised as described in the *Deployment* section of STATUS.md; the Docker image was built and run with podman (not Docker), the system-mode panel unit was not run as root. |

## Quick start

All routes need **your own copy of the official `server.jar`** (see [Licensing](#licensing-and-the-minecraft-eula)).
mcrs reads the vanilla data pack from it at runtime, without a JVM.

### Prebuilt binary

```sh
sha256sum -c mcrs-<version>-linux-x86_64.tar.gz.sha256          # verify the download (or SHA256SUMS)
tar xzf mcrs-<version>-linux-x86_64.tar.gz && cd mcrs-<version>-linux-x86_64

mkdir my-server && cd my-server
cp /path/to/your/server.jar .                                    # your own, official jar
../mcrs --nogui            # first start writes eula.txt; read https://aka.ms/MinecraftEULA, set eula=true
../mcrs --nogui            # second start runs the server on :25565
```

`mcrs --help` lists the options (`--port`, `--world`, `--universe DIR`, `--vanilla server.jar|dir`,
`--threads N`). Console commands are read from stdin; `stop` or SIGTERM saves and exits. Engine tuning
lives in `mcrs.toml` ([docs/mcrs-toml.md](docs/mcrs-toml.md)).

### Docker

```sh
mkdir vanilla && cp /path/to/your/server.jar vanilla/server.jar
docker compose up -d --build                  # builds the image; nothing from Mojang goes into it
docker compose logs mcrs-panel | grep -i "setup token"
# open https://localhost:8601, create the owner account with that token, add an "mcrs" instance
```

Ports, environment variables, volumes and resource limits are documented at the top of the
[Dockerfile](Dockerfile) and in [docker-compose.yml](docker-compose.yml).

### systemd (Linux server)

```sh
sudo ./install.sh               # from the release tarball; from a checkout: sudo deploy/install.sh
sudo install -m 0640 -o root -g mcrs /path/to/your/server.jar /var/lib/mcrs/vanilla/server.jar
sudo systemctl enable --now mcrs-panel         # dashboard + supervisor (recommended)
# or: a single server without the panel (after accepting the EULA in /var/lib/mcrs/server/eula.txt)
sudo systemctl enable --now mcrs
```

The installer creates a `mcrs` system user, installs to `/opt/mcrs` and `/var/lib/mcrs`, installs
hardened units, is idempotent and supports `--uninstall`, `--prefix DIR` and `--dry-run`. Sizing, firewall, TLS
reverse proxy, backups and upgrades: [docs/deployment.md](docs/deployment.md).

## Building from source

Requirements: the Rust toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml) (rustup installs it
automatically), a C compiler, and Node.js 22 + npm for the panel UI.

```sh
(cd web && npm ci && npm run build)                          # panel UI -> web/dist (embedded by build.rs)
cargo build --release --locked -p mc-server -p mc-panel      # target/release/{mcrs,mcrs-panel}
cargo test --workspace --locked                              # tests that need no Mojang data
```

If `web/dist` is missing the panel still builds and serves a page explaining how to build the UI.
Release builds in CI use `SOURCE_DATE_EPOCH`, `--locked`, stripped binaries and `--remap-path-prefix`,
and were verified to be bit-for-bit reproducible (see docs/deployment.md, *Reproducible builds*).

### For developers: reference data and differential tests

Development uses the official server as the specification. With your `server.jar` in the repository
root and **Java 25** installed (development only):

```sh
tools/extract-data.sh            # -> reference/ (gitignored): reports, vanilla data pack, tables
cargo test -p mc-server --test vanilla_diff -- --ignored      # compare against the real server
cargo test -p mc-panel --test e2e_java -- --ignored
```

`tools/extract-data.sh` regenerates the `mc-data` tables and the decompiled sources used as reference.
Everything under `reference/` and every `*.jar` is gitignored and must never be committed or redistributed.
Tests that need this data are `#[ignore]`d or skip themselves; CI lists them in its job summary instead of
pretending they ran. Layout and rules for contributors: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md),
[CONTRIBUTING.md](CONTRIBUTING.md).

## Documentation

- [docs/deployment.md](docs/deployment.md) – sizing, ports, backups, upgrades, reverse proxy, hardening
- [docs/panel.md](docs/panel.md), [docs/panel-api.md](docs/panel-api.md) – dashboard and REST API
- [docs/mcrs-toml.md](docs/mcrs-toml.md) – engine configuration
- [crates/mc-server/README.md](crates/mc-server/README.md) – the server binary
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/STATUS.md](docs/STATUS.md)

## Licensing and the Minecraft EULA

mcrs's own code is dual-licensed under [MIT](LICENSE-MIT) **or** [Apache-2.0](LICENSE-APACHE), at your option.

Minecraft is a trademark of Mojang AB. This repository and its binaries, containers and release archives
contain **no Mojang code, assets or data**. mcrs needs vanilla game data (data packs, language files) at
runtime, which it reads from the official `server.jar` that **you** download from Mojang. You are responsible
for complying with the [Minecraft EULA](https://aka.ms/MinecraftEULA) and
[usage guidelines](https://www.minecraft.net/usage-guidelines), including for servers you operate with mcrs.
The `reference/` directory used by developers holds Mojang material and is gitignored; never commit or
redistribute it, and never bake `server.jar` into a container image.
