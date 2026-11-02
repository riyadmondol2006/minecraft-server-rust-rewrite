#!/usr/bin/env bash
# Dev-only: run the agent-C differential oracle against the official server jar.
# Usage: crates/mc-server/tools/oracle-c/run.sh <dump-ids|loot|craft|commands|tree|menus|decode-recipes|decode-advancements> [args...]
# Port: MCRS_ORACLE_PORT (default 25840, agent C range 25840-25859). Work dir: run/gameplay-c/session.*
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
LIB="$ROOT/run/extractor/libraries"
if [ ! -d "$LIB" ]; then "$ROOT/tools/java-extractor/build.sh"; fi
OUT="$ROOT/run/gameplay-c/classes"
mkdir -p "$OUT"
/usr/bin/javac -nowarn -encoding UTF-8 -cp "$ROOT/reference/server-26.3.jar:$LIB/*" -d "$OUT" "$ROOT/crates/mc-server/tools/oracle-c/GameplayOracle.java"
WORK="$(mktemp -d "$ROOT/run/gameplay-c/session.XXXXXXXX")"
abs() { case "$1" in /*) echo "$1";; *) echo "$PWD/$1";; esac; }
ARGS=("$1"); shift
for a in "$@"; do ARGS+=("$(abs "$a")"); done
cd "$WORK"
/usr/bin/java -Dmcrs.oraclePort="${MCRS_ORACLE_PORT:-25840}" -Xmx2G -XX:ActiveProcessorCount=3 \
  -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" \
  -cp "$OUT:$ROOT/reference/server-26.3.jar:$LIB/*" GameplayOracle "${ARGS[@]}" > "$WORK/oracle.log" 2>&1 || { tail -40 "$WORK/oracle.log"; exit 1; }
cd "$ROOT" && rm -rf "$WORK"
