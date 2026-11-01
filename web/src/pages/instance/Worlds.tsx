import { useMemo, useRef, useState } from "react";
import { del, enc, fmtBytes, fmtTime, get, post, upload } from "../../api";
import { Badge, Button, Card, Confirm, Empty, Field, Modal, Notice, Switch, useAction, useLoad, useToast } from "../../components/ui";
import { useInst } from "../Instance";

// vanilla WorldOptions.parseSeed: trim (<= U+0020), Long.parseLong (Unicode Nd digits in the BMP), else String.hashCode.
const ND = [0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10];
function digit(u: number) {
  for (const z of ND) if (u >= z && u < z + 10) return u - z;
  return -1;
}
export function parseSeed(s: string): { value: string | null; how: string } {
  let a = 0;
  let b = s.length;
  while (a < b && s.charCodeAt(a) <= 32) a++;
  while (b > a && s.charCodeAt(b - 1) <= 32) b--;
  const t = s.slice(a, b);
  if (!t) return { value: null, how: "random (empty seed)" };
  let i = 0;
  let neg = false;
  if (t[0] === "-" || t[0] === "+") {
    neg = t[0] === "-";
    i = 1;
  }
  if (i < t.length) {
    let acc = 0n;
    let ok = true;
    for (; i < t.length; i++) {
      const dgt = digit(t.charCodeAt(i));
      if (dgt < 0) {
        ok = false;
        break;
      }
      acc = acc * 10n - BigInt(dgt);
      if (acc < -(2n ** 63n)) {
        ok = false;
        break;
      }
    }
    if (ok && (neg || acc !== -(2n ** 63n))) return { value: (neg ? acc : -acc).toString(), how: "numeric seed" };
  }
  let h = 0;
  for (let k = 0; k < t.length; k++) h = (Math.imul(h, 31) + t.charCodeAt(k)) | 0;
  return { value: String(h), how: "text seed → String.hashCode()" };
}

const PRESETS = [
  ["minecraft:normal", "Default"],
  ["minecraft:flat", "Superflat"],
  ["minecraft:large_biomes", "Large biomes"],
  ["minecraft:amplified", "Amplified"],
  ["minecraft:single_biome_surface", "Single biome"],
  ["minecraft:debug_all_block_states", "Debug (all block states)"],
];

export function WorldsTab() {
  const { id, d, can } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/worlds`), [id, d.status]);
  const [creating, setCreating] = useState(false);
  const [importing, setImporting] = useState(false);
  const [report, setReport] = useState<any>(null);
  const [packsFor, setPacksFor] = useState<string | null>(null);
  const [action, setAction] = useState<null | { kind: string; world: string }>(null);
  const { busy, run } = useAction();
  const admin = can("admin");
  const alive = ["running", "starting", "stopping"].includes(d.status);

  if (err) return <Notice kind="bad">{err}</Notice>;
  if (!data) return <div className="muted">Loading…</div>;

  return (
    <div className="stack">
      {!data.active_exists ? (
        <Notice kind="info">
          The active world <code>{data.active}</code> does not exist yet; the server will create it on the next start with seed <code>{data.creation_settings["level-seed"] || "(random)"}</code> and type <code>{data.creation_settings["level-type"] ?? "minecraft:normal"}</code>.
        </Notice>
      ) : null}
      <Card
        title="Worlds"
        actions={
          admin ? (
            <div className="row">
              <Button size="sm" onClick={() => setImporting(true)}>
                Import archive
              </Button>
              <Button size="sm" variant="primary" onClick={() => setCreating(true)}>
                Create world
              </Button>
            </div>
          ) : null
        }
        pad={false}
      >
        {data.worlds.length === 0 ? (
          <Empty title="No worlds on disk yet" />
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>World</th>
                  <th>Version</th>
                  <th>Seed</th>
                  <th>Dimensions</th>
                  <th className="right">Size</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {data.worlds.map((w: any) => {
                  const active = w.name === data.active;
                  const dv = w.level?.data_version;
                  return (
                    <tr key={w.name}>
                      <td>
                        <div className="row" style={{ gap: 6 }}>
                          <strong>{w.name}</strong>
                          {active ? <Badge kind="ok">active</Badge> : null}
                          {w.level?.hardcore ? <Badge kind="bad">hardcore</Badge> : null}
                        </div>
                        <div className="muted small">last played {fmtTime(w.level?.last_played ? w.level.last_played / 1000 : null)}</div>
                      </td>
                      <td className="small">
                        {w.error ? <Badge kind="bad">unreadable</Badge> : <>{w.level?.version_name ?? "?"} <span className="muted">({dv ?? "?"})</span></>}
                        {dv != null && dv !== data.data_version ? <div><Badge kind={dv > data.data_version ? "bad" : "warn"}>{dv > data.data_version ? "newer than 26.3" : "older — will upgrade"}</Badge></div> : null}
                      </td>
                      <td className="mono small">{w.level?.seed ?? "—"}</td>
                      <td className="small">
                        {w.dimensions.map((x: any) => (
                          <div key={x.id + x.path}>
                            {x.id.replace("minecraft:", "")} <span className="muted">{x.region_files} regions · {fmtBytes(x.bytes, 0)}</span>
                          </div>
                        ))}
                      </td>
                      <td className="num right">{fmtBytes(w.size)}</td>
                      <td className="actions">
                        <div className="row end" style={{ gap: 4 }}>
                          {admin && !active ? (
                            <Button size="sm" busy={busy} onClick={async () => (await run(() => post(`/instances/${id}/worlds/${enc(w.name)}/activate`), alive ? "Activated — restart to load it" : "Activated")) && reload()}>
                              Activate
                            </Button>
                          ) : null}
                          <Button size="sm" variant="ghost" busy={busy} onClick={async () => setReport(await run(() => get(`/instances/${id}/worlds/${enc(w.name)}/validate?deep=true`)))}>
                            Validate
                          </Button>
                          <Button size="sm" variant="ghost" onClick={() => setPacksFor(w.name)}>
                            Data packs
                          </Button>
                          {admin ? (
                            <>
                              <a className="btn sm ghost" href={`/api/v1/instances/${id}/worlds/${enc(w.name)}/export`} download>
                                Export
                              </a>
                              <Button size="sm" variant="ghost" onClick={() => setAction({ kind: "clone", world: w.name })}>
                                Clone
                              </Button>
                              <Button size="sm" variant="ghost" onClick={() => setAction({ kind: "rename", world: w.name })} disabled={active && alive}>
                                Rename
                              </Button>
                              <Button size="sm" variant="ghost" onClick={() => setAction({ kind: "reset", world: w.name })} disabled={active && alive}>
                                Reset dimension
                              </Button>
                              <Button size="sm" variant="danger" onClick={() => setAction({ kind: "delete", world: w.name })} disabled={active && alive}>
                                Delete
                              </Button>
                            </>
                          ) : null}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </Card>

      {packsFor ? <Datapacks world={packsFor} onClose={() => setPacksFor(null)} /> : null}
      {admin ? <BorderSpawn /> : null}

      {creating ? <CreateWorld onClose={() => setCreating(false)} onDone={reload} /> : null}
      {importing ? <ImportWorld onClose={() => setImporting(false)} onDone={(r) => { reload(); setReport(r); }} /> : null}
      {report ? <ValidationReport report={report.report ?? report} note={report.note} onClose={() => setReport(null)} /> : null}
      {action?.kind === "delete" ? <DeleteWorld world={action.world} onClose={() => setAction(null)} onDone={reload} /> : null}
      {action?.kind === "reset" ? <ResetDimension world={action.world} dims={data.worlds.find((w: any) => w.name === action.world)?.dimensions ?? []} onClose={() => setAction(null)} onDone={reload} /> : null}
      {action?.kind === "clone" || action?.kind === "rename" ? <NameWorld kind={action.kind} world={action.world} onClose={() => setAction(null)} onDone={reload} /> : null}
    </div>
  );
}

function CreateWorld({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [name, setName] = useState("");
  const [seed, setSeed] = useState("");
  const [type, setType] = useState("minecraft:normal");
  const [gen, setGen] = useState("");
  const [difficulty, setDifficulty] = useState("normal");
  const [gamemode, setGamemode] = useState("survival");
  const [hardcore, setHardcore] = useState(false);
  const [structures, setStructures] = useState(true);
  const { busy, run } = useAction();
  const parsed = useMemo(() => parseSeed(seed), [seed]);
  const genErr = useMemo(() => {
    if (!gen.trim()) return null;
    try {
      const v = JSON.parse(gen);
      return v && typeof v === "object" && !Array.isArray(v) ? null : "must be a JSON object";
    } catch (e: any) {
      return e.message;
    }
  }, [gen]);
  return (
    <Modal
      title="Create a new world"
      wide
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={busy}
            disabled={!name || !!genErr}
            onClick={async () => {
              const r = await run(() =>
                post(`/instances/${id}/worlds`, { name, seed, level_type: type, generator_settings: gen.trim() ? JSON.parse(gen) : null, difficulty, gamemode, hardcore, generate_structures: structures }),
              );
              if (r) {
                onDone();
                onClose();
              }
            }}
          >
            Create &amp; activate
          </Button>
        </>
      }
    >
      <div className="stack">
        <Notice kind="info">Like vanilla, the world is generated by the server on its next start: the panel sets <code>level-name</code> and the world-creation keys in server.properties.</Notice>
        <div className="grid cols-2">
          <Field label="Folder name" hint="Becomes level-name." htmlFor="wn">
            <input id="wn" className="input mono" value={name} onChange={(e) => setName(e.target.value)} pattern="[^/\\.][^/\\]*" required />
          </Field>
          <Field label="Seed" hint={parsed.value ? `${parsed.how}: ${parsed.value}` : parsed.how} htmlFor="ws">
            <input id="ws" className="input mono" value={seed} onChange={(e) => setSeed(e.target.value)} placeholder="empty = random" />
          </Field>
          <Field label="World type" htmlFor="wt">
            <select id="wt" className="input" value={type} onChange={(e) => setType(e.target.value)}>
              {PRESETS.map(([v, l]) => (
                <option key={v} value={v}>
                  {l} ({v.replace("minecraft:", "")})
                </option>
              ))}
            </select>
          </Field>
          <Field label="Difficulty" htmlFor="wd">
            <select id="wd" className="input" value={difficulty} onChange={(e) => setDifficulty(e.target.value)}>
              {["peaceful", "easy", "normal", "hard"].map((x) => (
                <option key={x}>{x}</option>
              ))}
            </select>
          </Field>
          <Field label="Default game mode" htmlFor="wg">
            <select id="wg" className="input" value={gamemode} onChange={(e) => setGamemode(e.target.value)}>
              {["survival", "creative", "adventure", "spectator"].map((x) => (
                <option key={x}>{x}</option>
              ))}
            </select>
          </Field>
          <div className="row" style={{ gap: 24 }}>
            <label className="check">
              <Switch checked={hardcore} onChange={setHardcore} label="Hardcore" /> Hardcore
            </label>
            <label className="check">
              <Switch checked={structures} onChange={setStructures} label="Generate structures" /> Structures
            </label>
          </div>
        </div>
        <Field label="Generator settings (JSON, optional)" error={genErr} hint={type === "minecraft:flat" ? 'e.g. {"layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:grass_block","height":1}],"biome":"minecraft:plains"}' : 'For single_biome_surface: {"biome":"minecraft:desert"}'}>
          <textarea className="input" rows={4} value={gen} onChange={(e) => setGen(e.target.value)} spellCheck={false} />
        </Field>
      </div>
    </Modal>
  );
}

function ImportWorld({ onClose, onDone }: { onClose: () => void; onDone: (r: any) => void }) {
  const { id } = useInst();
  const [file, setFile] = useState<File | null>(null);
  const [name, setName] = useState("");
  const [activate, setActivate] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const ref = useRef<HTMLInputElement>(null);
  return (
    <Modal
      title="Import a world"
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={progress != null}
            disabled={!file || !name}
            onClick={async () => {
              setErr(null);
              setProgress(0);
              try {
                const r = await upload(`/instances/${id}/worlds/import?name=${enc(name)}&activate=${activate}&deep=true`, file!, setProgress);
                onDone(r);
                onClose();
              } catch (e: any) {
                setErr(e.message);
              } finally {
                setProgress(null);
              }
            }}
          >
            Upload &amp; validate
          </Button>
        </>
      }
    >
      <div className="stack">
        <div className="muted small">
          A <code>.zip</code>, <code>.tar.gz</code> or <code>.tar.zst</code> of a Java Edition world (level.dat at the root or in one folder). The archive is checked for unsafe paths, links and decompression bombs; level.dat and
          every chunk are validated before the world is installed. Worlds newer than 26.3 (DataVersion 5023) are rejected.
        </div>
        {err ? <Notice kind="bad">{err}</Notice> : null}
        <Field label="Archive">
          <input
            ref={ref}
            type="file"
            className="input"
            accept=".zip,.tar.gz,.tgz,.tar.zst"
            onChange={(e) => {
              const f = e.target.files?.[0] ?? null;
              setFile(f);
              if (f && !name) setName(f.name.replace(/\.(zip|tar\.gz|tgz|tar\.zst)$/i, "").replace(/[^A-Za-z0-9_\- ]/g, "_"));
            }}
          />
        </Field>
        <Field label="World folder name">
          <input className="input mono" value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <label className="check">
          <input type="checkbox" checked={activate} onChange={(e) => setActivate(e.target.checked)} /> Make it the active world (level-name)
        </label>
        {progress != null ? (
          <div>
            <div className="progress">
              <i style={{ width: `${Math.round(progress * 100)}%` }} />
            </div>
            <div className="muted small">{progress < 1 ? `Uploading ${Math.round(progress * 100)}%` : "Extracting and validating…"}</div>
          </div>
        ) : null}
      </div>
    </Modal>
  );
}

function ValidationReport({ report, note, onClose }: { report: any; note?: string; onClose: () => void }) {
  return (
    <Modal title="World validation" wide onClose={onClose} footer={<Button onClick={onClose}>Close</Button>}>
      <div className="stack">
        <Notice kind={report.ok ? (report.warnings?.length ? "warn" : "ok") : "bad"}>
          {report.ok ? "World looks valid." : "World has errors."} Compatibility: <strong>{report.compatibility}</strong>
          {report.level ? ` · DataVersion ${report.level.data_version} (${report.level.version_name})` : ""}
        </Notice>
        {note ? <div className="muted small">{note}</div> : null}
        {report.errors?.map((e: string) => (
          <Notice kind="bad" key={e}>
            {e}
          </Notice>
        ))}
        {report.warnings?.map((e: string) => (
          <Notice kind="warn" key={e}>
            {e}
          </Notice>
        ))}
        <div className="small">
          Region headers checked: <strong>{report.region_files_checked}</strong>, suspicious: <strong>{report.region_files_bad?.length ?? 0}</strong>
          <br />
          Chunk-level: {report.deep_validation}
        </div>
        {report.deep?.issues?.length ? (
          <div className="diff">
            {report.deep.issues.map((x: string, i: number) => (
              <div key={i} className="del">
                {x}
              </div>
            ))}
          </div>
        ) : null}
        {report.extracted ? <div className="muted small">Extracted {report.extracted.files} files, {fmtBytes(report.extracted.bytes)}.</div> : null}
      </div>
    </Modal>
  );
}

function DeleteWorld({ world, onClose, onDone }: { world: string; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [backup, setBackup] = useState(true);
  const { run } = useAction();
  return (
    <Confirm
      title={`Delete world “${world}”?`}
      danger
      typeToConfirm={world}
      confirmLabel="Delete world"
      body="The world folder is removed from disk."
      onClose={onClose}
      onConfirm={async () => {
        if (await run(() => del(`/instances/${id}/worlds/${enc(world)}?confirm=${enc(world)}&backup_first=${backup}`), backup ? "Deleted (a backup was made first)" : "Deleted")) onDone();
      }}
    >
      <label className="check">
        <input type="checkbox" checked={backup} onChange={(e) => setBackup(e.target.checked)} /> Make a backup first (recommended)
      </label>
    </Confirm>
  );
}

function ResetDimension({ world, dims, onClose, onDone }: { world: string; dims: any[]; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [dim, setDim] = useState(dims[0]?.id ?? "minecraft:the_nether");
  const [backup, setBackup] = useState(true);
  const { run } = useAction();
  return (
    <Confirm
      title="Reset a dimension"
      danger
      typeToConfirm={dim.replace("minecraft:", "")}
      confirmLabel="Reset"
      body="Deletes the chunks (regions, entities, POI) of one dimension. It regenerates from the world seed when players next visit it."
      onClose={onClose}
      onConfirm={async () => {
        if (await run(() => post(`/instances/${id}/worlds/${enc(world)}/reset-dimension`, { dimension: dim, confirm: true, backup_first: backup }), "Dimension reset")) onDone();
      }}
    >
      <Field label="Dimension">
        <select className="input" value={dim} onChange={(e) => setDim(e.target.value)}>
          {[...new Set(dims.map((d) => d.id))].map((x) => (
            <option key={x}>{x}</option>
          ))}
        </select>
      </Field>
      <label className="check">
        <input type="checkbox" checked={backup} onChange={(e) => setBackup(e.target.checked)} /> Back up the world first
      </label>
    </Confirm>
  );
}

function NameWorld({ kind, world, onClose, onDone }: { kind: "clone" | "rename"; world: string; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [name, setName] = useState(kind === "clone" ? `${world}-copy` : world);
  const { busy, run } = useAction();
  return (
    <Modal
      title={kind === "clone" ? `Clone “${world}”` : `Rename “${world}”`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={busy}
            disabled={!name || name === world}
            onClick={async () => {
              if (await run(() => post(`/instances/${id}/worlds/${enc(world)}/${kind}`, { new_name: name }), kind === "clone" ? "Cloned" : "Renamed")) {
                onDone();
                onClose();
              }
            }}
          >
            {kind === "clone" ? "Clone" : "Rename"}
          </Button>
        </>
      }
    >
      <Field label="New folder name">
        <input className="input mono" value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
    </Modal>
  );
}

function Datapacks({ world, onClose }: { world: string; onClose: () => void }) {
  const { id, can } = useInst();
  const [data, reload] = useLoad<any>(() => get(`/instances/${id}/worlds/${enc(world)}/datapacks`), [id, world]);
  const { busy, run } = useAction();
  const toast = useToast();
  const [progress, setProgress] = useState<number | null>(null);
  const admin = can("admin");
  return (
    <Card title={`Data packs — ${world}`} actions={<Button size="sm" variant="ghost" onClick={onClose}>Close</Button>} pad={false}>
      <div className="card-body stack">
        <div className="muted small">{data?.note}</div>
        {admin ? (
          <div className="row">
            <input
              type="file"
              accept=".zip"
              className="input"
              style={{ maxWidth: 360 }}
              aria-label="Upload data pack"
              onChange={async (e) => {
                const f = e.target.files?.[0];
                if (!f) return;
                setProgress(0);
                await run(() => upload(`/instances/${id}/worlds/${enc(world)}/datapacks?name=${enc(f.name)}`, f, setProgress), "Data pack uploaded");
                setProgress(null);
                e.target.value = "";
                reload();
              }}
            />
            {progress != null ? <span className="muted small">{Math.round(progress * 100)}%</span> : null}
          </div>
        ) : null}
      </div>
      {data?.packs?.length ? (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Pack</th>
                <th>Type</th>
                <th className="right">Size</th>
                <th>Enabled</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {data.packs.map((p: any) => (
                <tr key={p.id}>
                  <td className="mono small">{p.id}</td>
                  <td className="small">{p.kind}</td>
                  <td className="num right small">{fmtBytes(p.size)}</td>
                  <td>
                    <Switch
                      checked={p.enabled}
                      disabled={!admin || busy}
                      label={`Enable ${p.name}`}
                      onChange={async (v) => {
                        const r = await run(() => post(`/instances/${id}/worlds/${enc(world)}/datapacks/${enc(p.id)}`, { enabled: v }));
                        if (r) {
                          if (r.live && !r.ok) toast("warn", r.output);
                          reload();
                        }
                      }}
                    />
                  </td>
                  <td className="actions">
                    {admin ? (
                      <Button size="sm" variant="ghost" busy={busy} onClick={async () => (await run(() => del(`/instances/${id}/worlds/${enc(world)}/datapacks/${enc(p.id)}`), "Deleted")) && reload()}>
                        Delete
                      </Button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <Empty title="No data packs in this world">Built-in packs enabled: {data?.enabled?.join(", ") || "—"}</Empty>
      )}
    </Card>
  );
}

function BorderSpawn() {
  const { id, d } = useInst();
  const [size, setSize] = useState("");
  const [cx, setCx] = useState("0");
  const [cz, setCz] = useState("0");
  const [secs, setSecs] = useState("0");
  const [sp, setSp] = useState({ x: "0", y: "64", z: "0" });
  const { busy, run } = useAction();
  const running = d.status === "running";
  return (
    <Card title="World border & spawn (active world)">
      {!running ? <div className="muted small" style={{ marginBottom: 10 }}>Applied with <code>/worldborder</code> and <code>/setworldspawn</code>; start the server to use these.</div> : null}
      <div className="grid cols-2">
        <div className="stack">
          <div className="grid cols-3">
            <Field label="Center X">
              <input className="input num" value={cx} onChange={(e) => setCx(e.target.value)} disabled={!running} />
            </Field>
            <Field label="Center Z">
              <input className="input num" value={cz} onChange={(e) => setCz(e.target.value)} disabled={!running} />
            </Field>
            <Field label="Diameter">
              <input className="input num" value={size} onChange={(e) => setSize(e.target.value)} placeholder="e.g. 10000" disabled={!running} />
            </Field>
          </div>
          <div className="row">
            <Field label="Over seconds">
              <input className="input num" style={{ width: 120 }} value={secs} onChange={(e) => setSecs(e.target.value)} disabled={!running} />
            </Field>
            <Button
              busy={busy}
              disabled={!running}
              onClick={() =>
                run(() => post(`/instances/${id}/border`, { center_x: +cx, center_z: +cz, ...(size ? { size: +size, seconds: +secs } : {}) }), "World border updated")
              }
            >
              Apply border
            </Button>
          </div>
        </div>
        <div className="stack">
          <div className="grid cols-3">
            {(["x", "y", "z"] as const).map((k) => (
              <Field key={k} label={`Spawn ${k.toUpperCase()}`}>
                <input className="input num" value={sp[k]} onChange={(e) => setSp({ ...sp, [k]: e.target.value })} disabled={!running} />
              </Field>
            ))}
          </div>
          <div>
            <Button busy={busy} disabled={!running} onClick={() => run(() => post(`/instances/${id}/spawn`, { x: +sp.x, y: +sp.y, z: +sp.z }), "Spawn set")}>
              Set world spawn
            </Button>
          </div>
        </div>
      </div>
    </Card>
  );
}
