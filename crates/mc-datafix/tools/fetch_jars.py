# Download official server jars listed in Mojang's public manifest, verifying sha1.
#   python3 -I fetch_jars.py <out-dir> <version>...
import hashlib, json, os, sys, urllib.request
MANIFEST = 'https://piston-meta.mojang.com/mc/game/version_manifest_v2.json'
out = sys.argv[1]
mpath = os.path.join(out, 'version_manifest_v2.json')
if not os.path.exists(mpath):
    open(mpath, 'wb').write(urllib.request.urlopen(MANIFEST).read())
manifest = json.load(open(mpath))
by_id = {v['id']: v for v in manifest['versions']}
for vid in sys.argv[2:]:
    v = by_id[vid]
    meta_raw = urllib.request.urlopen(v['url']).read()
    if hashlib.sha1(meta_raw).hexdigest() != v['sha1']:
        sys.exit(f'{vid}: version json sha1 mismatch')
    meta = json.loads(meta_raw)
    srv = meta['downloads']['server']
    dest = os.path.join(out, f'server-{vid}.jar')
    if os.path.exists(dest) and hashlib.sha1(open(dest,'rb').read()).hexdigest() == srv['sha1']:
        print(vid, 'ok (cached)', meta.get('javaVersion')); continue
    data = urllib.request.urlopen(srv['url']).read()
    h = hashlib.sha1(data).hexdigest()
    if h != srv['sha1'] or len(data) != srv['size']:
        sys.exit(f'{vid}: server jar sha1/size mismatch')
    open(dest, 'wb').write(data)
    print(vid, 'downloaded', len(data), h, meta.get('javaVersion'))
