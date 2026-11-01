#!/usr/bin/env bash
# Vanilla 26.3 worldgen oracle for mc-worldgen differential tests (development only; needs Java 25,
# the user's server.jar and reference/server-26.3.jar). Builds into run/worldgen (gitignored).
#
#   oracle.sh vectors                                  RNG/noise test vectors (stdout)
#   oracle.sh paramlist                                biome parameter-list presets (stdout)
#   oracle.sh density <dim> <seed> <out.bin>           uncached point/volume samples of router fns
#   oracle.sh chunks <dim> <seed> <x0> <z0> <x1> <z1> <outdir> [biomes|noise|surface]
#   oracle.sh campaign                                 all regions of campaign.txt -> run/worldgen/dumps/campaign
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
HERE="$ROOT/crates/mc-worldgen/oracle"
RUN="$ROOT/run/worldgen"
mkdir -p "$RUN/classes" "$RUN/sessions" "$RUN/bundle" "$RUN/dumps/campaign"
if [ ! -f "$RUN/classpath.txt" ]; then
  (cd "$RUN/bundle" && unzip -q -o "$ROOT/server.jar" 'META-INF/libraries/*' 'META-INF/classpath-joined')
  tr ';' '\n' < "$RUN/bundle/META-INF/classpath-joined" | sed "s#^#$RUN/bundle/META-INF/#" | tr '\n' ':' > "$RUN/classpath.txt"
fi
CP="$ROOT/reference/server-26.3.jar:$(cat "$RUN/classpath.txt")"
if [ ! -f "$RUN/classes/WgOracle.class" ] || [ "$HERE/WgOracle.java" -nt "$RUN/classes/WgOracle.class" ]; then
  /usr/bin/javac -encoding UTF-8 -nowarn -cp "$CP" -d "$RUN/classes" "$HERE/WgOracle.java"
fi
run() {
  (cd "$RUN/sessions" && /usr/bin/java -Xmx3G -XX:ActiveProcessorCount=4 \
    -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" -cp "$RUN/classes:$CP" WgOracle "$@")
}
if [ "${1:-}" = "campaign" ]; then
  grep -v '^#' "$HERE/campaign.txt" | while read -r dim seed x0 z0 x1 z1 name; do
    [ -z "$dim" ] && continue
    out="$RUN/dumps/campaign/$name"
    [ -f "$out/.done" ] && continue
    rm -rf "$out"; mkdir -p "$out"
    if run chunks "$dim" "$seed" "$x0" "$z0" "$x1" "$z1" "$out" surface > "$out.log" 2>&1; then touch "$out/.done"; else echo "FAILED $name (see $out.log)"; fi
  done
  exit 0
fi
run "$@"
