#!/usr/bin/env bash
# mcrs installer for Linux (systemd).
#
#   sudo ./install.sh                      install from the directory next to this script (release tarball)
#                                          or from ../target/release (source checkout)
#   sudo ./install.sh --uninstall          remove binaries and units, keep /var/lib/mcrs (your worlds)
#   sudo ./install.sh --uninstall --purge  ... and delete /var/lib/mcrs, /etc/mcrs and the service user
#   ./install.sh --prefix /tmp/stage --dry-run   try it without root
#
# Idempotent: running it again upgrades binaries and units in place and keeps your configuration.
# It never touches, downloads or ships Mojang's server.jar: you place your own copy (see "next steps").
set -euo pipefail

OPT_DIR=/opt/mcrs
STATE_DIR=/var/lib/mcrs
SERVICE_USER=mcrs
PREFIX=/
BIN_SRC=
DRY_RUN=0
UNINSTALL=0
PURGE=0
ASSUME_YES=0
NO_SYSTEMD=0

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"

usage() {
    cat <<'EOF'
Usage: install.sh [options]

  --prefix DIR       Treat DIR as the filesystem root (staged install, like DESTDIR). Implies no user
                     creation, chown or systemctl calls. Paths written into unit files stay final paths.
  --opt-dir DIR      Where binaries live (default /opt/mcrs; binaries go to DIR/bin).
  --state-dir DIR    Servers, worlds, panel data (default /var/lib/mcrs).
  --user NAME        Service account (default mcrs).
  --binaries DIR     Directory containing the `mcrs` and `mcrs-panel` executables.
  --no-systemd       Do not install unit files.
  --dry-run          Print what would be done, change nothing.
  --uninstall        Remove what this script installed (keeps the state directory).
  --purge            With --uninstall: also delete the state directory, /etc/mcrs and the service user.
  -y, --yes          Do not ask for confirmation (--purge).
  -h, --help         This help.

--opt-dir, --state-dir and --user are baked into the unit files; they must not contain spaces or shell
metacharacters (systemd unit syntax). --prefix and --binaries may contain spaces.
EOF
}

die() {
    printf 'install.sh: error: %s\n' "$*" >&2
    exit 1
}
info() { printf '==> %s\n' "$*"; }
warn() { printf 'install.sh: warning: %s\n' "$*" >&2; }

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) [ $# -ge 2 ] || die "--prefix needs a value"; PREFIX="$2"; shift 2 ;;
        --opt-dir) [ $# -ge 2 ] || die "--opt-dir needs a value"; OPT_DIR="$2"; shift 2 ;;
        --state-dir) [ $# -ge 2 ] || die "--state-dir needs a value"; STATE_DIR="$2"; shift 2 ;;
        --user) [ $# -ge 2 ] || die "--user needs a value"; SERVICE_USER="$2"; shift 2 ;;
        --binaries) [ $# -ge 2 ] || die "--binaries needs a value"; BIN_SRC="$2"; shift 2 ;;
        --no-systemd) NO_SYSTEMD=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        --purge) PURGE=1; shift ;;
        -y | --yes) ASSUME_YES=1; shift ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; die "unknown option: $1" ;;
    esac
done

# ---- validation ------------------------------------------------------------------------------
[[ "$OPT_DIR" =~ ^/[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$ ]] || die "--opt-dir must be an absolute path of [A-Za-z0-9._-] components"
[[ "$STATE_DIR" =~ ^/[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)+$ ]] || die "--state-dir must be an absolute path (at least two components) of [A-Za-z0-9._-] components"
[[ "$SERVICE_USER" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || die "--user must be a valid system account name"
[ "$SERVICE_USER" != root ] || die "refusing to run the services as root"
[ -n "$PREFIX" ] || die "--prefix must not be empty"
[[ "$PREFIX" == /* ]] || PREFIX="$(pwd -P)/$PREFIX"
PREFIX="${PREFIX%/}"  # "/" becomes "", so "$PREFIX/etc" works for both
if [ -z "$PREFIX" ]; then STAGED=0; else STAGED=1; fi
[ "$PURGE" -eq 0 ] || [ "$UNINSTALL" -eq 1 ] || die "--purge only makes sense with --uninstall"

P="$PREFIX"
BIN_DIR="$OPT_DIR/bin"
ENV_DIR=/etc/mcrs
UNIT_DIR=/etc/systemd/system
USER_UNIT_DIR=/etc/systemd/user
LINK_DIR=/usr/local/bin

# ---- helpers ---------------------------------------------------------------------------------
# run CMD...: execute, or print in --dry-run mode.
run() {
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}

# Owner arguments are only used on a real (non-staged) install.
OWN_ARGS=()
own() { # own USER GROUP -> sets OWN_ARGS
    OWN_ARGS=()
    if [ "$STAGED" -eq 0 ]; then OWN_ARGS=(-o "$1" -g "$2"); fi
}

need_root() {
    if [ "$STAGED" -eq 0 ] && [ "$DRY_RUN" -eq 0 ] && [ "$(id -u)" -ne 0 ]; then
        die "must run as root (try: sudo $0 ...), or use --prefix DIR to stage the files without root"
    fi
}

have_systemd() {
    [ "$STAGED" -eq 0 ] && [ "$DRY_RUN" -eq 0 ] && command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]
}

# install_file MODE SRC DEST [OWNER GROUP]: atomic replace (temp file + rename), reports changes.
install_file() {
    local mode="$1" src="$2" dest="$3" owner="${4:-}" group="${5:-}"
    local state=new
    if [ -f "$dest" ]; then
        if cmp -s "$src" "$dest"; then state=unchanged; else state=updated; fi
    fi
    if [ "$state" = unchanged ] && [ "$DRY_RUN" -eq 0 ]; then
        printf '    %-9s %s\n' "$state" "$dest"
        return 0
    fi
    local tmp="$dest.mcrs-new.$$"
    own "${owner:-root}" "${group:-root}"
    run install -m "$mode" ${OWN_ARGS[@]+"${OWN_ARGS[@]}"} -- "$src" "$tmp"
    run mv -f -- "$tmp" "$dest"
    [ "$DRY_RUN" -eq 1 ] || printf '    %-9s %s\n' "$state" "$dest"
}

# render_unit SRC OUT: apply --opt-dir/--state-dir/--user to a unit template.
render_unit() {
    local esc_opt esc_state
    esc_opt="${OPT_DIR//&/\\&}"
    esc_state="${STATE_DIR//&/\\&}"
    sed -e "s|/opt/mcrs|$esc_opt|g" \
        -e "s|/var/lib/mcrs|$esc_state|g" \
        -e "s|^User=mcrs\$|User=$SERVICE_USER|" \
        -e "s|^Group=mcrs\$|Group=$SERVICE_USER|" \
        -e "s|^SocketUser=mcrs\$|SocketUser=$SERVICE_USER|" \
        -e "s|^SocketGroup=mcrs\$|SocketGroup=$SERVICE_USER|" \
        -- "$1" >"$2"
}

find_nologin() {
    local c
    for c in /usr/sbin/nologin /sbin/nologin /usr/bin/nologin /bin/false; do
        [ -x "$c" ] && { printf '%s' "$c"; return; }
    done
    printf '/bin/false'
}

# ---- uninstall -------------------------------------------------------------------------------
do_uninstall() {
    need_root
    info "Uninstalling mcrs (state directory $STATE_DIR is $([ "$PURGE" -eq 1 ] && echo 'DELETED' || echo 'kept'))"
    if [ "$PURGE" -eq 1 ] && [ "$ASSUME_YES" -eq 0 ] && [ "$DRY_RUN" -eq 0 ]; then
        printf 'This permanently deletes %s%s (worlds, panel database, backups), %s%s and user %s.\nType "delete" to continue: ' \
            "$P" "$STATE_DIR" "$P" "$ENV_DIR" "$SERVICE_USER"
        local answer
        read -r answer || answer=
        [ "$answer" = delete ] || die "aborted"
    fi

    if have_systemd; then
        for u in mcrs-panel.service mcrs.service mcrs.socket; do
            systemctl disable --now "$u" >/dev/null 2>&1 || true
        done
    elif [ "$STAGED" -eq 0 ]; then
        info "systemd not running: skipping service stop"
    fi
    for f in "$UNIT_DIR/mcrs.service" "$UNIT_DIR/mcrs.socket" "$UNIT_DIR/mcrs-panel.service" "$USER_UNIT_DIR/mcrs-panel.service"; do
        if [ -e "$P$f" ]; then run rm -f -- "$P$f"; fi
    done

    local b
    for b in mcrs mcrs-panel; do
        # Remove the convenience symlink only if it still points at our binary.
        if [ -L "$P$LINK_DIR/$b" ] && [ "$(readlink -- "$P$LINK_DIR/$b")" = "$BIN_DIR/$b" ]; then
            run rm -f -- "$P$LINK_DIR/$b"
        fi
        if [ -e "$P$BIN_DIR/$b" ]; then run rm -f -- "$P$BIN_DIR/$b"; fi
    done
    if [ -d "$P$BIN_DIR" ]; then run rmdir --ignore-fail-on-non-empty -- "$P$BIN_DIR"; fi
    if [ -d "$P$OPT_DIR" ]; then run rmdir --ignore-fail-on-non-empty -- "$P$OPT_DIR"; fi

    if [ "$PURGE" -eq 1 ]; then
        if [ -d "$P$STATE_DIR" ]; then run rm -rf --one-file-system -- "${P:?}$STATE_DIR"; fi
        if [ -d "$P$ENV_DIR" ]; then run rm -rf --one-file-system -- "${P:?}$ENV_DIR"; fi
        if [ "$STAGED" -eq 0 ] && getent passwd "$SERVICE_USER" >/dev/null 2>&1; then
            run userdel "$SERVICE_USER" || warn "could not remove user $SERVICE_USER"
        fi
    else
        if [ -d "$P$ENV_DIR" ]; then info "kept $ENV_DIR and $STATE_DIR (use --purge to delete them)"; fi
    fi
    if have_systemd; then systemctl daemon-reload; fi
    info "Done."
}

# ---- install ---------------------------------------------------------------------------------
locate_binaries() {
    local cand
    if [ -n "$BIN_SRC" ]; then
        cand=("$BIN_SRC")
    else
        # tarball root (install.sh next to the binaries), tarball deploy/ dir, source checkout
        cand=("$SCRIPT_DIR" "$SCRIPT_DIR/bin" "$SCRIPT_DIR/.." "$SCRIPT_DIR/../target/release")
    fi
    local d
    for d in "${cand[@]}"; do
        if [ -f "$d/mcrs" ] && [ -x "$d/mcrs" ] && [ -f "$d/mcrs-panel" ] && [ -x "$d/mcrs-panel" ]; then
            BIN_SRC="$(cd -- "$d" && pwd -P)"
            return 0
        fi
    done
    die "cannot find the mcrs and mcrs-panel executables (looked in: ${cand[*]}). Download a release tarball and run this script from it, build with 'cargo build --release --locked -p mc-server -p mc-panel', or pass --binaries DIR."
}

do_install() {
    need_root
    locate_binaries
    local unit_src="$SCRIPT_DIR/systemd"
    if [ "$NO_SYSTEMD" -eq 0 ] && [ ! -d "$unit_src" ]; then
        die "unit files not found in $unit_src (use --no-systemd to skip them)"
    fi

    info "Installing mcrs from $BIN_SRC"
    info "  binaries   $P$BIN_DIR"
    info "  state      $P$STATE_DIR"
    info "  service    user '$SERVICE_USER'$([ "$STAGED" -eq 1 ] && echo '  (staged install: no user, chown or systemctl)')"

    # Service account.
    if [ "$STAGED" -eq 0 ]; then
        if getent passwd "$SERVICE_USER" >/dev/null 2>&1; then
            info "user $SERVICE_USER already exists"
        else
            info "creating system user $SERVICE_USER"
            run useradd --system --user-group --home-dir "$STATE_DIR" --no-create-home --shell "$(find_nologin)" "$SERVICE_USER"
        fi
    fi

    # Directories: binaries are root-owned; state belongs to the service user; vanilla/ is root-owned and
    # group-readable so the services can read the jar but never modify it.
    info "creating directories"
    run install -d -m 0755 -- "$P$OPT_DIR" "$P$BIN_DIR" "$P$LINK_DIR"
    own "$SERVICE_USER" "$SERVICE_USER"
    run install -d -m 0750 ${OWN_ARGS[@]+"${OWN_ARGS[@]}"} -- "$P$STATE_DIR" "$P$STATE_DIR/server" "$P$STATE_DIR/panel"
    own root "$SERVICE_USER"
    run install -d -m 0750 ${OWN_ARGS[@]+"${OWN_ARGS[@]}"} -- "$P$STATE_DIR/vanilla"
    run install -d -m 0755 -- "$P$ENV_DIR"

    # Binaries (atomic replace: safe while a server is running; restart it to pick up the new one).
    info "installing binaries"
    install_file 0755 "$BIN_SRC/mcrs" "$P$BIN_DIR/mcrs"
    install_file 0755 "$BIN_SRC/mcrs-panel" "$P$BIN_DIR/mcrs-panel"
    run ln -sfn -- "$BIN_DIR/mcrs" "$P$LINK_DIR/mcrs"
    run ln -sfn -- "$BIN_DIR/mcrs-panel" "$P$LINK_DIR/mcrs-panel"

    # Optional environment files (never overwritten).
    info "writing default environment files (kept if present)"
    local tmp env
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064  # expand $tmp now
    trap "rm -rf -- '$tmp'" EXIT
    for env in mcrs.env mcrs-panel.env; do
        if [ -e "$P$ENV_DIR/$env" ]; then
            printf '    %-9s %s\n' kept "$P$ENV_DIR/$env"
            continue
        fi
        {
            printf '# Extra environment for %s.service (KEY=value per line). Read by systemd; edit, then restart.\n' "${env%.env}"
            printf '# MCRS_LOG=debug\n'
            printf '# MCRS_VANILLA=%s/vanilla/server.jar\n' "$STATE_DIR"
        } >"$tmp/$env"
        install_file 0644 "$tmp/$env" "$P$ENV_DIR/$env"
    done

    # Units.
    if [ "$NO_SYSTEMD" -eq 0 ]; then
        info "installing systemd units"
        run install -d -m 0755 -- "$P$UNIT_DIR" "$P$USER_UNIT_DIR"
        local f name
        for f in "$unit_src/mcrs.service" "$unit_src/mcrs.socket" "$unit_src/mcrs-panel.service"; do
            name="$(basename -- "$f")"
            render_unit "$f" "$tmp/$name"
            install_file 0644 "$tmp/$name" "$P$UNIT_DIR/$name"
        done
        render_unit "$unit_src/user/mcrs-panel.service" "$tmp/user-mcrs-panel.service"
        install_file 0644 "$tmp/user-mcrs-panel.service" "$P$USER_UNIT_DIR/mcrs-panel.service"
        if have_systemd; then systemctl daemon-reload; fi
    fi

    print_next_steps
}

print_next_steps() {
    cat <<EOF

mcrs is installed. Next steps:

 1. Put YOUR official Minecraft server.jar where mcrs can read its data (it is never downloaded or shipped):
        sudo install -m 0640 -o root -g $SERVICE_USER /path/to/server.jar $STATE_DIR/vanilla/server.jar

 2. Choose how to run it (not started automatically):

    a) Web panel (recommended; manages one or more servers):
        sudo systemctl enable --now mcrs-panel
        sudo journalctl -u mcrs-panel | grep -i "setup token"    # one-time token to create the owner account
        # open https://127.0.0.1:8601 (self-signed certificate; use an SSH tunnel or a reverse proxy remotely)
        # In the panel: create an instance of type "mcrs" and accept the Minecraft EULA there.
        # Per-instance memory/CPU limits need the user-manager variant, see docs/deployment.md.

    b) A single server without the panel:
        echo 'eula=true' | sudo -u $SERVICE_USER tee $STATE_DIR/server/eula.txt   # only after reading https://aka.ms/MinecraftEULA
        sudo systemctl enable --now mcrs
        sudo journalctl -fu mcrs
        echo 'whitelist add YourName' | sudo tee /run/mcrs.console       # console commands via the FIFO

 3. Open the game port (25565/tcp) in your firewall; keep the panel port closed to the internet unless it
    is behind a TLS reverse proxy. Details, sizing and backups: docs/deployment.md.

Uninstall: sudo $0 --uninstall      (add --purge to also delete $STATE_DIR and the '$SERVICE_USER' user)
EOF
}

if [ "$UNINSTALL" -eq 1 ]; then do_uninstall; else do_install; fi
