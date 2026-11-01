#!/usr/bin/env bash
# Dev-only (agent C): build/test agent C's modules on top of the committed HEAD while other agents'
# work in progress keeps the shared checkout from compiling. Snapshot dir: run/gameplay-c/wt.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
WT="$ROOT/run/gameplay-c/wt"
if [ ! -d "$WT" ]; then
  mkdir -p "$WT"
  git -C "$ROOT" archive HEAD | tar -x -C "$WT"
  ln -s "$ROOT/reference" "$WT/reference"
  ln -s "$ROOT/server.jar" "$WT/server.jar" 2>/dev/null || true
  mkdir -p "$WT/run" && ln -s "$ROOT/run/gameplay-c" "$WT/run/gameplay-c"
  # untracked workspace members of HEAD's manifest are dropped from the snapshot
  python3 -I - "$WT/Cargo.toml" "$WT" <<'PY'
import sys, os, re
p, wt = sys.argv[1], sys.argv[2]
s = open(p).read()
for m in re.findall(r'"(crates/[a-z0-9-]+)"', s):
    if not os.path.isdir(os.path.join(wt, m)):
        s = s.replace(f'    "{m}",\n', '')
open(p, 'w').write(s)
PY
fi
S="$ROOT/crates/mc-server/src"; D="$WT/crates/mc-server/src"
for d in loot predicate enchant recipe command advancement item menu; do
  rm -rf "$D/$d"; cp -r "$S/$d" "$D/$d"
done
cp "$S/game/inventory.rs" "$D/game/inventory.rs"
mkdir -p "$WT/crates/mc-server/tools"; cp -r "$ROOT/crates/mc-server/tools/oracle-c" "$WT/crates/mc-server/tools/"
cd "$D"
python3 -I - <<'PY'
import re
s=open('lib.rs').read()
for m in ['advancement','command','enchant','loot','predicate','recipe']:
    if f'pub mod {m};' not in s:
        s=s.replace('pub mod block;\n', f'pub mod block;\npub mod {m};\n',1)
open('lib.rs','w').write(s)
g=open('game/mod.rs').read()
if 'agent C hook' not in g:
    g=g.replace("        crate::block::tags::install(&data.block_tags);\n","        crate::block::tags::install(&data.block_tags);\n        crate::item::resources::startup(source, &data.registries, &world_dir, world.seed); // agent C hook\n",1)
    g=g.replace("        let p = self.players.remove(i);\n","        let p = self.players.remove(i);\n        crate::item::resources::player_left(&p.profile.id); // agent C hook\n",1)
    open('game/mod.rs','w').write(g)
PY
echo "snapshot ready: $WT"
