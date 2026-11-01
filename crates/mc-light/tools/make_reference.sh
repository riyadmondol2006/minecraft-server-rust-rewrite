#!/usr/bin/env bash
# Regenerate mc-light's differential-test reference data under run/light/ (gitignored):
#   props/            per-state light properties + face occlusion from the official jar
#   vanilla/*-relit   vanilla worlds relit from scratch by the official server (--eraseCache)
#   vanilla/normal-a-{cmds,sky,quirk}   the relit world after console block changes
#   vanilla/normal-a-quirk-relit        the quirk world relit from scratch again
# Needs server.jar at the repo root and Java 25 at /usr/bin/java. Uses port 25760.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
L="$ROOT/run/light"
V="$L/vanilla"
TOOLS="$ROOT/crates/mc-light/tools"
mkdir -p "$L/libraries" "$L/classes" "$L/props" "$V"
python3 -I - "$ROOT" "$L/libraries" <<'PY'
import pathlib, sys, zipfile
root, dst = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
with zipfile.ZipFile(root / "server.jar") as z:
    for n in z.namelist():
        if n.startswith("META-INF/libraries/") and n.endswith(".jar"):
            p = dst / pathlib.Path(n).name
            if not p.exists():
                p.write_bytes(z.read(n))
    for n in z.namelist():
        if n.startswith("META-INF/versions/") and n.endswith(".jar"):
            p = dst.parent / "server-inner.jar"
            if not p.exists():
                p.write_bytes(z.read(n))
PY
JAR="$ROOT/reference/server-26.3.jar"; [ -f "$JAR" ] || JAR="$L/server-inner.jar"
/usr/bin/javac -encoding UTF-8 -cp "$JAR:$L/libraries/*" -d "$L/classes" "$TOOLS/LightProps.java"
(cd "$L/props" && /usr/bin/java -Xmx2G -cp "$L/classes:$JAR:$L/libraries/*" LightProps)
python3 -I "$TOOLS/gen_props.py" "$L/props/light_props.tsv"

export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/mcrs-target/light}" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
(cd "$ROOT" && cargo build --release -p mc-light --examples)
EX="$CARGO_TARGET_DIR/release/examples"

# name seed level-type  (worlds from the storage review are reused when present)
for spec in "normal-a 8675309 minecraft:normal" "large 4242 minecraft:large_biomes" "amplified 2024 minecraft:amplified" "lz4 99 minecraft:normal"; do
  set -- $spec
  src="$ROOT/run/review-storage/worlds/$1"
  rm -rf "$V/$1-relit"
  if [ -d "$src" ]; then cp -r "$src" "$V/$1-relit"; else python3 -I "$TOOLS/vanilla.py" gen "$V/$1-relit" "$2" "$3" -10 -10 9 9; fi
  rm -f "$V/$1-relit/session.lock"
  python3 -I "$TOOLS/vanilla.py" relight "$V/$1-relit" 40
done

"$EX/incr_cmds" "$V/normal-a-relit" "$V/cmds-normal-a.txt" 7
cp "$TOOLS/cmds-sky.txt" "$TOOLS/cmds-quirk.txt" "$V/"
for c in normal-a:cmds-normal-a sky:cmds-sky quirk:cmds-quirk; do
  name="${c%%:*}"; cmds="${c#*:}"; dst="$V/normal-a-$name"; [ "$name" = normal-a ] && dst="$V/normal-a-cmds"
  rm -rf "$dst"; cp -r "$V/normal-a-relit" "$dst"; rm -f "$dst/session.lock"
  python3 -I "$TOOLS/vanilla.py" cmds "$dst" "$V/$cmds.txt" 30
done
rm -rf "$V/normal-a-quirk-relit"; cp -r "$V/normal-a-quirk" "$V/normal-a-quirk-relit"; rm -f "$V/normal-a-quirk-relit/session.lock"
python3 -I "$TOOLS/vanilla.py" relight "$V/normal-a-quirk-relit" 40
echo "reference data ready in $L"
