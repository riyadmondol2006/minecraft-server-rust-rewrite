#!/usr/bin/env python3
"""Download the official Minecraft Java client (jar, libraries, natives, asset index and the
non-sound assets) from Mojang's piston-meta/piston-data servers, verifying every file's SHA-1.

Usage: python3 -I tools/compat/fetch_client.py <version> <dest-dir> [--with-sounds]

Layout of <dest-dir> (launcher-compatible): versions/<v>/<v>.json|.jar, libraries/..., assets/
indexes|objects, logging/<client-xml>. Nothing is redistributed: run/ is gitignored.
"""
import hashlib, json, os, sys, urllib.request, concurrent.futures as cf

MANIFEST = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"
ALLOWED_HOSTS = ("https://piston-meta.mojang.com/", "https://piston-data.mojang.com/",
                 "https://libraries.minecraft.net/", "https://resources.download.minecraft.net/")


def fetch(url):
    if not url.startswith(ALLOWED_HOSTS):
        raise SystemExit(f"refusing non-Mojang URL {url}")
    with urllib.request.urlopen(url, timeout=60) as r:
        return r.read()


def sha1(b):
    return hashlib.sha1(b).hexdigest()


def get(url, path, want_sha1, size=None):
    if os.path.exists(path):
        with open(path, "rb") as f:
            if sha1(f.read()) == want_sha1:
                return 0
    data = fetch(url)
    if sha1(data) != want_sha1:
        raise SystemExit(f"SHA-1 mismatch for {url}")
    if size is not None and len(data) != size:
        raise SystemExit(f"size mismatch for {url}")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".part"
    with open(tmp, "wb") as f:
        f.write(data)
    os.replace(tmp, path)
    return len(data)


def rules_allow(rules):
    if not rules:
        return True
    allowed = False
    for r in rules:
        os_ = r.get("os", {})
        if os_.get("name") not in (None, "linux"):
            continue
        if os_.get("arch") not in (None, "x86_64", "amd64"):
            continue
        if r.get("features"):
            continue
        allowed = r["action"] == "allow"
    return allowed


def main():
    version, dest = sys.argv[1], os.path.abspath(sys.argv[2])
    with_sounds = "--with-sounds" in sys.argv
    manifest = json.loads(fetch(MANIFEST))
    entry = next(v for v in manifest["versions"] if v["id"] == version)
    vj_bytes = fetch(entry["url"])
    if sha1(vj_bytes) != entry["sha1"]:
        raise SystemExit("version json SHA-1 mismatch")
    vdir = os.path.join(dest, "versions", version)
    os.makedirs(vdir, exist_ok=True)
    with open(os.path.join(vdir, version + ".json"), "wb") as f:
        f.write(vj_bytes)
    vj = json.loads(vj_bytes)
    jobs = []
    c = vj["downloads"]["client"]
    jobs.append((c["url"], os.path.join(vdir, version + ".jar"), c["sha1"], c["size"]))
    for lib in vj["libraries"]:
        if not rules_allow(lib.get("rules")):
            continue
        art = lib.get("downloads", {}).get("artifact")
        if not art or "arm64" in lib["name"] or "aarch_64" in lib["name"]:
            continue
        jobs.append((art["url"], os.path.join(dest, "libraries", art["path"]), art["sha1"], art["size"]))
    lg = vj["logging"]["client"]["file"]
    jobs.append((lg["url"], os.path.join(dest, "logging", lg["id"]), lg["sha1"], lg["size"]))
    ai = vj["assetIndex"]
    idx_path = os.path.join(dest, "assets", "indexes", ai["id"] + ".json")
    get(ai["url"], idx_path, ai["sha1"], ai["size"])
    with open(idx_path) as f:
        objects = json.load(f)["objects"]
    skipped = 0
    for name, o in objects.items():
        if not with_sounds and (name.startswith("minecraft/sounds/") or name.startswith("minecraft/music/")):
            skipped += o["size"]
            continue
        h = o["hash"]
        jobs.append((f"https://resources.download.minecraft.net/{h[:2]}/{h}",
                     os.path.join(dest, "assets", "objects", h[:2], h), h, o["size"]))
    total = 0
    with cf.ThreadPoolExecutor(8) as ex:
        for n in ex.map(lambda j: get(*j), jobs):
            total += n
    print(f"{len(jobs)} files verified, {total/1e6:.1f} MB downloaded, sounds skipped: {skipped/1e6:.1f} MB")


if __name__ == "__main__":
    main()
