#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
"$ROOT/tools/java-extractor/build.sh"
# Isolate logs, properties, and world files from other agents and normal server runs.
WORK="$(mktemp -d "$ROOT/run/extractor/session.XXXXXXXX")"
cd "$WORK"
exec /usr/bin/java -Xmx2G -XX:ActiveProcessorCount=4 -Dlog4j.configurationFile="$ROOT/tools/java-extractor/log4j2.xml" -Dmcrs.root="$ROOT" -cp "$ROOT/run/extractor/classes:$ROOT/reference/server-26.3.jar:$ROOT/run/extractor/libraries/*" Extractor "$@"
