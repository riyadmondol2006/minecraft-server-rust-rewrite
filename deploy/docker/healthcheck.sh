#!/bin/sh
# Container health check. panel: GET /api/v1/health (self-signed certificate accepted, loopback only).
# server: the game port accepts TCP connections (a full status ping needs a Minecraft client).
set -eu

case "${MCRS_MODE:-panel}" in
    panel)
        port="${MCRS_PANEL_BIND##*:}"
        scheme=https
        [ "${MCRS_PANEL_TLS:-self-signed}" = off ] && scheme=http
        exec curl --fail --silent --show-error --insecure --max-time 4 --output /dev/null \
            "$scheme://127.0.0.1:$port/api/v1/health"
        ;;
    server)
        port="$(sed -n 's/^server-port=//p' "${MCRS_SERVER_DIR:-/data/server}/server.properties" 2>/dev/null | tail -n 1)"
        exec bash -c "exec 3<>/dev/tcp/127.0.0.1/${port:-25565}"
        ;;
    *) exit 2 ;;
esac
