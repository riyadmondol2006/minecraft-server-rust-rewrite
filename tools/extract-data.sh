#!/usr/bin/env bash
# Extracts vanilla reference data from the user's own official server.jar.
# Requires Java 25 at *development* time only. The production server never runs Java.
#
#   tools/extract-data.sh [path/to/server.jar]
#
# Produces (gitignored, never redistributed):
#   reference/server-<ver>.jar      inner server jar
#   reference/version.json
#   reference/generated/            data-generator reports + vanilla data pack
#   reference/src/                  decompiled sources (only if jadx is installed; for developers)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
JAR="$(realpath "${1:-$ROOT/server.jar}")"  # absolute: the data generator runs from $TMP
REF="$ROOT/reference"
mkdir -p "$REF"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
unzip -q -o "$JAR" -d "$TMP/outer"
INNER="$(ls "$TMP"/outer/META-INF/versions/*/server-*.jar | head -1)"
cp "$INNER" "$REF/"
unzip -q -o "$INNER" version.json -d "$REF"
( cd "$TMP" && java -DbundlerMainClass=net.minecraft.data.Main -jar "$JAR" --reports --server --output "$TMP/generated" >/dev/null )
rm -rf "$REF/generated" && mv "$TMP/generated" "$REF/generated"
if command -v jadx >/dev/null && [ ! -d "$REF/src" ]; then
  jadx -d "$REF/src" --no-res -j "$(nproc)" "$REF/$(basename "$INNER")" >/dev/null 2>&1 || true
fi
python3 -I "$ROOT/tools/datagen/gen_mc_data.py" "$ROOT"
echo "Reference data ready in $REF"
"$ROOT/tools/java-extractor/run.sh" extract --out "$REF/extracted"
python3 -I "$ROOT/tools/datagen/gen_mc_data.py" "$ROOT"
