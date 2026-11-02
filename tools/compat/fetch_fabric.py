#!/usr/bin/env python3
"""Download the Fabric loader profile + libraries (meta.fabricmc.net / maven.fabricmc.net) and
Fabric mods (Modrinth API v2), verifying every file's hash.

Usage:
  python3 -I tools/compat/fetch_fabric.py loader <game-version> <loader-version> <mc-dir> <profile-out>
  python3 -I tools/compat/fetch_fabric.py mods <game-version> <mods-dir> <slug> [<slug>...]

Mods: the newest Modrinth version of each project listed for <game-version> + loader fabric;
the primary file's SHA-512 (Modrinth) is verified. Required dependencies are pulled in too.
"""
import hashlib, json, os, sys, urllib.parse, urllib.request

UA = {"User-Agent": "mcrs-compat-tests/1.0 (local client compatibility testing)"}
ALLOWED = ("https://meta.fabricmc.net/", "https://maven.fabricmc.net/", "https://api.modrinth.com/",
           "https://cdn.modrinth.com/")


def fetch(url):
    if not url.startswith(ALLOWED):
        raise SystemExit(f"refusing URL outside Fabric/Modrinth: {url}")
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read()


def maven_path(coord):
    g, a, v = coord.split(":")[:3]
    return f"{g.replace('.', '/')}/{a}/{v}/{a}-{v}.jar"


def loader(game, ver, mc_dir, profile_out):
    prof_bytes = fetch(f"https://meta.fabricmc.net/v2/versions/loader/{game}/{ver}/profile/json")
    prof = json.loads(prof_bytes)
    for lib in prof["libraries"]:
        rel = maven_path(lib["name"])
        url = lib["url"].rstrip("/") + "/" + rel
        data = fetch(url)
        if "sha512" in lib:
            ok = hashlib.sha512(data).hexdigest() == lib["sha512"]
        elif "sha1" in lib:
            ok = hashlib.sha1(data).hexdigest() == lib["sha1"]
        else:  # fabric-loader itself: the profile carries no hash; use the maven checksum file
            ok = hashlib.sha1(data).hexdigest() == fetch(url + ".sha1").decode().split()[0].strip()
        if not ok:
            raise SystemExit(f"hash mismatch for {url}")
        path = os.path.join(mc_dir, "libraries", rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)
        print("ok", lib["name"])
    with open(profile_out, "wb") as f:
        f.write(prof_bytes)


def best_version(slug, game):
    q = urllib.parse.urlencode({"game_versions": json.dumps([game]), "loaders": json.dumps(["fabric"])})
    vs = json.loads(fetch(f"https://api.modrinth.com/v2/project/{slug}/version?{q}"))
    return vs[0] if vs else None


def mods(game, mods_dir, slugs):
    os.makedirs(mods_dir, exist_ok=True)
    done, queue, report = set(), list(slugs), []
    while queue:
        slug = queue.pop(0)
        if slug in done:
            continue
        done.add(slug)
        v = best_version(slug, game)
        if v is None:
            print(f"MISSING {slug}: no fabric version for {game}")
            report.append({"project": slug, "version": None})
            continue
        f = next((x for x in v["files"] if x.get("primary")), v["files"][0])
        data = fetch(f["url"])
        if hashlib.sha512(data).hexdigest() != f["hashes"]["sha512"]:
            raise SystemExit(f"SHA-512 mismatch for {f['url']}")
        with open(os.path.join(mods_dir, f["filename"]), "wb") as out:
            out.write(data)
        print(f"ok {slug} {v['version_number']} {f['filename']}")
        report.append({"project": slug, "version": v["version_number"], "file": f["filename"],
                       "sha512": f["hashes"]["sha512"]})
        for dep in v.get("dependencies", []):
            if dep.get("dependency_type") == "required" and dep.get("project_id"):
                queue.append(dep["project_id"])
    with open(os.path.join(mods_dir, "..", os.path.basename(mods_dir.rstrip("/")) + "-manifest.json"), "w") as f:
        json.dump(report, f, indent=1)


if __name__ == "__main__":
    if sys.argv[1] == "loader":
        loader(*sys.argv[2:6])
    elif sys.argv[1] == "mods":
        mods(sys.argv[2], sys.argv[3], sys.argv[4:])
