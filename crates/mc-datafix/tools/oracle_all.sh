#!/usr/bin/env bash
# Compare mc-datafix with the official 26.3 DataFixerUpper record by record for every generated
# world: region/entity/POI chunks (oracle-regions) and level.dat, player data, saved data (oracle).
set -u
. "$(dirname "$(readlink -f "$0")")/env.sh"
for v in $VERSIONS; do
  echo "## $v"
  "$DIFFWORLD" oracle-regions "$RUN/worlds/$v/world" "$RUN/oracle-work/$v" 3 2>&1 | grep -v '^ok'
  rm -rf "$RUN/oracle-work/$v"
  "$DIFFWORLD" jobs "$RUN/worlds/$v/world" "$RUN/oracle-work/$v" > /dev/null
  bash "$ROOT/crates/mc-datafix/oracle/oracle.sh" < "$RUN/oracle-work/$v/jobs.txt" | grep -v '^ok' || true
  "$DIFFWORLD" oracle "$RUN/worlds/$v/world" "$RUN/oracle-work/$v" 3
  rm -rf "$RUN/oracle-work/$v"
done
rmdir "$RUN/oracle-work" 2>/dev/null || true
