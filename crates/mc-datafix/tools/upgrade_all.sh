#!/usr/bin/env bash
# Upgrade a copy of every generated world with the official 26.3 server (--forceUpgrade).
set -u
. "$(dirname "$(readlink -f "$0")")/env.sh"
mkdir -p "$RUN/upgraded"
for v in $VERSIONS; do
  [ -f "$RUN/upgraded/$v/.done" ] && continue
  if python3 -I "$TOOLS/force_upgrade.py" "$RUN/worlds/$v/world" "$RUN/upgraded/$v" "$ROOT/server.jar" 25798 | grep -q '^upgraded'; then
    rm -rf "$RUN/upgraded/$v/libraries" "$RUN/upgraded/$v/versions"; touch "$RUN/upgraded/$v/.done"; echo "$v ok"
  else echo "$v FAILED (see $RUN/upgraded/$v/upgrade.log)"; fi
done
