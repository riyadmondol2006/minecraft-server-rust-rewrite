import { useEffect, useState } from "react";
import { del, fmtAgo, fmtBytes, fmtTime, get, live, patch, post } from "../../api";
import { Badge, Button, Card, Confirm, Empty, Field, Notice, Seg, useAction, useLoad, useToast } from "../../components/ui";
import { useInst } from "../Instance";

export function BackupsTab() {
  const { id, can, d, reload: reloadInst } = useInst();
  const [data, reload] = useLoad<any>(() => get(`/instances/${id}/backups`), [id]);
  const [scope, setScope] = useState<"world" | "full">(d.config?.backup?.scope ?? "world");
  const [note, setNote] = useState("");
  const [state, setState] = useState<string | null>(null);
  const [restore, setRestore] = useState<any>(null);
  const [remove, setRemove] = useState<any>(null);
  const { busy, run } = useAction();
  const toast = useToast();

  useEffect(
    () =>
      live.on((e) => {
        if (e.instance !== id || e.kind !== "backup") return;
        const st = e.data?.state;
        if (st === "running" || st === "restoring") setState(st);
        else {
          setState(null);
          reload();
          if (st === "failed") toast("bad", `Backup failed: ${e.data.error}`);
          else if (st === "restored") toast("ok", e.data.message ?? "Restored");
          else if (st === "restore_failed") toast("bad", `Restore failed: ${e.data.message}`);
          else if (e.data?.file) toast("ok", `Backup ${e.data.file} created`);
        }
      }),
    [id, reload, toast],
  );

  const policy = data?.policy ?? d.config?.backup;
  return (
    <div className="stack">
      <div className="grid cols-3">
        <Card title="Create backup">
          <div className="stack">
            <Seg
              value={scope}
              onChange={setScope}
              label="Scope"
              options={[
                { value: "world", label: "Active world" },
                { value: "full", label: "Whole instance" },
              ]}
            />
            <Field label="Note (optional)">
              <input className="input" value={note} onChange={(e) => setNote(e.target.value)} maxLength={200} />
            </Field>
            <div className="muted small">
              {d.status === "running"
                ? "Consistent hot backup: save-off → save-all flush → archive (tar.zst) → save-on."
                : "The server is stopped, so files are archived as they are."}
            </div>
            <Button variant="primary" busy={busy || !!state} disabled={!can("operator")} onClick={() => run(() => post(`/instances/${id}/backups`, { scope, note }), "Backup started")}>
              {state === "running" ? "Backing up…" : state === "restoring" ? "Restoring…" : "Back up now"}
            </Button>
          </div>
        </Card>
        <RetentionCard policy={policy} onSaved={reloadInst} />
        <Card title="Storage">
          <div className="stack">
            <div>
              <div className="stat-label">Backups for this instance</div>
              <div className="stat-value">{fmtBytes(data?.total_bytes)}</div>
              <div className="muted small">{data?.backups?.length ?? 0} archives</div>
            </div>
            <div>
              <div className="stat-label">Free on backup disk</div>
              <div className="stat-value">{fmtBytes(data?.disk?.available_bytes)}</div>
              <div className="muted small ellipsis">{data?.disk?.path}</div>
            </div>
            <div className="muted small">Scheduled backups are configured on the Schedules tab (cron).</div>
          </div>
        </Card>
      </div>
      <Card title="Archives" pad={false}>
        {data?.backups?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Created</th>
                  <th>Scope</th>
                  <th>Kind</th>
                  <th className="right">Size</th>
                  <th>Integrity</th>
                  <th>Note</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {data.backups.map((b: any) => (
                  <tr key={b.id}>
                    <td>
                      <div>{fmtTime(b.created_at)}</div>
                      <div className="muted small">{fmtAgo(b.created_at)}</div>
                    </td>
                    <td>{b.scope}</td>
                    <td className="small">{b.kind}</td>
                    <td className="num right">{fmtBytes(b.size)}</td>
                    <td>
                      {b.verified ? <Badge kind="ok">verified</Badge> : <Badge kind="warn">unverified</Badge>}
                      <div className="mono small muted" title={b.sha256}>
                        {b.sha256.slice(0, 12)}…
                      </div>
                    </td>
                    <td className="small">{b.note}</td>
                    <td className="actions">
                      <div className="row end" style={{ gap: 4 }}>
                        <Button size="sm" variant="ghost" busy={busy} onClick={async () => {
                          const r = await run(() => post(`/instances/${id}/backups/${b.id}/verify`));
                          if (r) toast(r.ok ? "ok" : "bad", r.ok ? `Checksum OK, ${r.entries} entries` : r.error);
                          reload();
                        }}>
                          Verify
                        </Button>
                        {can("admin") ? (
                          <>
                            <a className="btn sm ghost" href={`/api/v1/instances/${id}/backups/${b.id}/download`} download>
                              Download
                            </a>
                            <Button size="sm" onClick={() => setRestore(b)} disabled={!!state}>
                              Restore
                            </Button>
                            <Button size="sm" variant="danger" onClick={() => setRemove(b)}>
                              Delete
                            </Button>
                          </>
                        ) : null}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No backups yet" />
        )}
      </Card>
      {restore ? (
        <Confirm
          title="Restore this backup?"
          danger
          typeToConfirm="restore"
          confirmLabel="Restore"
          body={
            <div className="stack">
              <div>
                The archive is verified first. {d.status === "running" ? "The server is stopped, the data restored, and the server started again." : "The data is restored in place."} Replaced files are kept in{" "}
                <code>.panel-pre-restore/</code>.
              </div>
              <Notice kind="warn">Scope: {restore.scope === "world" ? "the world folder" : "the whole instance directory"} from {fmtTime(restore.created_at)}.</Notice>
            </div>
          }
          onClose={() => setRestore(null)}
          onConfirm={() => run(() => post(`/instances/${id}/backups/${restore.id}/restore`, { confirm: true }), "Restore started")}
        />
      ) : null}
      {remove ? (
        <Confirm
          title="Delete this backup?"
          danger
          confirmLabel="Delete"
          body={`${remove.file} (${fmtBytes(remove.size)}) will be removed permanently.`}
          onClose={() => setRemove(null)}
          onConfirm={async () => {
            await run(() => del(`/instances/${id}/backups/${remove.id}`), "Deleted");
            reload();
          }}
        />
      ) : null}
    </div>
  );
}

function RetentionCard({ policy, onSaved }: { policy: any; onSaved: () => void }) {
  const { id, can } = useInst();
  const [keep, setKeep] = useState(policy?.keep_last ?? 10);
  const [age, setAge] = useState(policy?.max_age_days ?? 0);
  const [level, setLevel] = useState(policy?.compression_level ?? 3);
  const [scope, setScope] = useState(policy?.scope ?? "world");
  const { busy, run } = useAction();
  return (
    <Card title="Retention policy">
      <div className="stack">
        <div className="grid cols-2">
          <Field label="Keep last" hint="0 = unlimited">
            <input className="input num" type="number" min={0} value={keep} onChange={(e) => setKeep(+e.target.value)} />
          </Field>
          <Field label="Max age (days)" hint="0 = forever">
            <input className="input num" type="number" min={0} value={age} onChange={(e) => setAge(+e.target.value)} />
          </Field>
          <Field label="zstd level" hint="1 fast … 19 small">
            <input className="input num" type="number" min={1} max={19} value={level} onChange={(e) => setLevel(+e.target.value)} />
          </Field>
          <Field label="Default scope">
            <select className="input" value={scope} onChange={(e) => setScope(e.target.value)}>
              <option value="world">Active world</option>
              <option value="full">Whole instance</option>
            </select>
          </Field>
        </div>
        <div className="muted small">The newest backup is never removed by retention.</div>
        <Button busy={busy} disabled={!can("admin")} onClick={async () => (await run(() => patch(`/instances/${id}`, { backup: { keep_last: keep, max_age_days: age, compression_level: level, scope } }), "Policy saved")) && onSaved()}>
          Save policy
        </Button>
      </div>
    </Card>
  );
}
