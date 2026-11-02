# mcrs

A from-scratch **Rust implementation of the Minecraft Java Edition 26.3 dedicated server**
(protocol 777, world format version 5023), plus **mcrs-panel**, a web dashboard that supervises
mcrs (or the official Java server) instances. Production needs no Java.

> **Status:** protocol, world storage and upgrades, vanilla-exact world generation and lighting, the admin
> panel, logging and a large part of gameplay work and are checked against the official server. Real vanilla
> and Fabric (incl. a 65-mod pack) clients have been played on it. Gameplay is not yet complete — see
> [docs/FEATURES.md](docs/FEATURES.md) for the honest checklist and [docs/STATUS.md](docs/STATUS.md) for details.

mcrs is an independent project. It is **not affiliated with Mojang or Microsoft**. It does not
contain or distribute any Mojang code or data; see [Licensing](#licensing-and-the-minecraft-eula).

## Feature status

Full checklist with evidence: **[docs/FEATURES.md](docs/FEATURES.md)**. Summary:

| Area | State |
|---|---|
| Clients | Real vanilla 26.3 client, Fabric + Fabric API and a 65-mod Fabric pack verified (join, build, inventory, crafting, portals, reconnect). Online mode tested only against a mock session server; signed chat not implemented. |
| World generation (overworld, nether, end) | Bit-exact with the official server for the same seed: terrain, caves, features, structures (fixed decoration order), lighting. |
| World storage | 26.3 layout; worlds from 1.18 to 26.2 are upgraded exactly like vanilla; unreadable data is never overwritten. |
| Gameplay | Blocks, fluids, redstone, pistons, mobs and AI, villagers + trading, combat, hunger, items, crafting, loot, advancements, portals, hoppers/dispensers, ~70 commands. Still missing: boats/horses, several mobs (raids, the Ender Dragon fight…), most thrown items, world border. |
| Built-in skin restorer | On automatically when `online-mode=false`; restores players' own Mojang skins; Auto/On/Off in the panel. |
| Admin panel (`mcrs-panel`) | Server control, console, monitoring, players, worlds, pre-generation, backups, settings, game rules, files, scheduler, alerts, users/2FA/RBAC, logs + diagnostic bundle, performance advisor, skins. |
| Logging | Vanilla-format `logs/latest.log` with rotation, `logs/debug.log`, crash reports, one-click redacted diagnostic zip ([docs/logging.md](docs/logging.md)). |
| RCON, Query, JMX | Not implemented. |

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
