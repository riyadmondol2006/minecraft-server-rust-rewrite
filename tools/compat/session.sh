#!/usr/bin/env bash
# One scripted real-client session: launch the client on the private display, drive it, kill it.
# Usage: tools/compat/session.sh :DISPLAY LABEL HOST:PORT SERVER_LOG GAME_DIR [--fabric PROFILE] [--steps a,b]
set -uo pipefail
disp="$1" label="$2" server="$3" slog="$4" gdir="$5"; shift 5
here="$(cd "$(dirname "$0")" && pwd)"
compat="$(cd "$here/../../run/compat" && pwd)"
extra=() steps=()
while [ $# -gt 0 ]; do
  case "$1" in
    --fabric) extra+=(--fabric "$2"); shift 2;;
    --steps) steps=(--steps "$2"); shift 2;;
    --server-links) steps+=(--server-links); shift;;
    --name) extra+=(--name "$2"); shift 2;;
    *) echo "unknown arg $1"; exit 2;;
  esac
done
mkdir -p "$gdir"
rm -rf "$gdir/logs"
"$here/run_client.sh" "$disp" --mc "$compat/mc" --game-dir "$gdir" --name Compat --server "$server" \
  "${extra[@]}" > "$gdir/client.out" 2>&1 < /dev/null &
cpid=$!
# wait for the client log to show the connection
for _ in $(seq 1 240); do
  grep -q "Connecting to" "$gdir/logs/latest.log" 2>/dev/null && break
  sleep 1
done
python3 -I "$here/drive_session.py" --display "$disp" --label "$label" \
  --client-log "$gdir/logs/latest.log" --server-log "$slog" --shots "$compat/shots" "${steps[@]}"
sleep 2
pkill -TERM -P "$cpid" 2>/dev/null; kill "$cpid" 2>/dev/null
for p in $(pgrep -f "[g]ameDir $gdir"); do kill "$p" 2>/dev/null; done
sleep 3
for p in $(pgrep -f "[g]ameDir $gdir"); do kill -9 "$p" 2>/dev/null; done
cp "$gdir/logs/latest.log" "$compat/shots/$label-client.log" 2>/dev/null
echo "session $label done"
