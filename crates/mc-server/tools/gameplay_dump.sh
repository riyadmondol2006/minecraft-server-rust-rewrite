#!/usr/bin/env bash
# Dev-only: regenerate crates/mc-server/src/block/classes.rs from the user's server jar.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LIB="$ROOT/run/extractor/libraries"
if [ ! -d "$LIB" ]; then "$ROOT/tools/java-extractor/build.sh"; fi
OUT="$ROOT/run/gameplay-arch/classes"
mkdir -p "$OUT"
/usr/bin/javac -encoding UTF-8 -cp "$ROOT/reference/server-26.3.jar:$LIB/*" -d "$OUT" "$ROOT/crates/mc-server/tools/GameplayDump.java"
WORK="$(mktemp -d "$ROOT/run/gameplay-arch/session.XXXXXXXX")"
cd "$WORK"
/usr/bin/java -Xmx1G -cp "$OUT:$ROOT/reference/server-26.3.jar:$LIB/*" GameplayDump "$ROOT/reference/extracted/gameplay_classes.json" > "$WORK/dump.log" 2>&1
python3 -I "$ROOT/crates/mc-server/tools/gen_classes.py" "$ROOT/reference/extracted/gameplay_classes.json" "$ROOT/crates/mc-server/src/block/classes.rs"
