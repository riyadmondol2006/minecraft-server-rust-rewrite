#!/usr/bin/env python3
"""Vanilla `/locate structure` answers for struct_locate_queries.txt (development only).
Runs server.jar on a copy of run/worldgen-structures/place/s<seed>/world (port 25742) and writes
run/worldgen-structures/locate_<seed>.txt lines: dim x z structure -> lx lz | none."""
import pathlib, re, shutil, subprocess, sys, threading, time
ROOT = pathlib.Path(__file__).resolve().parents[3]
HERE = pathlib.Path(__file__).resolve().parent
seed = sys.argv[1]
src = ROOT / f"run/worldgen-structures/place/s{seed}"
run = ROOT / f"run/worldgen-structures/locate_s{seed}"
if run.exists():
    shutil.rmtree(run)
shutil.copytree(src, run, ignore=shutil.ignore_patterns("oracle.log", "logs"))
props = (run / "server.properties").read_text().replace("server-port=25740", "server-port=25742")
(run / "server.properties").write_text(props)
queries = [l.split() for l in (HERE / "struct_locate_queries.txt").read_text().splitlines() if l.strip() and not l.startswith("#")]
p = subprocess.Popen(["/usr/bin/java", "-Xmx3G", "-XX:ActiveProcessorCount=4", "-jar", str(ROOT / "server.jar"), "nogui"],
                     cwd=run, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
lines = []
threading.Thread(target=lambda: [lines.append(l) for l in p.stdout], daemon=True).start()
def wait(pred, timeout):
    t0 = time.time()
    while time.time() - t0 < timeout:
        for i, l in enumerate(lines):
            if pred(l):
                return lines.pop(i)
        if p.poll() is not None:
            raise SystemExit("server exited")
        time.sleep(0.2)
    raise SystemExit("timeout")
out = []
try:
    wait(lambda l: "Done (" in l, 600)
    lines.clear()
    for dim, x, z, s in queries:
        p.stdin.write(f"execute in {dim} positioned {x} 64 {z} run locate structure {s}\n"); p.stdin.flush()
        l = wait(lambda l: "nearest" in l or "Could not find" in l or "Unknown" in l or "Incorrect" in l, 900)
        m = re.search(r"is at \[(-?\d+), [^,]+, (-?\d+)\]", l)
        out.append(f"{dim} {x} {z} {s} -> " + (f"{m.group(1)} {m.group(2)}" if m else "none"))
        print(out[-1], flush=True)
    p.stdin.write("stop\n"); p.stdin.flush()
    p.wait(300)
finally:
    if p.poll() is None:
        p.kill()
(ROOT / f"run/worldgen-structures/locate_{seed}.txt").write_text("\n".join(out) + "\n")
