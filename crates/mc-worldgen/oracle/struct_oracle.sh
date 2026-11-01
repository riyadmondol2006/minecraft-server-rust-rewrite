#!/usr/bin/env bash
# Vanilla 26.3 structure oracle for mc-worldgen structure differential tests (development only;
# needs Java 25, the user's server.jar and reference/server-26.3.jar). Builds into
# run/worldgen-structures (gitignored). Server-backed commands bind ports 25740-25749.
#
#   struct_oracle.sh blocks <out.bin>      rotate/mirror table + block flags for every state
#   struct_oracle.sh starts <dim> <seed> <x0> <z0> <x1> <z1> <out.nbt>   vanilla createStructures dump
#   struct_oracle.sh campaign              every region of struct_campaign.txt -> run/worldgen-structures/starts
#   struct_oracle.sh terrain <dim> <seed> <x0> <z0> <x1> <z1> <outdir>    noise+surface with the Beardifier
#   struct_oracle.sh terrain_campaign      every region of struct_terrain_campaign.txt -> run/worldgen-structures/terrain
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
HERE="$ROOT/crates/mc-worldgen/oracle"
RUN="$ROOT/run/worldgen-structures"
mkdir -p "$RUN/classes" "$RUN/sessions" "$RUN/bundle"
if [ ! -f "$RUN/classpath.txt" ]; then
  (cd "$RUN/bundle" && unzip -q -o "$ROOT/server.jar" 'META-INF/libraries/*' 'META-INF/classpath-joined')
  tr ';' '\n' < "$RUN/bundle/META-INF/classpath-joined" | sed "s#^#$RUN/bundle/META-INF/#" | tr '\n' ':' > "$RUN/classpath.txt"
fi
CP="$ROOT/reference/server-26.3.jar:$(cat "$RUN/classpath.txt")"
if [ ! -f "$RUN/classes/StructOracle.class" ] || [ "$HERE/StructOracle.java" -nt "$RUN/classes/StructOracle.class" ]; then
  /usr/bin/javac -encoding UTF-8 -nowarn -cp "$CP" -d "$RUN/classes" "$HERE/StructOracle.java"
fi
if [ "${1:-}" = "terrain_campaign" ]; then
  mkdir -p "$RUN/terrain"
  grep -v '^#' "$HERE/struct_terrain_campaign.txt" | while read -r dim seed x0 z0 x1 z1 name; do
    [ -z "$dim" ] && continue
    out="$RUN/terrain/$name"
    [ -f "$out/.done" ] && continue
    rm -rf "$out"; mkdir -p "$out"
    "$0" terrain "$dim" "$seed" "$x0" "$z0" "$x1" "$z1" "$out" > "$out.log" 2>&1 && touch "$out/.done" || echo "FAILED $name"
  done
  exit 0
fi
if [ "${1:-}" = "campaign" ]; then
  mkdir -p "$RUN/starts"
  grep -v '^#' "$HERE/struct_campaign.txt" | while read -r dim seed x0 z0 x1 z1 name; do
    [ -z "$dim" ] && continue
    out="$RUN/starts/$name.nbt"
    [ -f "$out" ] && continue
    "$0" starts "$dim" "$seed" "$x0" "$z0" "$x1" "$z1" "$out.tmp" > "$RUN/starts/$name.log" 2>&1 && mv "$out.tmp" "$out" || echo "FAILED $name"
  done
  exit 0
fi
cd "$RUN/sessions"
exec /usr/bin/java -Xmx4G -XX:ActiveProcessorCount=4 -Dmcrs.root="$ROOT" \
  -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" -cp "$RUN/classes:$CP" StructOracle "$@"
