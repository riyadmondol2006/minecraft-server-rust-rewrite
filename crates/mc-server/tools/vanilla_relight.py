#!/usr/bin/env python3
"""Relight a world with the official 26.3 server (agent D's light differential).

usage: vanilla_relight.py <world-dir> <cx0> <cz0> <cx1> <cz1>

Runs `--forceUpgrade --eraseCache --recreateRegionFiles` (vanilla strips every chunk's light),
freezes ticking (`/tick freeze`: no block, fluid or random ticks), forceloads the chunk
rectangle so vanilla relights it from its blocks, then `save-all flush` and stop. Server
directory: run/gameplay-d/vserver (libraries extracted once); port 25865. The JVM is always
stopped (killed after a timeout).
"""
import pathlib, queue, re, subprocess, sys, threading, time

ROOT = pathlib.Path(__file__).resolve().parents[3]
SERVER = ROOT / "run/gameplay-d/vserver"
PORT = 25865


def main():
    world = pathlib.Path(sys.argv[1]).resolve()
    cx0, cz0, cx1, cz1 = map(int, sys.argv[2:6])
    SERVER.mkdir(parents=True, exist_ok=True)
    (SERVER / "eula.txt").write_text("eula=true\n")
    props = {
        "server-port": PORT, "server-ip": "127.0.0.1", "online-mode": "false", "level-seed": "12345",
        "sync-chunk-writes": "true", "view-distance": 4, "simulation-distance": 4,
        "management-server-enabled": "false", "enable-rcon": "false", "pause-when-empty-seconds": 0,
    }
    (SERVER / "server.properties").write_text("".join(f"{k}={v}\n" for k, v in props.items()))
    log = open(world.parent / "vanilla_relight.log", "w")
    q = queue.Queue()
    cmd = ["/usr/bin/java", "-Xms256M", "-Xmx2G", "-XX:ActiveProcessorCount=4", "-jar", str(ROOT / "server.jar"), "nogui",
           "--universe", str(world.parent), "--world", world.name, "--forceUpgrade", "--eraseCache", "--recreateRegionFiles"]
    p = subprocess.Popen(cmd, cwd=SERVER, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def reader():
        for line in p.stdout:
            log.write(line)
            log.flush()
            q.put(line)
        q.put(None)

    threading.Thread(target=reader, daemon=True).start()

    def wait_for(pattern, timeout):
        end, rx = time.time() + timeout, re.compile(pattern)
        while time.time() < end:
            try:
                line = q.get(timeout=1)
            except queue.Empty:
                continue
            if line is None:
                raise RuntimeError("server exited")
            if rx.search(line):
                return line
        raise TimeoutError(pattern)

    def send(c):
        p.stdin.write(c + "\n")
        p.stdin.flush()

    try:
        wait_for(r"Done \(", 1800)
        send("tick freeze")
        for x in range(cx0, cx1 + 1, 15):
            for z in range(cz0, cz1 + 1, 15):
                ex, ez = min(x + 14, cx1), min(z + 14, cz1)
                send(f"forceload add {x*16} {z*16} {ex*16+15} {ez*16+15}")
                wait_for(r"force loaded|already", 600)
        time.sleep(40)
        send("save-all flush")
        wait_for(r"Saved the game", 600)
        send("stop")
        p.wait(timeout=300)
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
        log.close()


if __name__ == "__main__":
    main()
