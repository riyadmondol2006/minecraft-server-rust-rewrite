#!/usr/bin/env bash
# Download the official older server jars (sha1-verified) into $RUN/jars.
set -euo pipefail
. "$(dirname "$(readlink -f "$0")")/env.sh"
mkdir -p "$RUN/jars"
python3 -I "$TOOLS/fetch_jars.py" "$RUN/jars" $VERSIONS
