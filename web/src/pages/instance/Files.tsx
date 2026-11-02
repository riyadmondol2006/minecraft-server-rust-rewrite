import { useState } from "react";
import { del, enc, fmtBytes, fmtTime, get, post, put, upload } from "../../api";
import { Button, Card, Confirm, Empty, Field, Modal, Notice, Unsupported, useAction, useLoad, useToast } from "../../components/ui";
import { useInst } from "../Instance";

export function FilesTab() {
  const { id, can, d } = useInst();
  const [path, setPath] = useState("");
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/files?path=${enc(path)}`), [id, path]);
  const [editing, setEditing] = useState<string | null>(null);
  const [delTarget, setDelTarget] = useState<any>(null);
  const [rename, setRename] = useState<any>(null);
  const [mk, setMk] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const { run } = useAction();
  const toast = useToast();
  if (!can("admin")) return <Unsupported title="File manager" reason="Requires the admin role on this instance." />;
  const parts = path.split("/").filter(Boolean);
  const join = (n: string) => (path ? `${path}/${n}` : n);

  return (
    <div className="stack">
      {d.status === "running" ? <Notice kind="warn">The server is running: editing world files or configs now may be overwritten by the server or corrupt data.</Notice> : null}
      <Card
        title={
          <div className="crumbs">
            <button onClick={() => setPath("")}>{d.id}</button>
            {parts.map((p, i) => (
              <span key={i}>
                /<button onClick={() => setPath(parts.slice(0, i + 1).join("/"))}>{p}</button>
              </span>
            ))}
          </div>
        }
        actions={
          <div className="row">
            <Button size="sm" onClick={() => setMk(true)}>
              New folder
            </Button>
            <label className="btn sm">
              Upload{data?.max_upload_mb ? <span className="muted small"> (≤ {data.max_upload_mb} MiB)</span> : null}
              <input
                type="file"
                hidden
                multiple
                onChange={async (e) => {
                  const files = Array.from(e.target.files ?? []);
                  const maxMb = data?.max_upload_mb ?? 512;
                  for (const f of files) {
                    if (f.size > maxMb * 1048576) {
                      toast("bad", `${f.name} is ${fmtBytes(f.size)}; the upload limit is ${maxMb} MiB (panel.toml max-upload-mb)`);
                      continue;
                    }
                    setProgress(0);
                    await run(() => upload(`/instances/${id}/files/upload?path=${enc(join(f.name))}`, f, setProgress), `Uploaded ${f.name}`);
                  }
                  setProgress(null);
                  e.target.value = "";
                  reload();
                }}
              />
            </label>
          </div>
        }
        pad={false}
      >
        {progress != null ? (
          <div className="card-body">
            <div className="progress">
              <i style={{ width: `${Math.round(progress * 100)}%` }} />
            </div>
          </div>
        ) : null}
        {err ? (
          <div className="card-body">
            <Notice kind="bad">{err}</Notice>
          </div>
        ) : !data ? (
          <div className="card-body muted">Loading…</div>
        ) : data.entries.length === 0 ? (
          <Empty title="Empty folder" />
        ) : (
          <div>
            {path ? (
              <div className="file-row">
                <div className="fname" onClick={() => setPath(parts.slice(0, -1).join("/"))}>
                  <span className="ficon dir">↰</span>
                  <span>..</span>
                </div>
              </div>
            ) : null}
            {data.entries.map((e: any) => (
              <div className="file-row" key={e.name}>
                <div
                  className="fname"
                  role="button"
                  tabIndex={0}
                  onClick={() => (e.type === "dir" ? setPath(join(e.name)) : e.type === "file" ? setEditing(join(e.name)) : null)}
                  onKeyDown={(k) => k.key === "Enter" && (e.type === "dir" ? setPath(join(e.name)) : setEditing(join(e.name)))}
                >
                  <span className={`ficon ${e.type === "dir" ? "dir" : ""}`}>{e.type === "dir" ? "▸" : e.type === "symlink" ? "↪" : "·"}</span>
                  <span>{e.name}</span>
                </div>
                <div className="fsize num small muted">{e.type === "file" ? fmtBytes(e.size) : ""}</div>
                <div className="fdate small muted">{fmtTime(e.modified)}</div>
                <div className="row end" style={{ gap: 2 }}>
                  {e.type === "file" ? (
                    <a className="btn sm ghost" href={`/api/v1/instances/${id}/files/download?path=${enc(join(e.name))}`} download>
                      Download
                    </a>
                  ) : null}
                  <Button size="sm" variant="ghost" onClick={() => setRename(e)}>
                    Rename
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => setDelTarget(e)}>
                    Delete
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>
      {editing ? <Editor path={editing} onClose={() => setEditing(null)} /> : null}
      {delTarget ? (
        <Confirm
          title={`Delete ${delTarget.name}?`}
          danger
          typeToConfirm={delTarget.type === "dir" ? delTarget.name : undefined}
          confirmLabel="Delete"
          body={delTarget.type === "dir" ? "The folder and everything inside it will be deleted." : "This file will be deleted."}
          onClose={() => setDelTarget(null)}
          onConfirm={async () => {
            await run(() => del(`/instances/${id}/files?path=${enc(join(delTarget.name))}&recursive=${delTarget.type === "dir"}`), "Deleted");
            reload();
          }}
        />
      ) : null}
      {rename ? <RenameModal from={join(rename.name)} name={rename.name} onClose={() => setRename(null)} onDone={reload} base={path} /> : null}
      {mk ? <MkdirModal base={path} onClose={() => setMk(false)} onDone={reload} /> : null}
    </div>
  );
}

function Editor({ path, onClose }: { path: string; onClose: () => void }) {
  const { id } = useInst();
  const [data, , err] = useLoad<any>(() => get(`/instances/${id}/files/content?path=${enc(path)}`), [path]);
  const [text, setText] = useState<string | null>(null);
  const { busy, run } = useAction();
  const value = text ?? data?.content ?? "";
  return (
    <Modal
      title={path}
      wide
      onClose={onClose}
      footer={
        <>
          <a className="btn ghost" href={`/api/v1/instances/${id}/files/download?path=${enc(path)}`} download>
            Download
          </a>
          <span className="spacer" />
          <Button variant="ghost" onClick={onClose}>
            Close
          </Button>
          <Button variant="primary" busy={busy} disabled={text == null || !!err} onClick={async () => (await run(() => put(`/instances/${id}/files/content?path=${enc(path)}`, { content: value }), "Saved")) && setText(null)}>
            Save
          </Button>
        </>
      }
    >
      {err ? <Notice kind="warn">{err}</Notice> : !data ? <div className="muted">Loading…</div> : <textarea className="input" rows={24} value={value} onChange={(e) => setText(e.target.value)} spellCheck={false} aria-label="File content" />}
    </Modal>
  );
}

function RenameModal({ from, name, base, onClose, onDone }: { from: string; name: string; base: string; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [to, setTo] = useState(name);
  const { busy, run } = useAction();
  return (
    <Modal
      title={`Rename ${name}`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" busy={busy} disabled={!to || to === name} onClick={async () => (await run(() => post(`/instances/${id}/files/rename`, { from, to: base ? `${base}/${to}` : to }), "Renamed")) && (onDone(), onClose())}>
            Rename
          </Button>
        </>
      }
    >
      <Field label="New name (may include a relative path)">
        <input className="input mono" value={to} onChange={(e) => setTo(e.target.value)} />
      </Field>
    </Modal>
  );
}

function MkdirModal({ base, onClose, onDone }: { base: string; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [n, setN] = useState("");
  const { busy, run } = useAction();
  return (
    <Modal
      title="New folder"
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" busy={busy} disabled={!n} onClick={async () => (await run(() => post(`/instances/${id}/files/mkdir?path=${enc(base ? `${base}/${n}` : n)}`), "Created")) && (onDone(), onClose())}>
            Create
          </Button>
        </>
      }
    >
      <Field label="Folder name">
        <input className="input mono" value={n} onChange={(e) => setN(e.target.value)} />
      </Field>
    </Modal>
  );
}
