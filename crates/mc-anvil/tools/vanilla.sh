#!/bin/bash
# usage: vanilla.sh <dir> <port> <wait-seconds> [extra server.properties lines...]  (stdin commands appended after wait)
# Runs the official server in <dir> (world in <dir>/world must exist or is created per server.properties).
DIR=$1; PORT=$2; WAIT=$3; shift 3
ROOT="/home/riyadm/Downloads/Minecraft server Rust"
mkdir -p "$DIR"; cd "$DIR"
echo "eula=true" > eula.txt
if [ ! -f server.properties ] || [ -n "$KEEP_PROPS" ]; then :; fi
{
  [ -f server.properties ] && grep -v -E "^(server-port|online-mode|view-distance|simulation-distance|spawn-chunk-radius|enable-rcon|enable-query|management-server-enabled|server-ip)=" server.properties
  echo "server-port=$PORT"; echo "online-mode=false"; echo "view-distance=2"; echo "simulation-distance=2"
  echo "enable-rcon=false"; echo "enable-query=false"; echo "management-server-enabled=false"; echo "server-ip=127.0.0.1"
  for l in "$@"; do echo "$l"; done
} > server.properties.new
mv server.properties.new server.properties
( sleep "$WAIT"; cat "$CMDS" 2>/dev/null; echo "stop" ) | timeout 240 java -Xmx1G -jar "$ROOT/server.jar" nogui > console.log 2>&1
echo "exit=$?"
