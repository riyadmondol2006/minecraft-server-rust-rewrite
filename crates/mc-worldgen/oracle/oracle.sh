#!/usr/bin/env bash
# Vanilla 26.3 worldgen oracle for mc-worldgen differential tests (development only; needs Java 25,
# the user's server.jar and reference/server-26.3.jar). Builds into run/worldgen (gitignored).
#
#   oracle.sh vectors                                  RNG/noise test vectors (stdout)
#   oracle.sh paramlist                                biome parameter-list presets (stdout)
#   oracle.sh density <dim> <seed> <out.bin>           uncached point/volume samples of router fns
#   oracle.sh chunks <dim> <seed> <x0> <z0> <x1> <z1> <outdir> [biomes|noise|surface|carvers]
#   oracle.sh pipeline <seed> <outdir> <spec> [structures]  real server: terrain + features dumps (WgPipeline.java)
#   oracle.sh campaign [surface|carvers]               all regions of campaign.txt -> $RUN/dumps/campaign[_carvers]
#   (RUN = $WG_RUN, default run/worldgen)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
HERE="$ROOT/crates/mc-worldgen/oracle"
RUN="${WG_RUN:-$ROOT/run/worldgen}"
mkdir -p "$RUN/classes" "$RUN/sessions" "$RUN/bundle" "$RUN/dumps/campaign"
if [ ! -f "$RUN/classpath.txt" ]; then
  (cd "$RUN/bundle" && unzip -q -o "$ROOT/server.jar" 'META-INF/libraries/*' 'META-INF/classpath-joined')
  tr ';' '\n' < "$RUN/bundle/META-INF/classpath-joined" | sed "s#^#$RUN/bundle/META-INF/#" | tr '\n' ':' > "$RUN/classpath.txt"
fi
CP="$ROOT/reference/server-26.3.jar:$(cat "$RUN/classpath.txt")"
if [ ! -f "$RUN/classes/WgOracle.class" ] || [ "$HERE/WgOracle.java" -nt "$RUN/classes/WgOracle.class" ] \
   || [ ! -f "$RUN/classes/WgPipeline.class" ] || [ "$HERE/WgPipeline.java" -nt "$RUN/classes/WgPipeline.class" ]; then
  /usr/bin/javac -encoding UTF-8 -nowarn -cp "$CP" -d "$RUN/classes" "$HERE/WgOracle.java" "$HERE/WgPipeline.java"
fi
run() {
  (cd "$RUN/sessions" && /usr/bin/java -Xmx3G -XX:ActiveProcessorCount=4 \
    -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" -cp "$RUN/classes:$CP" WgOracle "$@")
}
if [ "${1:-}" = "campaign" ]; then
  # campaign [surface|carvers]: surface -> dumps/campaign, carvers -> dumps/campaign_carvers
  mode="${2:-surface}"
  base="$RUN/dumps/campaign"; [ "$mode" = "surface" ] || base="$RUN/dumps/campaign_$mode"
  mkdir -p "$base"
  grep -v '^#' "$HERE/campaign.txt" | while read -r dim seed x0 z0 x1 z1 name; do
    [ -z "$dim" ] && continue
    out="$base/$name"
    [ -f "$out/.done" ] && continue
    rm -rf "$out"; mkdir -p "$out"
    if run chunks "$dim" "$seed" "$x0" "$z0" "$x1" "$z1" "$out" "$mode" > "$out.log" 2>&1; then touch "$out/.done"; else echo "FAILED $name (see $out.log)"; fi
  done
  exit 0
fi
if [ "${1:-}" = "pipeline" ]; then
  # pipeline <seed> <outdir> <spec-file> [structures]: real DedicatedServer chunk pipeline (terrain +
  # features in fixed z-then-x decoration order). Port: $WG_PORT (default 25622).
  shift
  (cd "$RUN/sessions" && exec /usr/bin/java -Xmx4G -XX:ActiveProcessorCount=4 \
    -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" -cp "$RUN/classes:$CP" WgPipeline "$1" "${WG_PORT:-25622}" "$2" "$3" ${4:-})
  exit $?
fi
run "$@"
