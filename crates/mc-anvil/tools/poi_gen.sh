#!/bin/bash
# Generate POI data with the official server: village + hand-placed POI blocks.
R="/home/riyadm/Downloads/Minecraft server Rust/run/storage2"
cd "$R/poiworld"
echo "eula=true" > eula.txt
sed -i '/^server-port=/d;/^spawn-protection=/d' server.properties 2>/dev/null
echo "server-port=25653" >> server.properties; echo "spawn-protection=0" >> server.properties
(
  sleep 28
  echo "forceload add -208 -896 -80 -768"
  echo "forceload add -64 -64 80 80"
  sleep 45
  # hand-placed POIs in the spawn area, several sections / chunks
  echo "fill -20 70 -20 20 70 -20 minecraft:lectern"
  echo "fill -20 71 -18 20 71 -18 minecraft:bell[attachment=floor]"
  echo "fill -20 72 -16 20 72 -16 minecraft:barrel"
  echo "fill -20 73 -14 20 73 -14 minecraft:blast_furnace"
  echo "fill -20 74 -12 20 74 -12 minecraft:smoker"
  echo "fill -20 75 -10 20 75 -10 minecraft:cartography_table"
  echo "fill -20 76 -8 20 76 -8 minecraft:brewing_stand"
  echo "fill -20 77 -6 20 77 -6 minecraft:composter"
  echo "fill -20 78 -4 20 78 -4 minecraft:fletching_table"
  echo "fill -20 79 -2 20 79 -2 minecraft:cauldron"
  echo "fill -20 80 0 20 80 0 minecraft:stonecutter"
  echo "fill -20 81 2 20 81 2 minecraft:loom"
  echo "fill -20 82 4 20 82 4 minecraft:smithing_table"
  echo "fill -20 83 6 20 83 6 minecraft:grindstone"
  echo "fill -20 -40 8 20 -40 8 minecraft:lightning_rod"
  echo "fill -20 100 10 20 100 10 minecraft:beehive"
  echo "fill -20 130 12 20 130 12 minecraft:bee_nest"
  echo "fill -20 160 14 20 160 14 minecraft:lodestone"
  echo "setblock 0 90 20 minecraft:nether_portal"
  echo "setblock 1 90 20 minecraft:nether_portal"
  for c in red blue green; do
    for x in 0 3 6; do
      echo "setblock $x 64 30 minecraft:${c}_bed[facing=north,part=head]"
      echo "setblock $x 64 31 minecraft:${c}_bed[facing=north,part=foot]"
    done
  done
  sleep 5
  echo "save-all flush"
  sleep 15
  echo "stop"
) | timeout 400 java -Xmx2G -jar "/home/riyadm/Downloads/Minecraft server Rust/server.jar" nogui > console2.log 2>&1
echo exit=$?
