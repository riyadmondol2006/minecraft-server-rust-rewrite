#!/usr/bin/env bash
# Generate one small test world per version with its official server (ports 25791-25798).
# 1.18.2-1.21.11 need Java 21 ($JAVA21, default /usr/lib/jvm/java-21/bin/java); 26.x Java 25.
set -u
. "$(dirname "$(readlink -f "$0")")/env.sh"
port=25790
for v in $VERSIONS; do
  port=$((port+1))
  [ -f "$RUN/worlds/$v/.done" ] && continue
  rm -rf "$RUN/worlds/$v"; mkdir -p "$RUN/worlds"
  J="${JAVA21:-/usr/lib/jvm/java-21/bin/java}"; case "$v" in 26.*) J="${JAVA25:-/usr/bin/java}";; esac
  if timeout 1500 python3 -I "$TOOLS/gen_world.py" "$v" "$RUN/jars/server-$v.jar" "$J" "$port" "$RUN/worlds/$v" > "$RUN/worlds/$v.out" 2>&1; then
    rm -rf "$RUN/worlds/$v/libraries" "$RUN/worlds/$v/versions"
    touch "$RUN/worlds/$v/.done"; echo "$v ok"
  else echo "$v FAILED (see $RUN/worlds/$v.out)"; fi
done
