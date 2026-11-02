# Deploying mcrs

This guide covers running **mcrs** (the game server) and **mcrs-panel** (dashboard + supervisor) on a
Linux host: ports, sizing, TLS and reverse proxies, backups, upgrades and hardening. Install routes are
summarised in the [README](../README.md); the details are here.

What was verified and what was not is listed in [STATUS.md](STATUS.md) ("Deployment"). Statements below that
are measurements say so; everything else is guidance.

> mcrs is early software (see the feature table in the README). Do not host players you care about on it
> without backups, and keep the official server available as a fallback.

## What you need

- Linux x86_64 or aarch64 with glibc ≥ 2.36 (Debian 12+, Ubuntu 22.04+, Fedora, …). No Java.
- **Your own official `server.jar`** (Minecraft 26.3). mcrs reads vanilla data from it at runtime. It is never
  shipped, downloaded, or baked into images. Keep it read-only for the service user.
- Acceptance of the [Minecraft EULA](https://aka.ms/MinecraftEULA) (`eula.txt` or the panel's EULA checkbox).

## Ports and firewall

| Port | Proto | Who | Expose? |
|---|---|---|---|
| 25565 | TCP | Minecraft clients (`server-port` of each instance) | **Yes**, to players. One port per instance. |
| 8601 | TCP (HTTPS) | Panel UI and API (`--bind`, `panel.toml`) | **No** by default (loopback). Publish only through a TLS reverse proxy on 443, or restricted to your admin IPs. |
| 25900–25999 | TCP (WebSocket) | Management Protocol between the panel and each instance (`rpc-port-range`) | **Never.** The panel binds it to `127.0.0.1` with a random secret. |
| – | – | RCON, Query | Not implemented in mcrs. |

Open only what players need:

```sh
# ufw
sudo ufw allow 25565/tcp && sudo ufw allow OpenSSH && sudo ufw enable
# firewalld
sudo firewall-cmd --permanent --add-port=25565/tcp && sudo firewall-cmd --reload
# nftables (excerpt): accept tcp dport 25565; keep 8601 and 25900-25999 closed
```

Docker note: published ports bypass `ufw`/`firewalld` rules. The compose file publishes the panel as
`127.0.0.1:8601`; keep it that way and never publish 25900–25999.

## Sizing

mcrs is a native process: no JVM heap to tune, no GC pauses, and a much smaller idle footprint than the
official server. Generation and chunk encoding run on a thread pool, the game itself runs on **one tick
thread**, so single-core speed decides how many players one instance can hold.

### Measured on this development machine

16-core desktop CPU, NVMe, release build, `level-type=minecraft:normal` (noise generator: terrain, biomes; no
features/structures yet), fresh world, seed 12345, one instance started with `mcrs:pregen/start` over the
Management Protocol around spawn. A radius of *R* chunks generates `(2R+1)²` chunks, the same square a player with
`view-distance=R` needs. Idle RSS before the run: 60 MiB. The machine was shared with other builds, so wall times
are noisy; CPU seconds are more stable.

| view-distance / pregen radius | chunks | wall | CPU seconds | peak RSS |
|---|---|---|---|---|
| 8 | 289 | 1.0 s | 5.0 | 127 MiB |
| 16 | 1 089 | 2.0 s | 18.9 | 140 MiB |
| 32 | 4 225 | 9.0 s | 77.8 | 193 MiB |
| 64 | 16 641 | 203.7 s (disk and CPU were contended) | 349.8 | 327 MiB |

Take-aways: generation costs roughly **17–21 ms of CPU per chunk** (including saving), i.e. ~50 chunks/s per core;
memory grows slowly because finished chunks are flushed to disk and dropped (`loaded_chunks` was 0 afterwards).
After the 64-radius run, a clean shutdown took **87 s** to flush pending region writes: stop pre-generation (or let it
finish) before stopping the server, and give the stop timeout room (`TimeoutStopSec=120` in `mcrs.service`; the
panel's `stop_timeout_secs` defaults to 60 s, then SIGTERM, then SIGKILL after `term_timeout_secs`).

**Not measured:** the memory a *connected player* keeps resident for their view window (the available protocol
probe does not acknowledge chunk batches, so it only received the first ~330 chunks), per-player tick cost, and
anything with mobs or redstone (not implemented yet). Treat the guidance below as estimates until those exist.
Reproduce the table with `mcrs:pregen/start` (panel → Pre-generation) on a server with `limits.view-distance-cap = 64`.

Container run (podman, rootless; image 129 MB): panel + one idle mcrs instance together used 215 MB RSS.

### Guidance (estimates, not measurements)

| Host | Fits | Notes |
|---|---|---|
| **Shared-CPU VPS**, 1–2 vCPU, 2 GiB (e.g. entry-level "shared" plans) | 1 instance, a handful of players, `view-distance` ≤ 10, `simulation-distance` ≤ 6 | CPU is the limit: shared vCPUs throttle bursts, which shows up as `Can't keep up!` in the log and as MSPT spikes in the panel. Pre-generate (`mcrs:pregen`, panel → Pre-generation) during quiet hours so players never trigger generation. Leave 512 MiB for the OS and panel. |
| **Shared-CPU VPS**, 2–4 vCPU, 4 GiB | 1–2 instances, ~10–20 players, `view-distance` ≤ 16 | Set `[threads] chunk-gen-threads` to cores−1 (default), keep `network-compression-level = 4–6`. |
| **Dedicated-CPU** (or bare metal), 4+ cores, 8+ GiB | Several instances; larger view distances | Prefer high single-core clocks over core count. Pin instances with the panel's CPU affinity to avoid noisy neighbours. |

Rules of thumb:

- **Memory**: ~60 MiB idle per instance plus the loaded-chunk working set (not yet measured per player; the
  pre-generation numbers above bound generation scratch memory) plus `chunk-cache-size` (default 4096 chunks kept
  after players leave; lower it on small hosts). Cap the service with `MemoryMax=` so one runaway instance
  cannot take the host down.
- **CPU**: one fast core for the tick thread per instance, plus burst capacity for generation (~50 chunks/s per
  core end to end, measured above; the pure generator does ~98 chunks/s per thread, STATUS.md).
- **Disk**: SSD/NVMe strongly preferred (region files are fsynced on save); measure your world's size
  (panel → Worlds) and keep several backups' worth of free space (panel backups are zstd-compressed tar archives).
- **Network**: chunk streaming dominates at join and grows with the square of the view distance. Measure with
  your own clients before promising numbers.

### View distance up to 64

`view-distance` and `simulation-distance` accept 2–64 in mcrs; the cap is `[limits] view-distance-cap` in
`mcrs.toml` (default 32, like vanilla; the panel validates against it). Vanilla clients request at most 32,
so values above 32 only matter for clients that ask for more. Chunk count and generation work grow with the
**square** of the distance: 64 is ~4× the chunks of 32 and ~16× those of 16.

- Start at 10–12, raise only if CPU, memory and bandwidth have headroom (watch MSPT p95/p99 in the panel).
- Keep `simulation-distance` low (6–10): that, not view distance, is what costs tick time once entities exist.
- Above 32, pre-generate the area first and expect multi-GiB RSS per instance (extrapolate from the table).
- Remember the client also needs RAM and bandwidth; a high server value is only a cap.

## Panel

### First run

There are no default passwords. The first start prints a one-time **setup token** (journal, or
`<data-dir>/setup-token`, mode 0600); open the UI and create the owner account with it. Enable 2FA, and consider
the panel setting that makes 2FA mandatory.

### TLS and reverse proxy

The panel serves HTTPS with a self-signed certificate by default (fingerprint in the log). For remote access put a
reverse proxy with a real certificate in front and keep the panel on loopback:

```nginx
server {
    listen 443 ssl http2;
    server_name panel.example.com;
    ssl_certificate     /etc/letsencrypt/live/panel.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/panel.example.com/privkey.pem;
    client_max_body_size 8g;                  # world imports (panel.toml max-world-import-mb)

    location / {
        proxy_pass https://127.0.0.1:8601;     # panel's own (self-signed) TLS on loopback
        proxy_ssl_verify off;                  # loopback only
        proxy_http_version 1.1;                # keep HTTP/1.1 towards the panel (see note)
        proxy_set_header Host $host;           # must equal the browser's Origin host (CSRF check)
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header Upgrade $http_upgrade;       # live console/metrics WebSocket
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 1h;
        proxy_request_buffering off;           # stream uploads/exports
    }
}
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
```

Caddy: `panel.example.com { reverse_proxy https://127.0.0.1:8601 { transport http { tls_insecure_skip_verify; versions 1.1 } } }`.

In `panel.toml` set `trust-proxy-headers = true` **only** when the panel is reachable exclusively through your
proxy (it then uses `X-Forwarded-For` for lockouts and the audit log). `tls = "off"` is only for a proxy on the
same host (loopback bind) or with `allow-insecure-remote-http = true`; prefer keeping the loopback TLS.

> **Note (HTTP/2 to the panel):** the panel's CSRF/Origin check compares `Origin` with the HTTP `Host` header,
> which HTTP/2 clients do not send (they use `:authority`). Observed with curl over HTTP/2 against the panel:
> state-changing requests are rejected with `403 csrf "cross-origin request rejected"` while the same request
> over HTTP/1.1 succeeds. Until the panel handles `:authority`, put a proxy that speaks HTTP/1.1 upstream in
> front (as above) and do not expose the panel's port directly to browsers. Tracked in STATUS.md (Cross-team requests).

### Per-instance resource limits (memory, CPU quota)

The panel applies *per-instance* `MemoryMax`/`CPUQuota` with `systemd-run --user --scope`. That needs a systemd
**user manager**; nice values and CPU affinity always work.

- **System unit** (`mcrs-panel.service`, the default): the panel runs as a system service and cannot create
  scopes in a user manager, so it reports the limits as unavailable and refuses to start an instance that has
  them configured. Limit the whole stack with `MemoryMax=`/`CPUQuota=` in the unit instead
  (`systemctl edit mcrs-panel`). *Not tested as root in this repository's CI/dev environment; follows from
  how cgroup migration permissions work.*
- **User unit** (`deploy/systemd/user/mcrs-panel.service`, installed to `/etc/systemd/user/`): runs the panel
  inside the `mcrs` account's user manager. Verified (see STATUS.md): sandbox active, `systemd-run --user --scope`
  works, an instance with `memory_limit_mb=1024`, `cpu_quota_percent=200`, `nice=5` ran in its own scope with
  `memory.max=1073741824`, `cpu.max=200000 100000`, `memory.swap.max=0`. Enable with:
  ```sh
  sudo loginctl enable-linger mcrs
  sudo systemctl --user -M mcrs@ enable --now mcrs-panel     # may need the systemd-container package
  ```
  Do not run both panel units at once. The `memory` and `cpu` controllers must be delegated to user managers
  (default on current systemd/Fedora/Debian/Ubuntu with cgroup v2; the panel logs a warning otherwise).
- **Docker**: containers have no systemd; use `mem_limit`/`cpus` in the compose file (they cap the whole container).

### Sandboxing details (systemd)

Both units run as the dedicated `mcrs` user with `NoNewPrivileges`, `ProtectSystem=strict` (only
`/var/lib/mcrs` is writable), private `/tmp` and `/dev`, no capabilities, a syscall allow-list, and restricted
address families. Things worth knowing:

- The panel spawns servers *inside its own sandbox*; every directory an instance uses must be under
  `ReadWritePaths` (default `/var/lib/mcrs`). Adopting a server directory elsewhere needs
  `systemctl edit mcrs-panel` → `[Service] ReadWritePaths=/srv/minecraft`.
- `MemoryDenyWriteExecute` and `ProcSubset=pid` are set on `mcrs.service` (verified to run) but not on the
  panel (host metrics read `/proc/stat`, `/proc/meminfo`, …; a Java instance's JIT needs W+X).
- `mcrs.service` reads console commands from the FIFO `/run/mcrs.console` (`echo 'op Alice' | sudo tee /run/mcrs.console`).
  Verified in a user manager: commands arrive, `kill -9` is restarted after 5 s, `systemctl stop` saves and exits 0.
- Check the exposure score any time: `systemd-analyze security mcrs.service mcrs-panel.service`
  (offline analysis here: mcrs 1.4, mcrs-panel 1.7 on a 0–10 scale, lower is better).

## Backups

1. **Use the panel's backups** (tar.zst, SHA-256 recorded, archive read back and verified; scheduled via
   the Scheduler; retention by count/age). Hot backups do `save-off` → `save-all flush` → archive → `save-on`.
   Restore is verified, stops the server, swaps in a staging copy and keeps the old data under `.panel-pre-restore/`.
2. **Copy them off the host.** A backup on the same disk is not a backup. Example nightly pull from another machine:
   `rsync -a --partial server:/var/lib/mcrs/panel/ /backups/mcrs-panel/` (the panel directory also contains
   the database and TOTP secrets: keep the copy private, mode 0700, and encrypt it at rest).
3. **Without the panel**: stop the server (`systemctl stop mcrs`, which saves) and archive `/var/lib/mcrs/server`,
   or: `echo 'save-off' > /run/mcrs.console; echo 'save-all flush' > /run/mcrs.console;` wait for "Saved the game"
   in `journalctl -u mcrs`, copy, then `echo 'save-on' > /run/mcrs.console`.
4. **Always back up before upgrading**; worlds are upgraded forward (older DataVersion → upgraded) and a world
   from a *newer* version is refused, so a downgrade needs the backup.
5. **Test a restore** on a scratch instance occasionally.

## Upgrades

Systemd / tarball:

```sh
sha256sum -c mcrs-<new>-linux-x86_64.tar.gz.sha256 && tar xzf mcrs-<new>-linux-x86_64.tar.gz
# back up first (panel → Backups → Run now, then copy it off the host)
sudo ./mcrs-<new>-linux-x86_64/install.sh          # atomically replaces binaries and units, keeps /etc/mcrs and your data
sudo systemctl restart mcrs-panel                  # stops servers gracefully, restarts the panel
```

The installer reports `unchanged/updated/new/kept` per file. Servers started by the panel keep running the old
binary until they are restarted from the panel. Roll back by re-running the previous version's installer (the
data stays compatible unless the release notes say otherwise).

Docker: `docker compose pull && docker compose up -d` (or rebuild with `--build`). The `/data` volume keeps all
state; the container's stop grace period lets the panel save the worlds.

Supported Minecraft version: **26.3 only** (protocol 777). Keep the matching `server.jar`; a different jar gives
different vanilla data and is not supported.

## Reproducible builds and verification

Release builds use the pinned toolchain (`rust-toolchain.toml`, same version as the build container), `--locked`,
`SOURCE_DATE_EPOCH` = commit time, `-C strip=symbols`, `--build-id=none`, and `--remap-path-prefix` for the
workspace, cargo and rustup paths, and a deterministic archive (sorted names, fixed owner/mtime, `gzip -n`). CI builds
twice and fails the release if the binaries differ. Locally, two builds from **different source directories and
different target directories** produced bit-identical `mcrs` and `mcrs-panel` (same machine and toolchain; see
STATUS.md). Verify downloads:

```sh
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify mcrs-<version>-linux-x86_64.tar.gz --repo riyadmondol2006/minecraft-server-rust-rewrite     # build provenance
```

To rebuild locally and compare: use the flags from `.github/workflows/ci.yml` (job `release`), or `docker build`
with `--build-arg SOURCE_DATE_EPOCH=<commit time>`.

## Security hardening checklist

- [ ] Panel not reachable from the internet except through a TLS reverse proxy (or an IP allow-list / VPN).
- [ ] Owner account has 2FA; "require 2FA" enabled for admins; unique long passwords; API tokens read-only where possible.
- [ ] Ports 25900–25999 (management protocol) closed; `management-server-*` left to the panel.
- [ ] `server.jar` and `/var/lib/mcrs/vanilla` owned by root, group-readable only (the installer does this).
- [ ] `online-mode=true` for public servers (offline mode lets anyone join as anyone). STATUS.md lists no
      Velocity/BungeeCord forwarding support, so do not put mcrs behind a proxy that requires it.
- [ ] `white-list=true` or ops/bans configured (vanilla 26.3 defaults to `white-list=true`).
- [ ] Containers: non-root (UID 10001), `read_only`, `cap_drop: ALL`, `no-new-privileges`, resource limits (compose does this).
- [ ] Automatic security updates for the OS; subscribe to the project's releases and run `cargo deny` advisories (CI does).
- [ ] Off-host, encrypted backups; the panel data directory and database are treated like a credential store.
- [ ] SSH key-only, fail2ban or equivalent on the host (the panel has its own lockout and IP throttle).

## Troubleshooting

| Symptom | Check |
|---|---|
| `mcrs` exits with "vanilla data" error | `MCRS_VANILLA` / `--vanilla` points at your `server.jar` (readable by the service user); version must be 26.3. |
| Panel refuses to start an instance: "EULA has not been accepted" | Accept it in the instance settings (or `eula.txt`). |
| Panel: "memory/CPU limits are configured but cgroup control is unavailable" | You use the system unit or a container: remove the limits or use the user unit (above). |
| Browser POSTs fail with "cross-origin request rejected" | Direct HTTP/2 to the panel (see note); use the reverse proxy, `proxy_set_header Host $host`. |
| `Can't keep up!` | CPU starved/throttled: lower view/simulation distance, pre-generate, move to dedicated CPU. |
| Service restarts in a loop | `journalctl -u mcrs -u mcrs-panel -e`; exit codes 1/2 (bad config, missing jar, EULA) intentionally do not auto-restart `mcrs.service`. |
| Permission denied writing worlds | Directory outside `ReadWritePaths`, or not owned by the `mcrs` user. |
