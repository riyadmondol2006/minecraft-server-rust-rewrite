#!/usr/bin/env bash
# Vanilla 26.3 DataFixerUpper oracle for mc-datafix (development only; needs Java 25, the user's
# server.jar and reference/server-26.3.jar). Builds into run/datafix/oracle (gitignored).
#   oracle.sh < jobs.txt     TAB-separated job lines: REFERENCE fromVersion in.nbt out.nbt [dimension generator]
#   prints "ok<TAB>out" or "err<TAB>out<TAB>message" per job
set -euo pipefail
ROOT="$(cd "$(dirname "$(readlink -f "$0")")/../../.." && pwd -P)"
HERE="$ROOT/crates/mc-datafix/oracle"
RUN="${DATAFIX_RUN:-$ROOT/run/datafix}/oracle"
mkdir -p "$RUN/classes" "$RUN/session" "$RUN/bundle"
if [ ! -f "$RUN/classpath.txt" ]; then
  (cd "$RUN/bundle" && unzip -q -o "$ROOT/server.jar" 'META-INF/libraries/*' 'META-INF/classpath-joined')
  tr ';' '\n' < "$RUN/bundle/META-INF/classpath-joined" | sed "s#^#$RUN/bundle/META-INF/#" | tr '\n' ':' > "$RUN/classpath.txt"
fi
CP="$ROOT/reference/server-26.3.jar:$(cat "$RUN/classpath.txt")"
if [ ! -f "$RUN/classes/DatafixOracle.class" ] || [ "$HERE/DatafixOracle.java" -nt "$RUN/classes/DatafixOracle.class" ]; then
  /usr/bin/javac -encoding UTF-8 -nowarn -cp "$CP" -d "$RUN/classes" "$HERE/DatafixOracle.java"
fi
cd "$RUN/session" && exec /usr/bin/java -Xmx2G -XX:ActiveProcessorCount=4 \
  -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" -cp "$RUN/classes:$CP" DatafixOracle "$@"
