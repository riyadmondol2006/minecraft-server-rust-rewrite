#!/usr/bin/env bash
# Dev-only (agent A): regenerate crates/mc-server/src/entity/generated.rs from the user's jar.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LIB="$ROOT/run/extractor/libraries"
if [ ! -d "$LIB" ]; then "$ROOT/tools/java-extractor/build.sh"; fi
OUT="$ROOT/run/gameplay-a/classes"
mkdir -p "$OUT"
/usr/bin/javac -encoding UTF-8 -cp "$ROOT/reference/server-26.3.jar:$LIB/*" -d "$OUT" "$ROOT/crates/mc-server/tools/EntityDump.java"
WORK="$(mktemp -d "$ROOT/run/gameplay-a/session.XXXXXXXX")"
cd "$WORK"
/usr/bin/java -Xmx1G -cp "$OUT:$ROOT/reference/server-26.3.jar:$LIB/*" EntityDump "$WORK/entity_dump.txt" > "$WORK/dump.log" 2>&1
python3 -I "$ROOT/crates/mc-server/tools/gen_entity.py" "$WORK/entity_dump.txt" "$ROOT/crates/mc-server/src/entity/generated.rs"
rm -rf "$WORK"
