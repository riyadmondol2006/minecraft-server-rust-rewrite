#!/bin/sh
# Container entrypoint: starts the panel (default) or a single mcrs server.
# `docker run IMAGE mcrs-panel reset-password alice` and similar commands run as given.
set -eu

case "${1:-}" in
    mcrs | mcrs-panel | sh | bash) exec "$@" ;;
esac

# Word splitting of MCRS_EXTRA_ARGS is intentional (it is a list of simple flags).
# shellcheck disable=SC2086
case "${MCRS_MODE:-panel}" in
    panel)
        mkdir -p "$MCRS_PANEL_DATA"
        exec mcrs-panel --data-dir "$MCRS_PANEL_DATA" --bind "$MCRS_PANEL_BIND" --tls "$MCRS_PANEL_TLS" ${MCRS_EXTRA_ARGS:-}
        ;;
    server)
        mkdir -p "$MCRS_SERVER_DIR"
        # Accepting the Minecraft EULA is your decision: it is only written when you set MCRS_EULA=true.
        # (Panel mode: accept it per instance in the panel.)
        case "${MCRS_EULA:-}" in
            [Tt][Rr][Uu][Ee])
                printf '# https://aka.ms/MinecraftEULA (accepted via MCRS_EULA=true)\neula=true\n' >"$MCRS_SERVER_DIR/eula.txt"
                ;;
        esac
        set -- --nogui --universe "$MCRS_SERVER_DIR"
        [ -n "${MCRS_THREADS:-}" ] && set -- "$@" --threads "$MCRS_THREADS"
        exec mcrs "$@" ${MCRS_EXTRA_ARGS:-}
        ;;
    *)
        echo "mcrs-entrypoint: MCRS_MODE must be 'panel' or 'server' (got '${MCRS_MODE}')" >&2
        exit 2
        ;;
esac
