#!/usr/bin/env python3
"""Flat world oracle (development only).

For every vanilla flat preset, runs the official server.jar on a fresh `minecraft:flat` world
whose generator-settings are the preset's layers and biome with features, lakes and structures
off (mcrs implements flat terrain only), forceloads chunks -4..3 x -4..3, saves, stops, and
keeps the overworld region files as run/worldgen-finish/flat/<preset>/r.X.Z.mca (FULL chunks).
Up to 3 servers at once on ports 25622-25624.

usage: flat_oracle.py [preset...]
"""
import json, pathlib, shutil, subprocess, sys, threading, time

ROOT = pathlib.Path(__file__).resolve().parents[3]
RUN = ROOT / "run/worldgen-finish/flat"
PRESETS = ROOT / "reference/generated/data/minecraft/worldgen/flat_level_generator_preset"


def run(preset, port):
    settings = json.loads((PRESETS / f"{preset}.json").read_text())["settings"]
    gs = {"layers": settings["layers"], "biome": settings.get("biome", "minecraft:plains"), "features": False, "lakes": False,
          "structure_overrides": []}
    d = RUN / f"w_{preset}"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    (d / "eula.txt").write_text("eula=true\n")
    (d / "server.properties").write_text("\n".join([
        "level-name=world", "level-seed=12345", "level-type=minecraft\\:flat", "generator-settings=" + json.dumps(gs).replace(":", "\\:"),
        "generate-structures=false", "online-mode=false", f"server-port={port}", "server-ip=127.0.0.1", "view-distance=2",
        "simulation-distance=2", "management-server-enabled=false", "max-players=1",
    ]) + "\n")
    p = subprocess.Popen(["/usr/bin/java", "-Xmx1500M", "-XX:ActiveProcessorCount=3", "-jar", str(ROOT / "server.jar"), "nogui"],
                         cwd=d, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
    lines = []
    threading.Thread(target=lambda: [lines.append(l) for l in p.stdout], daemon=True).start()
    try:
        t0 = time.time()
        while not any("Done (" in l for l in lines):
            if p.poll() is not None or time.time() - t0 > 600:
                raise RuntimeError(f"{preset}: server failed: {''.join(lines[-20:])}")
            time.sleep(0.5)
        p.stdin.write("forceload add -64 -64 63 63\n"); p.stdin.flush()
        time.sleep(8)
        p.stdin.write("save-all flush\n"); p.stdin.flush()
        while not any("Saved the game" in l for l in lines):
            time.sleep(0.5)
        p.stdin.write("stop\n"); p.stdin.flush()
        p.wait(300)
    finally:
        if p.poll() is None:
            p.kill()
    out = RUN / preset
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    for f in (d / "world/dimensions/minecraft/overworld/region").glob("r.*.mca"):
        shutil.copy(f, out / f.name)
    shutil.rmtree(d)
    print(f"{preset}: {sorted(f.name for f in out.iterdir())}", flush=True)


def main():
    presets = sys.argv[1:] or sorted(p.stem for p in PRESETS.glob("*.json"))
    RUN.mkdir(parents=True, exist_ok=True)
    queue, lock = list(presets), threading.Lock()

    def worker(port):
        while True:
            with lock:
                if not queue:
                    return
                pr = queue.pop(0)
            run(pr, port)
    ts = [threading.Thread(target=worker, args=(25622 + i,)) for i in range(3)]
    for t in ts: t.start()
    for t in ts: t.join()


if __name__ == "__main__":
    main()
