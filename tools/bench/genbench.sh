#!/usr/bin/env bash
# Build tools/bench/java/GenBench.java against the user's server.jar (bundled server + libraries
# are extracted into run/bench/genbench, gitignored) and print the classpath to use.
#   tools/bench/genbench.sh [server.jar]      -> prints "<classes>:<server jar>:<libraries...>"
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
JAR="${1:-$ROOT/server.jar}"
RUN="$ROOT/run/bench/genbench"
mkdir -p "$RUN/classes" "$RUN/bundle"
if [ ! -f "$RUN/classpath.txt" ] || [ "$JAR" -nt "$RUN/classpath.txt" ]; then
  (cd "$RUN/bundle" && unzip -q -o "$JAR" 'META-INF/libraries/*' 'META-INF/versions/*' 'META-INF/classpath-joined' 'META-INF/versions.list')
  ver_jar="$RUN/bundle/META-INF/versions/$(awk '{print $3}' "$RUN/bundle/META-INF/versions.list" | head -1)"
  { printf '%s' "$ver_jar"; tr ';' '\n' < "$RUN/bundle/META-INF/classpath-joined" | grep -v '^versions/' | sed "s#^#:$RUN/bundle/META-INF/#" | tr -d '\n'; } > "$RUN/classpath.txt"
fi
CP="$(cat "$RUN/classpath.txt")"
SRC="$ROOT/tools/bench/java/GenBench.java"
if [ ! -f "$RUN/classes/GenBench.class" ] || [ "$SRC" -nt "$RUN/classes/GenBench.class" ]; then
  /usr/bin/javac -encoding UTF-8 -nowarn -cp "$CP" -d "$RUN/classes" "$SRC" >&2
fi
echo "$RUN/classes:$CP"
