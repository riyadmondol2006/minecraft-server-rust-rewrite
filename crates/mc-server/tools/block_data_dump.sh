#!/usr/bin/env bash
# Dev-only: regenerate crates/mc-server/src/block/vanilla.rs from the user's server jar.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LIB="$ROOT/run/extractor/libraries"
if [ ! -d "$LIB" ]; then "$ROOT/tools/java-extractor/build.sh"; fi
OUT="$ROOT/run/gameplay-b/classes"
mkdir -p "$OUT"
/usr/bin/javac -encoding UTF-8 -cp "$ROOT/reference/server-26.3.jar:$LIB/*" -d "$OUT" "$ROOT/crates/mc-server/tools/BlockDataDump.java"
WORK="$(mktemp -d "$ROOT/run/gameplay-b/session.XXXXXXXX")"
cd "$WORK"
/usr/bin/java -Xmx1G -cp "$OUT:$ROOT/reference/server-26.3.jar:$LIB/*" BlockDataDump "$WORK/block_data.json" > "$WORK/dump.log" 2>&1
python3 -I "$ROOT/crates/mc-server/tools/gen_block_data.py" "$WORK/block_data.json" "$ROOT/crates/mc-server/src/block/vanilla.rs"
rm -rf "$WORK"
