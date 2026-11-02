#!/usr/bin/env python3
"""Drive a real Minecraft client (running on a private Xvfb display) through a scripted play
session with xdotool, taking a screenshot after every step and recording which server log lines
and client log lines appeared.

Usage: python3 -I tools/compat/drive_session.py --display :87 --label vanilla-mcrs
         --client-log GAME/logs/latest.log --server-log SERVER/server.out --shots DIR
         [--steps join,chat,...] [--player Compat]

Every step prints `STEP <name>: <observations>`; the summary is JSON at the end. A step never
claims success by itself: the observations (server log lines, client log errors, screenshot
path) are the evidence, judged by a human/agent afterwards and in docs/client-compatibility.md.
"""
import argparse, ctypes, json, os, re, subprocess, time

ERR_PAT = re.compile(
    r"(Failed to decode|Network Protocol Error|Packet .* was larger|Disconnected|disconnect|"
    r"Unknown (custom )?packet|Exception|ERROR|Missing (registry|tag)|Unknown registry|"
    r"Received .* for unknown|Couldn't|Failed to)", re.I)
# Noise that appears on every offline-mode launch regardless of the server.
CLIENT_NOISE = re.compile(r"(user properties|Realms|SignedJWT|player/attributes|profile key|"
                          r"telemetry|MinecraftClientHttpException|authlib|\tat |\.\.\. \d+ more|"
                          r"Caused by: MinecraftClientHttp|Failed to fetch|abuse report|"
                          r"Failed to load properties|Narrator)", re.I)


class _CursorImage(ctypes.Structure):
    _fields_ = [("x", ctypes.c_short), ("y", ctypes.c_short), ("width", ctypes.c_ushort),
                ("height", ctypes.c_ushort), ("xhot", ctypes.c_ushort), ("yhot", ctypes.c_ushort),
                ("cursor_serial", ctypes.c_ulong), ("pixels", ctypes.POINTER(ctypes.c_ulong)),
                ("atom", ctypes.c_ulong), ("name", ctypes.c_char_p)]


def cursor_hidden(display):
    x11 = ctypes.CDLL("libX11.so.6")
    xf = ctypes.CDLL("libXfixes.so.3")
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
    x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
    xf.XFixesGetCursorImage.restype = ctypes.POINTER(_CursorImage)
    xf.XFixesGetCursorImage.argtypes = [ctypes.c_void_p]
    d = x11.XOpenDisplay(display.encode())
    if not d:
        return False
    try:
        img = xf.XFixesGetCursorImage(d)
        if not img:
            return False
        c = img.contents
        n = c.width * c.height
        return not any((c.pixels[i] >> 24) & 0xFF for i in range(n))
    finally:
        x11.XCloseDisplay(d)


class Driver:
    def __init__(self, a):
        self.a = a
        self.env = dict(os.environ, DISPLAY=a.display)
        self.env.pop("WAYLAND_DISPLAY", None)
        self.win = None
        self.results = []
        self.slog_pos = os.path.getsize(a.server_log) if os.path.exists(a.server_log) else 0
        self.clog_pos = 0

    def x(self, *args):
        return subprocess.run(["xdotool", *map(str, args)], env=self.env, capture_output=True, text=True).stdout

    def find_window(self, timeout=180):
        end = time.time() + timeout
        while time.time() < end:
            # `search --name` misses UTF-8 (WM_NAME of type UTF8_STRING) titles: search the class
            for wid in self.x("search", "--onlyvisible", "--class", "minecraft").split():
                if self.x("getwindowname", wid).startswith("Minecraft"):
                    self.win = wid
                    return True
            time.sleep(1)
        return False

    def focus(self):
        self.x("windowfocus", "--sync", self.win)

    def key(self, *keys, delay=0.25):
        for k in keys:
            self.x("key", k)
            time.sleep(delay)

    def hold(self, keys, secs):
        for k in keys:
            self.x("keydown", k)
        time.sleep(secs)
        for k in reversed(keys):
            self.x("keyup", k)

    def type(self, text):
        self.x("type", "--delay", "35", text)

    def look(self, dx, dy):
        # centre the pointer first so the relative motion is never clamped at the screen edge
        self.x("mousemove", "--window", self.win, 427, 240)
        time.sleep(0.1)
        self.x("mousemove_relative", "--", dx, dy)
        time.sleep(0.4)

    def click(self, button, hold=0.0):
        if hold:
            self.x("mousedown", button)
            time.sleep(hold)
            self.x("mouseup", button)
        else:
            self.x("click", button)
        time.sleep(0.4)

    def click_at(self, x, y):
        self.x("mousemove", "--window", self.win, x, y)
        time.sleep(0.3)
        self.x("click", 1)
        time.sleep(0.5)

    def in_world(self):
        """True when the game has no screen open: the client then hides the cursor (SDL relative
        mouse mode sets a blank 1x1 cursor); any screen (pause, chat, inventory, death, dialogs)
        shows the normal cursor. Read with XFixesGetCursorImage on the private display."""
        self.x("mousemove", "--window", self.win, 427, 240)
        time.sleep(0.15)
        return cursor_hidden(self.a.display)

    def ensure_world(self):
        """Close whatever screen is open before a step that needs the world."""
        for attempt in range(4):
            if self.in_world():
                return True
            if attempt < 2:
                self.key("Escape", delay=0.8)
            else:
                # the death screen ignores Escape (a player who logged out dead rejoins dead,
                # like vanilla): press its "Respawn" button
                self.click_at(427, 2 * (240 // 4 + 72) + 10)
                time.sleep(2)
        return self.in_world()

    def chat(self, line):
        self.ensure_world()
        self.key("t", delay=0.6)
        self.type(line)
        time.sleep(0.2)
        self.key("Return", delay=0.6)

    def command(self, cmd):
        self.ensure_world()
        self.key("slash", delay=1.0)  # the chat box drops keystrokes typed while it opens
        self.type(cmd)
        time.sleep(0.2)
        self.key("Return", delay=0.8)

    def shot(self, name):
        path = os.path.join(self.a.shots, f"{self.a.label}-{name}.png")
        subprocess.run(["import", "-window", self.win, path], env=self.env, capture_output=True)
        return path

    def new_lines(self):
        s = c = ""
        if os.path.exists(self.a.server_log):
            with open(self.a.server_log, errors="replace") as f:
                f.seek(self.slog_pos)
                s = f.read()
                self.slog_pos = f.tell()
        if os.path.exists(self.a.client_log):
            with open(self.a.client_log, errors="replace") as f:
                f.seek(self.clog_pos)
                c = f.read()
                self.clog_pos = f.tell()
        return s, c

    def record(self, name, extra=None):
        path = self.shot(name)
        s, c = self.new_lines()
        cerr = [l for l in c.splitlines() if ERR_PAT.search(l) and not CLIENT_NOISE.search(l)]
        serr = [l for l in s.splitlines() if re.search(r"WARN|ERROR|panick|Failed|kick|lost connection|left the game", l)
                and "unimplemented: natural spawning" not in l]
        r = {"step": name, "screenshot": path,
             "server_lines": [l for l in s.splitlines() if l.strip()][-12:],
             "server_warnings": serr[-12:], "client_errors": cerr[-12:]}
        if extra:
            r.update(extra)
        self.results.append(r)
        print(f"STEP {name}: server={r['server_lines'][-4:]} client_errors={cerr[-4:]}", flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--display", required=True)
    ap.add_argument("--label", required=True)
    ap.add_argument("--client-log", required=True)
    ap.add_argument("--server-log", required=True)
    ap.add_argument("--shots", required=True)
    ap.add_argument("--player", default="Compat")
    ap.add_argument("--steps", default="join,chat,suggest,arena,mobs,walk,break,place,inventory,"
                    "crafting,chest,furnace,death,nether,persist,pause")
    ap.add_argument("--join-wait", type=float, default=25)
    ap.add_argument("--server-links", action="store_true",
                    help="the server sends server_links: the pause menu has a 'Server Links...' row")
    a = ap.parse_args()
    os.makedirs(a.shots, exist_ok=True)
    d = Driver(a)
    if not d.find_window():
        print("no client window")
        return
    steps = a.steps.split(",")
    p = a.player
    # Deterministic arena: a grass platform in the sky (x -8..8, z -8..40, y 150), so every step
    # targets known blocks on any server/seed. Facing yaw 0 (south, +z), pitch 45 down, the
    # crosshair hits the top of (0,150,2) or the north face of (0,151,2).
    home = "tp @s 0.5 151 0.5 0 45"
    if "join" in steps:
        time.sleep(a.join_wait)
        d.focus()
        d.record("join")
    d.focus()
    if "chat" in steps:
        d.chat("hello from a real client")
        d.record("chat")
    if "suggest" in steps:
        d.key("slash", delay=0.6)
        d.type("gamem")
        time.sleep(1.0)
        d.shot("suggest")
        d.key("Tab", delay=0.6)
        d.type(" surv")
        time.sleep(0.6)
        d.key("Tab", delay=0.6)
        d.key("Return", delay=1.0)
        d.record("suggest-result")
    if "arena" in steps:
        d.command("time set day")
        d.command("difficulty easy")
        d.command("fill -8 149 -8 8 149 40 minecraft:stone")
        d.command("fill -8 150 -8 8 150 40 minecraft:grass_block")
        d.command("fill -8 151 -8 8 156 40 minecraft:air")
        d.command(home)
        time.sleep(3)
        d.record("arena")
    if "mobs" in steps:
        d.command("summon minecraft:cow 3 151 6")
        d.command("summon minecraft:sheep -3 151 6")
        d.command("summon minecraft:zombie 0 151 9 {NoAI:1b}")
        d.command("summon minecraft:pig 2 151 4")
        d.command("tp @s 0.5 151 0.5 0 10")
        time.sleep(2)
        d.record("mobs")
    if "walk" in steps:
        d.command("tp @s 0.5 151 0.5 0 0")
        d.hold(["w"], 1.5)
        d.hold(["Control_L", "w"], 2.0)
        d.x("keydown", "w")
        d.key("space", delay=0.6)
        d.key("space", delay=0.6)
        d.x("keyup", "w")
        time.sleep(1)
        d.record("walk")
    if "break" in steps:
        d.command(home)
        time.sleep(0.5)
        d.click(1, hold=2.0)  # grass block by hand: 0.9 s
        time.sleep(1.5)
        d.record("break")
    if "place" in steps:
        # hotbar after /clear: 1 cobblestone, 2 crafting table, 3 chest, 4 furnace
        d.command("clear @s")
        for item in ["cobblestone 16", "crafting_table", "chest", "furnace", "coal 8", "raw_iron 4"]:
            d.command(f"give {p} minecraft:{item}")
        d.command(home)
        d.key("1")
        d.click(3)  # fills the hole at (0,150,2) from the north face of (0,150,3)
        time.sleep(0.5)
        d.click(3)  # on top of it: (0,151,2)
        time.sleep(1)
        d.record("place")
    if "inventory" in steps:
        d.key("e", delay=1.0)
        d.record("inventory")
        d.key("Escape", delay=0.8)
    for name, slot in (("crafting", "2"), ("chest", "3"), ("furnace", "4")):
        if name in steps:
            d.command("setblock 0 151 2 minecraft:air")
            d.command(home)
            d.key(slot)
            d.click(3)  # place on top of (0,150,2)
            time.sleep(0.6)
            d.click(3)  # open
            time.sleep(1.2)
            d.record(name)
            d.key("Escape", delay=0.8)
    if "death" in steps:
        d.command("kill @s")
        time.sleep(2.5)
        d.record("death")
        # DeathScreen "Respawn" button (854x480 window, GUI scale 2)
        d.click_at(427, 2 * (240 // 4 + 72) + 10)
        time.sleep(3)
        d.focus()
        d.record("respawn")
    if "nether" in steps:
        d.command("fill -1 151 6 2 155 6 minecraft:obsidian")
        d.command("fill 0 152 6 1 154 6 minecraft:air")
        d.command("setblock 0 152 6 minecraft:fire")
        d.command("tp @s 0.5 151 4.5 0 0")
        time.sleep(1)
        d.record("portal")
        d.command("tp @s 0.5 152 6.5 0 0")
        time.sleep(10)  # survival portal delay is 80 ticks
        d.record("portal-travel")
        # the dimension-change protocol path, independent of portal logic
        d.command("gamemode creative")
        d.command("execute in minecraft:the_nether run tp @s 0 100 0")
        time.sleep(8)
        d.record("nether")
        # (mcrs implements `execute in <dim> run tp` without rotation only: rotate separately)
        d.command("execute in minecraft:overworld run tp @s 0.5 151 0.5")
        d.command(home)
        time.sleep(6)
        d.record("overworld-again")
        d.command("gamemode survival")
    if "far" in steps:
        # fresh terrain far away: with view distance 32 this generates and streams ~4000 chunks
        d.command("gamemode creative")
        d.command("execute in minecraft:overworld run tp @s 6000 200 6000")
        time.sleep(100)
        d.record("far")
        d.key("F3", delay=1.5)
        d.record("far-f3")
        d.key("F3", delay=0.5)
    if "persist" in steps:
        d.command(f"give {p} minecraft:diamond 5")
        d.command("tp @s 4.5 151 20.5 90 0")
        time.sleep(1)
        d.record("before-disconnect")
    if "pause" in steps:
        d.key("Escape", delay=1.0)
        d.record("pause")
        # PauseScreen buttons (measured on the 26.3 client, 854x480, GUI scale 2); a server with
        # links adds a "Server Links..." row above "Options..."
        if a.server_links:
            d.click_at(427, 288)
            time.sleep(1)
            d.record("server-links")
            d.key("Escape", delay=1.0)
        d.click_at(427, 384 if a.server_links else 350)
        time.sleep(3)
        d.record("disconnected")
    out = os.path.join(a.shots, f"{a.label}-results.json")
    with open(out, "w") as f:
        json.dump(d.results, f, indent=1)
    print("RESULTS", out)


if __name__ == "__main__":
    main()
