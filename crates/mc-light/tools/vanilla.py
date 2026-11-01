#!/usr/bin/env python3
"""Drive the official 26.3 server for mc-light's differential tests.

usage:
  vanilla.py relight <world-dir> [settle-seconds]
      Run `--forceUpgrade --eraseCache --recreateRegionFiles` (vanilla strips every chunk's
      light and isLightOn),
      start, let the forceloaded area relight from its final blocks, save-all flush, stop.
  vanilla.py cmds <world-dir> <commands-file> [settle-seconds]
      Start, wait for lighting to settle, run each console command of the file (lines starting
      with '#' are ignored, 'sleep N' pauses), save-all flush, stop.
  vanilla.py serve <world-dir> <seconds> [commands separated by ';']
      Start, run the commands, print READY, keep running, then save-all flush, stop.
  vanilla.py gen <world-dir> <seed> <level-type> <cx0> <cz0> <cx1> <cz1>
      Create a world and forceload the chunk rectangle (overworld), save, stop.

One server directory (run/light/server, libraries extracted once); worlds anywhere (the
universe is the world's parent). Port 25760 (mc-light's range is 25760-25769). The JVM is
always stopped (and killed after a timeout).
"""
import pathlib, queue, re, subprocess, sys, threading, time

ROOT = pathlib.Path(__file__).resolve().parents[3]
SERVER = ROOT / "run/light/server"
PORT = 25760


def write_props(seed="", level_type="minecraft:normal"):
    SERVER.mkdir(parents=True, exist_ok=True)
    props = {
        "server-port": PORT, "server-ip": "127.0.0.1", "online-mode": "false",
        "level-seed": seed, "level-type": level_type, "sync-chunk-writes": "true",
        "spawn-protection": 0, "view-distance": 6, "simulation-distance": 6,
        "enable-rcon": "false", "enable-query": "false", "management-server-enabled": "false",
        "max-players": 2, "motd": "mc-light", "enable-status": "true", "white-list": "false",
        "enforce-secure-profile": "false", "pause-when-empty-seconds": 0,
    }
    with open(SERVER / "server.properties", "w") as f:
        for k, v in props.items():
            f.write(f"{k}={v}\n")
    (SERVER / "eula.txt").write_text("eula=true\n")


class Server:
    def __init__(self, world: pathlib.Path, extra, log):
        self.log = open(log, "w")
        self.q = queue.Queue()
        cmd = ["/usr/bin/java", "-Xms256M", "-Xmx1536M", "-XX:ActiveProcessorCount=4", "-jar",
               str(ROOT / "server.jar"), "nogui", "--universe", str(world.parent),
               "--world", world.name] + extra
        self.p = subprocess.Popen(cmd, cwd=SERVER, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, text=True)
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.p.stdout:
            self.log.write(line)
            self.log.flush()
            self.q.put(line)
        self.q.put(None)

    def wait_for(self, pattern, timeout):
        end = time.time() + timeout
        rx = re.compile(pattern)
        while time.time() < end:
            try:
                line = self.q.get(timeout=1)
            except queue.Empty:
                continue
            if line is None:
                raise RuntimeError("server exited")
            if rx.search(line):
                return line
        raise TimeoutError(pattern)

    def send(self, cmd):
        self.p.stdin.write(cmd + "\n")
        self.p.stdin.flush()

    def stop(self):
        try:
            self.send("save-all flush")
            self.wait_for(r"Saved the game", 300)
            self.send("stop")
            self.p.wait(timeout=300)
        finally:
            if self.p.poll() is None:
                self.p.kill()
                self.p.wait()
            self.log.close()


def main():
    mode = sys.argv[1]
    world = pathlib.Path(sys.argv[2]).resolve()
    log = world.parent / f"{world.name}.{mode}.log"
    if mode == "gen":
        seed, level_type = sys.argv[3], sys.argv[4]
        cx0, cz0, cx1, cz1 = map(int, sys.argv[5:9])
        write_props(seed, level_type)
        s = Server(world, [], log)
        try:
            s.wait_for(r"Done \(", 600)
            for x in range(cx0, cx1 + 1, 16):
                for z in range(cz0, cz1 + 1, 16):
                    ex, ez = min(x + 15, cx1), min(z + 15, cz1)
                    s.send(f"forceload add {x*16} {z*16} {ex*16+15} {ez*16+15}")
                    s.wait_for(r"force loaded|already", 600)
            time.sleep(30)
        finally:
            s.stop()
        return
    if mode == "serve":
        write_props()
        s = Server(world, [], log)
        try:
            s.wait_for(r"Done \(", 1200)
            for c in (sys.argv[4].split(";") if len(sys.argv) > 4 else []):
                if c.strip():
                    s.send(c.strip())
            time.sleep(2)
            print("READY", flush=True)
            time.sleep(float(sys.argv[3]))
        finally:
            s.stop()
        return
    write_props()
    settle = 30
    extra = []
    commands = []
    if mode == "relight":
        # --recreateRegionFiles: without it vanilla's RegionStorageUpgrader stops processing a
        # region file after its first chunk that needs no change (`converted && ...`), so worlds
        # that were already erased once keep their old light.
        extra = ["--forceUpgrade", "--eraseCache", "--recreateRegionFiles"]
        if len(sys.argv) > 3:
            settle = int(sys.argv[3])
    elif mode == "cmds":
        commands = [l.strip() for l in open(sys.argv[3]) if l.strip() and not l.startswith("#")]
        if len(sys.argv) > 4:
            settle = int(sys.argv[4])
    else:
        raise SystemExit(__doc__)
    s = Server(world, extra, log)
    try:
        s.wait_for(r"Done \(", 1200)
        time.sleep(settle)
        for c in commands:
            if c.startswith("sleep "):
                time.sleep(float(c.split()[1]))
                continue
            s.send(c)
            time.sleep(0.05)
        time.sleep(5)
    finally:
        s.stop()


if __name__ == "__main__":
    main()
