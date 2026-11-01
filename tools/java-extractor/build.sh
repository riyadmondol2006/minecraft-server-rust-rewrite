#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
mkdir -p "$ROOT/run/extractor/libraries" "$ROOT/run/extractor/classes"
python3 -I - "$ROOT" <<'PY'
import pathlib,sys,zipfile
r=pathlib.Path(sys.argv[1])
with zipfile.ZipFile(r/'server.jar') as z:
 for n in z.namelist():
  if n.startswith('META-INF/libraries/') and n.endswith('.jar'):
   p=r/'run/extractor/libraries'/pathlib.Path(n).name
   if not p.exists(): p.write_bytes(z.read(n))
PY
/usr/bin/javac -encoding UTF-8 -cp "$ROOT/reference/server-26.3.jar:$ROOT/run/extractor/libraries/*" -d "$ROOT/run/extractor/classes" "$ROOT"/tools/java-extractor/src/*.java
