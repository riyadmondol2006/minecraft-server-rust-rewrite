# mcrs — Minecraft Java server, rewritten in Rust

A from-scratch **Rust implementation of the Minecraft Java Edition 26.3 dedicated server**
(protocol 777, world format version 5023), plus **mcrs-panel**, a web dashboard that runs and
supervises mcrs (or the official Java server). Production needs no Java.

- **Same seed, same world.** Terrain, caves, biomes, features, structures and lighting are checked
  bit for bit against the official `server.jar`.
- **Plays with normal clients.** Unmodified vanilla 26.3, Fabric, and a 65-mod Fabric pack have been
  played on it.
- **Much lighter.** About **¼ of the RAM** and **½ of the CPU** of `server.jar` in the same scenario
  (numbers below).
- **Batteries included.** Web admin panel, built-in skin restorer, pre-generation, backups, a performance
  advisor and vanilla-format logs.

> **Status:** protocol, world storage and upgrades, world generation, lighting, the admin panel, logging
> and a large part of gameplay work and are verified against the official server. Gameplay is **not yet
> complete** (no boats, horses, raids or Ender Dragon fight, among others). See
> [docs/FEATURES.md](docs/FEATURES.md) for the honest checklist and [docs/STATUS.md](docs/STATUS.md) for details.

mcrs is an independent project. It is **not affiliated with Mojang or Microsoft**. It contains no
Mojang code or data; see [Licensing](#licensing-and-the-minecraft-eula).

## Supported Minecraft version

| | |
|---|---|
| **Minecraft** | **Java Edition 26.3** |
| Protocol | 777 (clients must be 26.3; other versions are refused, as on the official server) |
| World data version | 5023 (data pack format 121.0) |
| Worlds it can open | 26.3, and 1.18 – 26.2 worlds upgraded on load exactly like vanilla |
| Vanilla data needed | the official **26.3** `server.jar` (you provide it; mcrs reads its data pack at runtime) |
| Bedrock Edition | not supported |

Each release on the [Releases page](https://github.com/riyadmondol2006/minecraft-server-rust-rewrite/releases)
names the Minecraft version it targets.

![mcrs-panel overview](docs/screenshots/panel-overview.png)

## mcrs vs the official server

One player joins a fresh world (seed 12345) at **view distance 32**, then stands still. Both servers ran
on the same machine: AMD Ryzen 7 5800H, 16 threads, shared with other work, single runs. The official
server used `java -Xmx4G -jar server.jar nogui`.

| | Official `server.jar` | mcrs |
|---|---|---|
| Startup to "Done" | 2.8 s | 2.0 s |
| First chunk visible after join | 2.9 s | **1.3 s** |
| Whole view generated (3,725 chunks) | 60.4 s | **24.2 s** |
| RAM before anyone joins | 253 MB | **≈ 100 MB** |
| RAM with the 32-chunk view loaded | 2,935 MB (peak 3.2 GB) | **≈ 720 MB** |
| CPU while the player stands still | 24.5 % of a core | **≈ 12 %** |
| CPU for the whole 4-minute session | 413 CPU-s | **≈ 200 CPU-s** |
| Threads | 74 | 40 |

Both held 20 TPS. Rough sizing for view distance 32: mcrs needs **2 cores / 4 GB for 1–2 players** and
**4 cores / 8 GB for about 5**, about half of what `server.jar` needs. Pre-generating the world
(dashboard → Pregen) removes most of the CPU cost of exploring. How these were measured and what was
changed: [docs/STATUS.md](docs/STATUS.md) ("Memory/CPU pass") and [docs/benchmarks.md](docs/benchmarks.md).

## Features

Full checklist with evidence: **[docs/FEATURES.md](docs/FEATURES.md)**.

| Area | State |
|---|---|
| Clients | Real vanilla 26.3 client, Fabric + Fabric API, and a 65-mod Fabric pack verified (join, build, inventory, crafting, portals, reconnect). Online mode tested only against a mock session server; signed chat not implemented. |
| World generation (overworld, nether, end) | Bit-exact with the official server for the same seed: terrain, caves, features, structures (under a fixed decoration order) and lighting. |
| World storage | 26.3 layout. Worlds from 1.18 to 26.2 are upgraded exactly like vanilla; unreadable data is never overwritten. |
| Gameplay | Blocks, fluids, redstone, pistons, mobs and AI, villagers and trading, combat, hunger, items, crafting, loot, advancements, portals, hoppers/dispensers, thrown items, crossbows, elytra, about 70 commands. Still missing: boats, horses, several mobs (raids, the Ender Dragon fight…), world border. |
| Built-in skin restorer | Turns on automatically with `online-mode=false` and restores each player's own Mojang skin; Auto/On/Off in the panel. No mods needed. |
| Admin panel (`mcrs-panel`) | Start/stop, console, live CPU/RAM/TPS, join addresses (this machine / LAN / internet), players (teleport, heal, game mode, give, kick, ban, whitelist…), worlds, pre-generation, backups, every `server.properties` key, game rules, files, scheduler, alerts, users/2FA/roles, logs with a diagnostic bundle, performance advisor, skins. |
| Logging | Vanilla-format `logs/latest.log` with rotation, `logs/debug.log`, crash reports, one-click redacted diagnostic zip ([docs/logging.md](docs/logging.md)). |
| Platforms | Linux x86_64 and aarch64 (ARM64) release builds; they need glibc 2.34+ (Ubuntu 22.04+, Debian 12+, RHEL 9, Raspberry Pi OS 64-bit). Docker image and systemd units. |
| RCON, Query, JMX | Not implemented. |

<p>
  <img src="docs/screenshots/compat-vanilla-mcrs-chest-furnace.png" width="49%" alt="Vanilla client on mcrs: chest and furnace">
  <img src="docs/screenshots/panel-players.png" width="49%" alt="Players page of mcrs-panel">
</p>

## Quick start

Every route needs **your own copy of the official `server.jar`** (see
[Licensing](#licensing-and-the-minecraft-eula)). mcrs reads the vanilla data pack from it at runtime,
without a JVM.

### Download

Every push to `main` that passes CI publishes a release on the
[Releases page](https://github.com/riyadmondol2006/minecraft-server-rust-rewrite/releases/latest) with:

| File | For |
|---|---|
| `mcrs_<version>_amd64.deb` | Debian / Ubuntu on x86_64 |
| `mcrs_<version>_arm64.deb` | Debian / Ubuntu / Raspberry Pi OS on ARM64 (also Oracle Ampere, AWS Graviton) |
| `mcrs-<version>-linux-x86_64.tar.gz` | any Linux x86_64 with glibc 2.34+ |
| `mcrs-<version>-linux-aarch64.tar.gz` | any Linux ARM64 with glibc 2.34+ |
| `SHA256SUMS` | checksums (builds also carry a GitHub provenance attestation) |

### Debian / Ubuntu package

```sh
sudo apt install ./mcrs_<version>_amd64.deb                  # or _arm64.deb
sudo install -m 0640 -o root -g mcrs /path/to/your/server.jar /var/lib/mcrs/vanilla/server.jar
sudo systemctl enable --now mcrs-panel                       # web panel on https://127.0.0.1:8601
sudo journalctl -u mcrs-panel | grep -i "setup token"        # create the owner account with it
```

The package installs to `/opt/mcrs` (commands in `/usr/bin`), keeps worlds and panel data in
`/var/lib/mcrs` under a `mcrs` system user, and starts nothing until you enable a service.
`apt purge mcrs` keeps your worlds.

### Prebuilt binary (x86_64 or aarch64)

```sh
sha256sum -c mcrs-<version>-linux-<arch>.tar.gz.sha256        # verify the download
tar xzf mcrs-<version>-linux-<arch>.tar.gz && cd mcrs-<version>-linux-<arch>

mkdir my-server && cd my-server
cp /path/to/your/server.jar .                                  # your own, official jar
../mcrs --nogui      # first start writes eula.txt; read https://aka.ms/MinecraftEULA, set eula=true
../mcrs --nogui      # second start runs the server on :25565
```

`mcrs --help` lists the options (`--port`, `--world`, `--universe DIR`, `--vanilla server.jar|dir`,
`--threads N`). Console commands are read from stdin; `stop` or SIGTERM saves and exits. Engine tuning
lives in `mcrs.toml` ([docs/mcrs-toml.md](docs/mcrs-toml.md)).

### systemd with the web panel (Linux server)

```sh
sudo ./install.sh               # from the release tarball; from a checkout: sudo deploy/install.sh
sudo install -m 0640 -o root -g mcrs /path/to/your/server.jar /var/lib/mcrs/vanilla/server.jar
sudo systemctl enable --now mcrs-panel       # dashboard + supervisor on https://127.0.0.1:8601
sudo journalctl -u mcrs-panel | grep -i "setup token"   # create the owner account with it
```

The installer creates a `mcrs` system user, installs to `/opt/mcrs` and `/var/lib/mcrs`, installs
hardened units, is idempotent, and supports `--uninstall`, `--prefix DIR` and `--dry-run`. Sizing,
firewall, TLS reverse proxy, backups and upgrades: [docs/deployment.md](docs/deployment.md).

### Docker

```sh
mkdir vanilla && cp /path/to/your/server.jar vanilla/server.jar
docker compose up -d --build                  # nothing from Mojang goes into the image
docker compose logs mcrs-panel | grep -i "setup token"
# open https://localhost:8601, create the owner account with that token, add an "mcrs" instance
```

Ports, environment variables, volumes and resource limits are documented at the top of the
[Dockerfile](Dockerfile) and in [docker-compose.yml](docker-compose.yml).

## Fabric mod: mcrs-accel (for the official Java server)

Want to keep the official server and your Fabric mods? **mcrs-accel** is a Fabric mod for the official
26.3 server (dedicated or singleplayer) that runs vanilla's terrain generation step (noise, aquifers,
surface rules, ore veins, carvers) in this project's Rust code through JNI.

- **Same world:** 18,980 of 18,980 test chunks identical to vanilla (two seeds, all three dimensions,
  a worldgen datapack, Terralith, Lithium + C2ME + FerriteCore). Anything it can't reproduce exactly
  falls back to the untouched vanilla code, with one log line saying why.
- **Speed:** about 23 % less CPU per generated chunk (+12 % chunks/s) on a plain Fabric server. No
  measurable gain with C2ME, which already speeds up the same step. RAM is unchanged; idle CPU is
  unchanged (only world generation is accelerated so far).
- **Install:** put `mcrs-accel-<version>+mc26.3.jar` from the
  [Releases page](https://github.com/riyadmondol2006/minecraft-server-rust-rewrite/releases/latest) in
  `mods/` (needs Fabric Loader 0.20.1+ and Fabric API). One jar carries the native library for Linux
  x86_64/ARM64, Windows x86_64 and macOS; on any other platform it turns itself off.
  `/mcrs-accel` shows what is active and the time saved; `config/mcrs-accel.json` has the switches.

Details, compatibility rules and results: [fabric-mod/README.md](fabric-mod/README.md).

## Building from source

Requirements: the Rust toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml) (rustup installs it
automatically), a C compiler, and Node.js 22 + npm for the panel UI.

```sh
(cd web && npm ci && npm run build)                          # panel UI -> web/dist (embedded by build.rs)
cargo build --release --locked -p mc-server -p mc-panel      # target/release/{mcrs,mcrs-panel}
cargo test --workspace --locked                              # tests that need no Mojang data
```

If `web/dist` is missing, the panel still builds and serves a page explaining how to build the UI.
Release builds use `SOURCE_DATE_EPOCH`, `--locked`, stripped binaries and `--remap-path-prefix`, and are
bit-for-bit reproducible (docs/deployment.md, *Reproducible builds*).

### How exactness is checked

Development treats the official server as the specification. With your `server.jar` in the repository
root and **Java 25** installed (development only), differential tests run the real server and mcrs side
by side:

```sh
tools/extract-data.sh                                          # -> reference/ (gitignored)
cargo test -p mc-server --test vanilla_diff -- --ignored       # protocol, registries, chunks
cargo test -p mc-server --lib -- --ignored block::difftest     # redstone/fluids, tick by tick
```

Current results: world generation 1,955/1,955 terrain chunks and 1,880/1,880 feature chunks identical;
server pipeline 1,182/1,182 and 1,132/1,132 chunks (two seeds); light identical; redstone and fluids
387/387 ticks identical; world upgrades 30,771/30,771 records identical; loot 23,655/23,655 and crafting
8,227/8,227 identical. Everything under `reference/` and every `*.jar` is gitignored and must never be
committed or redistributed. Tests that need this data are `#[ignore]`d or skip themselves. Layout and
rules for contributors: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [CONTRIBUTING.md](CONTRIBUTING.md).

## Repository layout

| Path | What |
|---|---|
| `crates/mc-server` | the `mcrs` server binary: networking, game loop, gameplay, chunk pipeline |
| `crates/mc-worldgen`, `mc-light` | vanilla-exact world generation and lighting |
| `crates/mc-anvil`, `mc-datafix`, `mc-nbt`, `mc-world`, `mc-registry`, `mc-data` | storage, world upgrades, NBT, chunk data, registries, generated tables |
| `crates/mc-protocol` | the 26.3 protocol (packets, encryption, compression) |
| `crates/mc-skins` | the built-in skin restorer |
| `crates/mc-panel`, `web/` | the `mcrs-panel` dashboard (Rust backend + React UI) |
| `crates/mc-bench` | bot clients, benchmarks and the Java-vs-Rust harness |
| `crates/mc-jni`, `fabric-mod/` | the mcrs-accel Fabric mod (JNI bridge + Java mod) |
| `deploy/`, `Dockerfile` | systemd units, installer, container image |

## Documentation

- [docs/deployment.md](docs/deployment.md) – sizing, ports, backups, upgrades, reverse proxy, hardening
- [docs/panel.md](docs/panel.md), [docs/panel-api.md](docs/panel-api.md) – dashboard and REST API
- [docs/mcrs-toml.md](docs/mcrs-toml.md) – engine configuration
- [docs/skins.md](docs/skins.md) – the skin restorer
- [docs/client-compatibility.md](docs/client-compatibility.md) – what was played with which client
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/STATUS.md](docs/STATUS.md) – internals and detailed status

## Licensing and the Minecraft EULA

mcrs's own code is dual-licensed under [MIT](LICENSE-MIT) **or** [Apache-2.0](LICENSE-APACHE), at your option.

Minecraft is a trademark of Mojang AB. This repository and its binaries, containers and release archives
contain **no Mojang code, assets or data**. mcrs needs vanilla game data (data packs, language files) at
runtime, which it reads from the official `server.jar` that **you** download from Mojang. You are responsible
for complying with the [Minecraft EULA](https://aka.ms/MinecraftEULA) and
[usage guidelines](https://www.minecraft.net/usage-guidelines), including for servers you operate with mcrs.
The `reference/` directory used by developers holds Mojang material and is gitignored; never commit or
redistribute it, and never bake `server.jar` into a container image.
