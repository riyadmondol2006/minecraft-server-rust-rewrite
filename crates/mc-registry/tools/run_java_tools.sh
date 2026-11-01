#!/usr/bin/env bash
# Regenerates the differential-test oracles in run/storage2 from the user's official jar:
#   netdump/        vanilla registry network NBT (NetDump.java)          -> tests/netcodec.rs
#   netdump-stress/ same for tools/gen_stress_pack.py's data pack        -> tests/netcodec.rs
#   featuredump.txt feature-gated built-in elements (FeatureDump.java)
#   poidump.txt     POI types/block-state table (../../mc-anvil/tools/PoiDump.java) -> mc-anvil/tests/vanilla_poi.rs
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
OUT="$ROOT/run/storage2"
mkdir -p "$OUT/libs" "$OUT/netdump-classes" "$OUT/nd"
python3 -I - "$ROOT" "$OUT/libs" <<'PY'
import pathlib, sys, zipfile
root, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
with zipfile.ZipFile(root / "server.jar") as z:
    for n in z.namelist():
        if n.startswith("META-INF/libraries/") and n.endswith(".jar"):
            p = out / pathlib.Path(n).name
            if not p.exists():
                p.write_bytes(z.read(n))
PY
CP="$ROOT/reference/server-26.3.jar:$OUT/libs/*"
javac -encoding UTF-8 -cp "$CP" -d "$OUT/netdump-classes" \
  "$ROOT/crates/mc-registry/tools/NetDump.java" "$ROOT/crates/mc-registry/tools/FeatureDump.java" "$ROOT/crates/mc-anvil/tools/PoiDump.java"
run() { (cd "$OUT/nd" && java -Xmx1500m -cp "$OUT/netdump-classes:$CP" "$@"); }
rm -rf "$OUT/netdump" "$OUT/netdump-stress" "$OUT/stresspack"
run NetDump "$OUT/netdump" >/dev/null 2>&1
python3 -I "$ROOT/crates/mc-registry/tools/gen_stress_pack.py" "$OUT/stresspack" >/dev/null
run NetDump "$OUT/netdump-stress" "$OUT/stresspack" >/dev/null 2>&1
run FeatureDump 2>&1 | sed -n 's/.*STDOUT\]: //p' | grep -E '^(FLAGS|GATED)' > "$OUT/featuredump.txt"
run PoiDump 2>&1 | sed -n 's/.*STDOUT\]: //p' > "$OUT/poidump.txt"
echo "oracles written to $OUT"
