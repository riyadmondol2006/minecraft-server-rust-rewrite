#!/usr/bin/env python3
"""Vanilla structure placement oracle (development only).

Runs the user's official server.jar on a fresh world whose data pack strips every biome's features
and carvers, so the `features` step only places structures; ticking is frozen (`tick freeze`), so
chunks are the FEATURES result plus vanilla's FULL-status post-processing. Forceloads the chunk
ranges of struct_place_campaign.txt for one seed, saves and stops. Ports 25740-25749.

usage: struct_place.py <seed> <name>     -> run/worldgen-structures/place/<name>/world
"""
import json, os, pathlib, shutil, subprocess, sys, threading, time

ROOT = pathlib.Path(__file__).resolve().parents[3]
HERE = pathlib.Path(__file__).resolve().parent
seed, name = sys.argv[1], sys.argv[2]
run = ROOT / "run/worldgen-structures/place" / name
targets = []
for line in (HERE / "struct_place_campaign.txt").read_text().splitlines():
    f = line.split()
    if not f or f[0].startswith("#") or f[0] != name:
        continue
    targets.append((f[1], int(f[2]), int(f[3]), int(f[4]), int(f[5]), f[6]))
assert targets, f"no targets for {name}"
if run.exists():
    shutil.rmtree(run)
pack = run / "world/datapacks/strip"
biomes = ROOT / "reference/generated/data/minecraft/worldgen/biome"
for b in sorted(biomes.glob("*.json")):
    d = json.loads(b.read_text())
    d["features"] = []
    d["carvers"] = []
    out = pack / "data/minecraft/worldgen/biome" / b.name
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(d))
(pack / "pack.mcmeta").write_text(json.dumps({"pack": {"description": "mcrs: structures only", "min_format": 121, "max_format": 121}}))
(run / "eula.txt").write_text("eula=true\n")
(run / "server.properties").write_text("\n".join([
    f"level-seed={seed}", "level-name=world", "generate-structures=true", "online-mode=false",
    "server-port=25740", "enable-rcon=false", "enable-query=false", "spawn-protection=0",
    "view-distance=2", "simulation-distance=2", "sync-chunk-writes=true", "max-players=1",
    "initial-enabled-packs=vanilla,file/strip", "enable-jmx-monitoring=false", "management-server-enabled=false",
]) + "\n")
p = subprocess.Popen(["/usr/bin/java", "-Xmx3G", "-XX:ActiveProcessorCount=4", "-jar", str(ROOT / "server.jar"), "nogui"],
                     cwd=run, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
log = open(run / "oracle.log", "w")
lines = []
def reader():
    for l in p.stdout:
        log.write(l); log.flush()
        lines.append(l)
threading.Thread(target=reader, daemon=True).start()
def wait_for(text, timeout):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if any(text in l for l in lines):
            return True
        if p.poll() is not None:
            raise SystemExit(f"server exited: see {run}/oracle.log")
        time.sleep(0.5)
    raise SystemExit(f"timeout waiting for {text!r}")
def cmd(c):
    p.stdin.write(c + "\n"); p.stdin.flush()
try:
    wait_for("Done (", 600)
    cmd("tick freeze")
    total = 0
    for dim, x0, z0, x1, z1, label in targets:
        for cz in range(z0, z1 + 1, 16):
            for cx in range(x0, x1 + 1, 16):
                ex, ez = min(cx + 15, x1), min(cz + 15, z1)
                cmd(f"execute in {dim} run forceload add {cx * 16} {cz * 16} {ex * 16 + 15} {ez * 16 + 15}")
                total += (ex - cx + 1) * (ez - cz + 1)
    print(f"{name}: forceloading {total} chunks", flush=True)
    # forced chunks load asynchronously; wait until the chunk system is idle for a while
    last, quiet = len(lines), 0
    for _ in range(600):
        time.sleep(2)
        cmd("forceload query")
        quiet = quiet + 1 if len(lines) == last + 1 else 0
        last = len(lines)
        if quiet >= 5:
            break
    time.sleep(20)
    cmd("save-all flush")
    wait_for("Saved the game", 600)
    cmd("stop")
    p.wait(300)
finally:
    if p.poll() is None:
        p.kill()
print(f"{name}: done -> {run}/world")
