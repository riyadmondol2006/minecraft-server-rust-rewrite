#!/usr/bin/env python3
"""Launch the official Minecraft Java client (optionally with a Fabric loader profile) in
offline mode, joining a server via quick play. Prints nothing; execs java.

Usage: python3 -I tools/compat/launch_client.py --mc DIR --version 26.3 --game-dir DIR
         --name NAME --server HOST:PORT [--fabric PROFILE.json] [--xmx 2G]
The DISPLAY must already point at a private Xvfb server.
"""
import argparse, hashlib, json, os, uuid


def offline_uuid(name):
    # vanilla: UUIDUtil.createOfflinePlayerUUID = UUID.nameUUIDFromBytes("OfflinePlayer:" + name)
    b = bytearray(hashlib.md5(("OfflinePlayer:" + name).encode()).digest())
    b[6] = (b[6] & 0x0F) | 0x30
    b[8] = (b[8] & 0x3F) | 0x80
    return str(uuid.UUID(bytes=bytes(b)))


def rules_allow(rules):
    if not rules:
        return True
    allowed = False
    for r in rules:
        os_ = r.get("os", {})
        if os_.get("name") not in (None, "linux") or os_.get("arch") not in (None, "x86_64"):
            continue
        if r.get("features"):
            continue
        allowed = r["action"] == "allow"
    return allowed


def maven_path(coord):
    parts = coord.split(":")
    group, art, ver = parts[0], parts[1], parts[2]
    cls = "-" + parts[3] if len(parts) > 3 else ""
    return f"{group.replace('.', '/')}/{art}/{ver}/{art}-{ver}{cls}.jar"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mc", required=True)
    ap.add_argument("--version", default="26.3")
    ap.add_argument("--game-dir", required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--server")
    ap.add_argument("--fabric")
    ap.add_argument("--xmx", default="2G")
    ap.add_argument("--width", default="854")
    ap.add_argument("--height", default="480")
    a = ap.parse_args()
    mc = os.path.abspath(a.mc)
    gd = os.path.abspath(a.game_dir)
    os.makedirs(gd, exist_ok=True)
    vj = json.load(open(os.path.join(mc, "versions", a.version, a.version + ".json")))
    cp = []
    main_class = vj["mainClass"]
    extra_jvm, extra_game = [], []
    fabric_libs = set()
    if a.fabric:
        fp = json.load(open(a.fabric))
        main_class = fp["mainClass"]
        for lib in fp["libraries"]:
            p = os.path.join(mc, "libraries", maven_path(lib["name"]))
            cp.append(p)
            ga = ":".join(lib["name"].split(":")[:2])
            fabric_libs.add(ga)
        extra_jvm = [x for x in fp.get("arguments", {}).get("jvm", []) if isinstance(x, str)]
        extra_game = [x for x in fp.get("arguments", {}).get("game", []) if isinstance(x, str)]
    for lib in vj["libraries"]:
        if not rules_allow(lib.get("rules")):
            continue
        art = lib.get("downloads", {}).get("artifact")
        if not art or "arm64" in lib["name"] or "aarch_64" in lib["name"]:
            continue
        ga = ":".join(lib["name"].split(":")[:2])
        if ga in fabric_libs and len(lib["name"].split(":")) == 3:
            continue  # fabric profile overrides (e.g. asm)
        cp.append(os.path.join(mc, "libraries", art["path"]))
    cp.append(os.path.join(mc, "versions", a.version, a.version + ".jar"))
    natives = os.path.join(mc, "natives")
    subst = {
        "natives_directory": natives, "launcher_name": "mcrs-compat", "launcher_version": "1",
        "classpath": os.pathsep.join(cp), "auth_player_name": a.name, "version_name": a.version,
        "game_directory": gd, "assets_root": os.path.join(mc, "assets"),
        "assets_index_name": vj["assetIndex"]["id"], "auth_uuid": offline_uuid(a.name),
        "auth_access_token": "0", "clientid": "0", "auth_xuid": "0", "version_type": "release",
        "resolution_width": a.width, "resolution_height": a.height,
    }

    def s(x):
        for k, v in subst.items():
            x = x.replace("${" + k + "}", v)
        return x

    jvm = [f"-Xmx{a.xmx}", "-Xms256M", "-XX:+UseG1GC"]
    for x in vj["arguments"]["jvm"]:
        if isinstance(x, str):
            jvm.append(s(x))
        elif rules_allow(x.get("rules")):
            jvm.extend(s(v) for v in (x["value"] if isinstance(x["value"], list) else [x["value"]]))
    lg = vj["logging"]["client"]
    jvm.append(lg["argument"].replace("${path}", os.path.join(mc, "logging", lg["file"]["id"])))
    jvm.extend(s(x) for x in extra_jvm)
    game = []
    for x in vj["arguments"]["game"]:
        if isinstance(x, str):
            game.append(s(x))
    game += ["--width", a.width, "--height", a.height]
    if a.server:
        game += ["--quickPlayMultiplayer", a.server]
    game.extend(s(x) for x in extra_game)
    args = ["java"] + jvm + [main_class] + game
    with open(os.path.join(gd, "launch-cmd.txt"), "w") as f:
        f.write("\n".join(args))
    os.chdir(gd)
    os.execvp("java", args)


if __name__ == "__main__":
    main()
