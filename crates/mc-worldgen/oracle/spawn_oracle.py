#!/usr/bin/env python3
"""World spawn oracle (development only).

For every seed, runs the user's official server.jar on a fresh default world (structures on, no
bonus chest), waits for startup (vanilla `setInitialSpawn` ran), stops it and reads the spawn
position from the saved level.dat (`Data.spawn.pos`). The world is deleted afterwards (disk).
Up to 3 servers run at once on ports 25622-25624. SPAWN_ORACLE_KEEP=1 keeps the worlds
(run/worldgen-finish/spawn/s<seed>/world) for inspection.

usage: spawn_oracle.py <out.txt> <seed>...      -> lines "seed x y z"
"""
import gzip, io, os, pathlib, shutil, struct, subprocess, sys, threading, time

ROOT = pathlib.Path(__file__).resolve().parents[3]
RUN = ROOT / "run/worldgen-finish/spawn"


def nbt_read(buf):
    """Minimal NBT reader: returns the root compound as nested dicts/lists."""
    f = io.BytesIO(buf)

    def rd(n):
        b = f.read(n)
        if len(b) != n:
            raise EOFError
        return b

    def string():
        (n,) = struct.unpack(">H", rd(2))
        return rd(n).decode("utf-8", "replace")

    def payload(t):
        if t == 1: return struct.unpack(">b", rd(1))[0]
        if t == 2: return struct.unpack(">h", rd(2))[0]
        if t == 3: return struct.unpack(">i", rd(4))[0]
        if t == 4: return struct.unpack(">q", rd(8))[0]
        if t == 5: return struct.unpack(">f", rd(4))[0]
        if t == 6: return struct.unpack(">d", rd(8))[0]
        if t == 7:
            (n,) = struct.unpack(">i", rd(4)); return rd(n)
        if t == 8: return string()
        if t == 9:
            et, n = struct.unpack(">bi", rd(5)); return [payload(et) for _ in range(n)]
        if t == 10:
            out = {}
            while True:
                (ct,) = struct.unpack(">b", rd(1))
                if ct == 0:
                    return out
                k = string()
                out[k] = payload(ct)
        if t == 11:
            (n,) = struct.unpack(">i", rd(4)); return list(struct.unpack(">%di" % n, rd(4 * n)))
        if t == 12:
            (n,) = struct.unpack(">i", rd(4)); return list(struct.unpack(">%dq" % n, rd(8 * n)))
        raise ValueError(t)

    (t,) = struct.unpack(">b", rd(1))
    string()
    return payload(t)


def run_seed(seed, port):
    d = RUN / f"s{seed}"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    (d / "eula.txt").write_text("eula=true\n")
    (d / "server.properties").write_text("\n".join([
        f"level-seed={seed}", "level-name=world", "online-mode=false", f"server-port={port}", "server-ip=127.0.0.1",
        "enable-rcon=false", "enable-query=false", "view-distance=2", "simulation-distance=2", "max-players=1",
        "management-server-enabled=false", "sync-chunk-writes=false",
    ]) + "\n")
    p = subprocess.Popen(["/usr/bin/java", "-Xmx2G", "-XX:ActiveProcessorCount=3", "-jar", str(ROOT / "server.jar"), "nogui"],
                         cwd=d, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
    lines = []

    def reader():
        for l in p.stdout:
            lines.append(l)
    threading.Thread(target=reader, daemon=True).start()
    try:
        t0 = time.time()
        while not any("Done (" in l for l in lines):
            if p.poll() is not None or time.time() - t0 > 900:
                raise RuntimeError(f"seed {seed}: server failed: {''.join(lines[-20:])}")
            time.sleep(0.5)
        p.stdin.write("stop\n"); p.stdin.flush()
        p.wait(300)
    finally:
        if p.poll() is None:
            p.kill()
    data = nbt_read(gzip.decompress((d / "world/level.dat").read_bytes()))["Data"]
    pos = data["spawn"]["pos"]
    if not os.environ.get("SPAWN_ORACLE_KEEP"):
        shutil.rmtree(d)
    return pos


def main():
    out, seeds = pathlib.Path(sys.argv[1]), sys.argv[2:]
    results, lock = {}, threading.Lock()
    queue = list(seeds)

    def worker(port):
        while True:
            with lock:
                if not queue:
                    return
                s = queue.pop(0)
            pos = run_seed(s, port)
            with lock:
                results[s] = pos
                print(f"{s} {pos[0]} {pos[1]} {pos[2]}", flush=True)
    ts = [threading.Thread(target=worker, args=(25622 + i,)) for i in range(3)]
    for t in ts: t.start()
    for t in ts: t.join()
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("".join(f"{s} {results[s][0]} {results[s][1]} {results[s][2]}\n" for s in seeds if s in results))


if __name__ == "__main__":
    main()
