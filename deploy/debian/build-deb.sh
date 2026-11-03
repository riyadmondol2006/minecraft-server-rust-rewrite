#!/usr/bin/env bash
# Build a Debian package (mcrs_<version>_<arch>.deb) from built mcrs + mcrs-panel binaries.
#
#   deploy/debian/build-deb.sh VERSION DEB_ARCH BIN_DIR OUT_DIR
#   e.g. deploy/debian/build-deb.sh 0.1.0 amd64 target/release dist
#
# The file layout comes from deploy/install.sh (staged install), so a .deb install and the tarball
# installer agree: binaries in /opt/mcrs/bin (+ /usr/bin links), state in /var/lib/mcrs owned by the
# `mcrs` system user, environment files in /etc/mcrs (conffiles), units in /lib/systemd/system.
# Nothing is started on install: the services need your own server.jar first.
set -euo pipefail

[ $# -eq 4 ] || { echo "usage: $0 VERSION DEB_ARCH BIN_DIR OUT_DIR" >&2; exit 2; }
VERSION=$1
ARCH=$2
BIN=$(cd -- "$3" && pwd -P)
OUT=$4
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
case "$ARCH" in amd64 | arm64) ;; *) echo "unsupported architecture: $ARCH" >&2; exit 2 ;; esac
for b in mcrs mcrs-panel; do [ -x "$BIN/$b" ] || { echo "missing $BIN/$b" >&2; exit 1; }; done

WORK=$(mktemp -d)
trap 'rm -rf -- "${WORK:?}"' EXIT
STAGE="$WORK/stage"
PKG="$WORK/pkg"

bash "$ROOT/deploy/install.sh" --prefix "$STAGE" --binaries "$BIN" > "$WORK/install.log"

install -d -m 0755 "$PKG/DEBIAN" "$PKG/lib/systemd/system" "$PKG/usr/lib/systemd/user" "$PKG/usr/bin" \
    "$PKG/etc/mcrs" "$PKG/usr/share/doc/mcrs"
cp -a "$STAGE/opt" "$PKG/"
install -m 0644 "$STAGE"/etc/systemd/system/* "$PKG/lib/systemd/system/"
install -m 0644 "$STAGE"/etc/systemd/user/* "$PKG/usr/lib/systemd/user/"
install -m 0644 "$STAGE"/etc/mcrs/* "$PKG/etc/mcrs/"
ln -s /opt/mcrs/bin/mcrs "$PKG/usr/bin/mcrs"
ln -s /opt/mcrs/bin/mcrs-panel "$PKG/usr/bin/mcrs-panel"
install -m 0644 "$ROOT/README.md" "$ROOT/docs/deployment.md" "$ROOT/docs/panel.md" "$ROOT/docs/mcrs-toml.md" \
    "$PKG/usr/share/doc/mcrs/"
{
    echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
    echo "Upstream-Name: mcrs"
    echo "Source: https://github.com/riyadmondol2006/minecraft-server-rust-rewrite"
    echo ""
    echo "Files: *"
    echo "Copyright: 2026 the mcrs contributors"
    echo "License: MIT or Apache-2.0"
    echo ""
    echo "License: MIT or Apache-2.0"
    echo " Dual-licensed under the MIT license or the Apache License 2.0, at your option."
    echo " Full texts: LICENSE-MIT and LICENSE-APACHE in the source repository."
    echo " Minecraft is a trademark of Mojang AB; this package contains no Mojang code or data."
} > "$PKG/usr/share/doc/mcrs/copyright"

SIZE=$(du -sk --exclude=DEBIAN "$PKG" | cut -f1)
cat > "$PKG/DEBIAN/control" <<EOF
Package: mcrs
Version: $VERSION
Architecture: $ARCH
Maintainer: riyadmondol2006 <riyadmondol2006@gmail.com>
Installed-Size: $SIZE
Depends: libc6 (>= 2.34), passwd
Recommends: ca-certificates
Section: games
Priority: optional
Homepage: https://github.com/riyadmondol2006/minecraft-server-rust-rewrite
Description: Minecraft Java Edition 26.3 server written in Rust, with a web panel
 mcrs is a from-scratch Rust implementation of the Minecraft Java Edition 26.3
 dedicated server (protocol 777) with vanilla-exact world generation and
 lighting, plus mcrs-panel, a web dashboard that runs and supervises servers.
 It needs your own official server.jar for the vanilla data (never shipped).
EOF
printf '/etc/mcrs/mcrs.env\n/etc/mcrs/mcrs-panel.env\n' > "$PKG/DEBIAN/conffiles"

cat > "$PKG/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if ! getent passwd mcrs >/dev/null; then
        nologin=/usr/sbin/nologin; [ -x "$nologin" ] || nologin=/bin/false
        useradd --system --user-group --home-dir /var/lib/mcrs --no-create-home --shell "$nologin" mcrs
    fi
    install -d -m 0750 -o mcrs -g mcrs /var/lib/mcrs /var/lib/mcrs/server /var/lib/mcrs/panel
    install -d -m 0750 -o root -g mcrs /var/lib/mcrs/vanilla
    if [ -d /run/systemd/system ]; then systemctl daemon-reload >/dev/null 2>&1 || true; fi
    if [ -z "$2" ]; then
        cat <<'MSG'
mcrs installed. Next steps:
  1. sudo install -m 0640 -o root -g mcrs /path/to/your/server.jar /var/lib/mcrs/vanilla/server.jar
  2. sudo systemctl enable --now mcrs-panel        # web panel on https://127.0.0.1:8601
     sudo journalctl -u mcrs-panel | grep -i "setup token"
Docs: /usr/share/doc/mcrs/deployment.md
MSG
    else
        echo "mcrs upgraded: restart running services to use the new binaries (systemctl restart mcrs-panel / mcrs)."
    fi
fi
exit 0
EOF
cat > "$PKG/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = remove ] && [ -d /run/systemd/system ]; then
    systemctl stop mcrs-panel.service mcrs.service mcrs.socket >/dev/null 2>&1 || true
    systemctl disable mcrs-panel.service mcrs.service mcrs.socket >/dev/null 2>&1 || true
fi
exit 0
EOF
cat > "$PKG/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then systemctl daemon-reload >/dev/null 2>&1 || true; fi
if [ "$1" = purge ]; then
    echo "mcrs purged. Worlds, backups and panel data in /var/lib/mcrs and the 'mcrs' user were kept;"
    echo "remove them yourself if you no longer need them."
fi
exit 0
EOF
chmod 0755 "$PKG/DEBIAN/postinst" "$PKG/DEBIAN/prerm" "$PKG/DEBIAN/postrm"

mkdir -p "$OUT"
DEB="$OUT/mcrs_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group -Zxz --build "$PKG" "$DEB" >/dev/null
echo "$DEB"
