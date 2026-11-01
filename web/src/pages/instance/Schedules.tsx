import { useState } from "react";
import { del, fmtAgo, fmtTime, get, patch, post } from "../../api";
import { Badge, Button, Card, Confirm, Empty, Field, Modal, Notice, Switch, useAction, useLoad } from "../../components/ui";
import { useInst } from "../Instance";

const KINDS: Record<string, string> = {
  restart: "Restart server",
  backup: "Backup",
  command: "Console command",
  message: "Broadcast message",
  stop: "Stop server",
  start: "Start server",
  pregen: "Pre-generate chunks (mcrs)",
};

const PRESETS = [
  ["0 4 * * *", "daily 04:00"],
  ["0 */6 * * *", "every 6 hours"],
  ["*/30 * * * *", "every 30 minutes"],
  ["0 5 * * 1", "Mondays 05:00"],
];

export function SchedulesTab() {
  const { id, can, d } = useInst();
  const [jobs, reload] = useLoad<any[]>(() => get(`/instances/${id}/jobs`), [id], 15000);
  const [edit, setEdit] = useState<any>(null);
  const [remove, setRemove] = useState<any>(null);
  const { busy, run } = useAction();
  const admin = can("admin");
  return (
    <div className="stack">
      <Card title="Scheduled jobs" actions={admin ? <Button size="sm" variant="primary" onClick={() => setEdit({})}>New job</Button> : null} pad={false}>
        {jobs?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Job</th>
                  <th>Schedule</th>
                  <th>Next run</th>
                  <th>Last run</th>
                  <th>Enabled</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {jobs.map((j) => (
                  <tr key={j.id}>
                    <td>
                      <strong>{j.name}</strong>
                      <div className="muted small">
                        {KINDS[j.kind] ?? j.kind}
                        {j.kind === "command" ? `: ${j.params.command}` : j.kind === "message" ? `: ${j.params.message}` : j.kind === "backup" && j.params.scope ? ` (${j.params.scope})` : ""}
                      </div>
                    </td>
                    <td className="mono small">{j.cron}</td>
                    <td className="small">{j.next_run ? `${fmtTime(j.next_run)} (${fmtAgo(j.next_run)})` : "—"}</td>
                    <td className="small">
                      {j.last_run ? (
                        <>
                          <Badge kind={j.last_status === "ok" ? "ok" : j.last_status === "running" ? "warn" : "bad"}>{j.last_status}</Badge> {fmtAgo(j.last_run)}
                          <div className="muted small ellipsis" style={{ maxWidth: 280 }} title={j.last_message}>
                            {j.last_message}
                          </div>
                        </>
                      ) : (
                        "never"
                      )}
                    </td>
                    <td>
                      <Switch checked={j.enabled} disabled={!admin} label={`Enable ${j.name}`} onChange={async (v) => (await run(() => patch(`/instances/${id}/jobs/${j.id}`, { enabled: v }))) && reload()} />
                    </td>
                    <td className="actions">
                      <div className="row end" style={{ gap: 4 }}>
                        {can("operator") ? (
                          <Button size="sm" variant="ghost" busy={busy} onClick={async () => (await run(() => post(`/instances/${id}/jobs/${j.id}/run`), "Job started")) && setTimeout(reload, 1500)}>
                            Run now
                          </Button>
                        ) : null}
                        {admin ? (
                          <>
                            <Button size="sm" variant="ghost" onClick={() => setEdit(j)}>
                              Edit
                            </Button>
                            <Button size="sm" variant="ghost" onClick={() => setRemove(j)}>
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
          <Empty title="No scheduled jobs">Schedule restarts, backups, commands or messages with cron expressions (evaluated in the panel host's local time).</Empty>
        )}
      </Card>
      {edit ? <JobModal job={edit} rust={d.kind === "rust"} onClose={() => setEdit(null)} onDone={reload} /> : null}
      {remove ? <Confirm title={`Delete job “${remove.name}”?`} danger confirmLabel="Delete" onClose={() => setRemove(null)} onConfirm={async () => (await run(() => del(`/instances/${id}/jobs/${remove.id}`), "Deleted")) && reload()} /> : null}
    </div>
  );
}

function JobModal({ job, rust, onClose, onDone }: { job: any; rust: boolean; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const isNew = !job.id;
  const [kind, setKind] = useState(job.kind ?? "restart");
  const [name, setName] = useState(job.name ?? "");
  const [cron, setCron] = useState(job.cron ?? "0 4 * * *");
  const [params, setParams] = useState<any>(job.params ?? {});
  const { busy, run } = useAction();
  const p = (k: string, v: any) => setParams((x: any) => ({ ...x, [k]: v }));
  return (
    <Modal
      title={isNew ? "New scheduled job" : `Edit ${job.name}`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={busy}
            onClick={async () => {
              const body = { kind, name: name || KINDS[kind], cron, params };
              const r = await run(() => (isNew ? post(`/instances/${id}/jobs`, body) : patch(`/instances/${id}/jobs/${job.id}`, body)), "Saved");
              if (r) {
                onDone();
                onClose();
              }
            }}
          >
            Save
          </Button>
        </>
      }
    >
      <div className="stack">
        <div className="grid cols-2">
          <Field label="Type">
            <select className="input" value={kind} onChange={(e) => setKind(e.target.value)} disabled={!isNew}>
              {Object.entries(KINDS)
                .filter(([k]) => k !== "pregen" || rust)
                .map(([k, l]) => (
                  <option key={k} value={k}>
                    {l}
                  </option>
                ))}
            </select>
          </Field>
          <Field label="Name">
            <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder={KINDS[kind]} maxLength={64} />
          </Field>
        </div>
        <Field label="Cron expression" hint="min hour day-of-month month day-of-week (optionally a leading seconds field)">
          <input className="input mono" value={cron} onChange={(e) => setCron(e.target.value)} />
        </Field>
        <div className="row" style={{ gap: 6 }}>
          {PRESETS.map(([c, l]) => (
            <Button key={c} size="sm" variant="ghost" onClick={() => setCron(c)}>
              {l}
            </Button>
          ))}
        </div>
        {kind === "command" ? (
          <Field label="Console command (without /)">
            <input className="input mono" value={params.command ?? ""} onChange={(e) => p("command", e.target.value)} />
          </Field>
        ) : null}
        {kind === "message" ? (
          <Field label="Message">
            <input className="input" value={params.message ?? ""} onChange={(e) => p("message", e.target.value)} />
          </Field>
        ) : null}
        {kind === "restart" ? (
          <div className="grid cols-2">
            <Field label="Warning message (optional)" hint="Broadcast before restarting">
              <input className="input" value={params.warn_message ?? ""} onChange={(e) => p("warn_message", e.target.value || undefined)} />
            </Field>
            <Field label="Warn seconds before">
              <input className="input num" type="number" value={params.warn_seconds ?? 10} onChange={(e) => p("warn_seconds", +e.target.value)} />
            </Field>
          </div>
        ) : null}
        {kind === "backup" ? (
          <Field label="Scope">
            <select className="input" value={params.scope ?? ""} onChange={(e) => p("scope", e.target.value || undefined)}>
              <option value="">Instance default</option>
              <option value="world">Active world</option>
              <option value="full">Whole instance</option>
            </select>
          </Field>
        ) : null}
        {kind === "pregen" ? (
          <div className="grid cols-2">
            <Field label="Dimension">
              <input className="input mono" value={params.dimension ?? "minecraft:overworld"} onChange={(e) => p("dimension", e.target.value)} />
            </Field>
            <Field label="Radius (chunks)">
              <input className="input num" type="number" value={params.radius_chunks ?? 32} onChange={(e) => p("radius_chunks", +e.target.value)} />
            </Field>
          </div>
        ) : null}
        {kind === "start" || kind === "stop" ? <Notice kind="info">Combine start/stop jobs to run a server only during certain hours.</Notice> : null}
      </div>
    </Modal>
  );
}
