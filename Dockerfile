# syntax=docker/dockerfile:1.7
#
# mcrs + mcrs-panel container image.
#
#   docker build -t mcrs .
#   docker run -d --name mcrs -p 127.0.0.1:8601:8601 -p 25565:25565 \
#       -v mcrs-data:/data -v "$PWD/vanilla:/vanilla:ro" mcrs
#
# NOTHING from Mojang is baked into the image. mcrs reads vanilla data from YOUR official
# server.jar at runtime: put it in a host directory and mount that directory at /vanilla
# (read-only). See docs/deployment.md.
#
# Environment variables (all optional):
#   MCRS_MODE          panel (default) | server       what the container runs
#   MCRS_VANILLA       /vanilla/server.jar            vanilla data source (jar or extracted dir)
#   MCRS_LOG           info                           mcrs log filter (trace|debug|info|warn|error)
#   -- panel mode --
#   MCRS_PANEL_BIND    0.0.0.0:8601                   panel listen address
#   MCRS_PANEL_TLS     self-signed | files | off      TLS mode (files: set tls-cert/tls-key in
#                                                     /data/panel/panel.toml; off: only behind a
#                                                     TLS reverse proxy, see docs/deployment.md)
#   MCRS_PANEL_DATA    /data/panel                    panel state (db, config, instances, backups)
#   -- server mode --
#   MCRS_SERVER_DIR    /data/server                   server directory (server.properties, world/)
#   MCRS_EULA          (unset)                        set to true to write eula.txt = you accept
#                                                     https://aka.ms/MinecraftEULA (server mode only)
#   MCRS_THREADS       (unset = all CPUs)             worker pool size
#   MCRS_EXTRA_ARGS    (unset)                        extra arguments for mcrs / mcrs-panel
# Ports: 25565/tcp game, 8601/tcp panel (HTTPS by default), 25900-25999/tcp management
# protocol (the panel binds these to 127.0.0.1 inside the container; do not publish them).
# Volumes: /data (state, worlds, backups), /vanilla (your server.jar, mount read-only).

ARG RUST_VERSION=1.99.1
ARG NODE_VERSION=22
ARG DEBIAN_RELEASE=bookworm

# ---------------------------------------------------------------------------------------------
# 1. Web UI (React + Vite). Output: /src/web/dist
# ---------------------------------------------------------------------------------------------
FROM docker.io/library/node:${NODE_VERSION}-${DEBIAN_RELEASE}-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# ---------------------------------------------------------------------------------------------
# 2. Rust release build (--locked: Cargo.lock is authoritative)
# ---------------------------------------------------------------------------------------------
FROM docker.io/library/rust:${RUST_VERSION}-slim-${DEBIAN_RELEASE} AS build
# Build with a fixed timestamp and without embedding the build paths, so the same sources give
# the same binaries. SOURCE_DATE_EPOCH can be overridden with --build-arg (CI passes the commit time).
ARG SOURCE_DATE_EPOCH=0
ENV SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH} \
    CARGO_TERM_COLOR=never \
    RUSTFLAGS="--remap-path-prefix=/src=/build --remap-path-prefix=/usr/local/cargo=/cargo --remap-path-prefix=/usr/local/rustup=/rustup -C strip=symbols -C link-arg=-Wl,--build-id=none"
WORKDIR /src
# rust-toolchain.toml is deliberately not copied: the image already contains rustc ${RUST_VERSION}.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY --from=web /src/web/dist ./web/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    rustc --version \
 && cargo build --release --locked -p mc-server -p mc-panel \
 && install -D -m 0755 target/release/mcrs /out/mcrs \
 && install -D -m 0755 target/release/mcrs-panel /out/mcrs-panel

# ---------------------------------------------------------------------------------------------
# 3. Runtime image: Debian slim, no Java, no compiler, non-root.
# ---------------------------------------------------------------------------------------------
FROM docker.io/library/debian:${DEBIAN_RELEASE}-slim AS runtime
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="mcrs" \
      org.opencontainers.image.description="Rust Minecraft Java Edition 26.3 server and web admin panel" \
      org.opencontainers.image.source="https://github.com/riyadmondol2006/minecraft-server-rust-rewrite" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"

# Debian point-release package pins would break rebuilds; the base image tag is the pin.
# hadolint ignore=DL3008
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl tini tzdata \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 mcrs \
 && useradd --system --uid 10001 --gid mcrs --home-dir /data --shell /usr/sbin/nologin mcrs \
 && install -d -o mcrs -g mcrs -m 0750 /data /data/panel /data/server \
 && install -d -o root -g root -m 0755 /vanilla

COPY --from=build /out/mcrs /out/mcrs-panel /usr/local/bin/
COPY deploy/docker/entrypoint.sh /usr/local/bin/mcrs-entrypoint
COPY deploy/docker/healthcheck.sh /usr/local/bin/mcrs-healthcheck
RUN chmod 0755 /usr/local/bin/mcrs-entrypoint /usr/local/bin/mcrs-healthcheck

ENV MCRS_MODE=panel \
    MCRS_VANILLA=/vanilla/server.jar \
    MCRS_PANEL_BIND=0.0.0.0:8601 \
    MCRS_PANEL_TLS=self-signed \
    MCRS_PANEL_DATA=/data/panel \
    MCRS_SERVER_DIR=/data/server \
    MCRS_LOG=info \
    HOME=/data

USER 10001:10001
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8601/tcp 25565/tcp
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 CMD ["/usr/local/bin/mcrs-healthcheck"]
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/mcrs-entrypoint"]
