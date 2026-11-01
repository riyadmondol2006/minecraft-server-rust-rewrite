import { useState } from "react";
import { del, get, patch, post, put } from "../api";
import { useSession } from "../App";
import { Badge, Button, Card, Confirm, Empty, Field, Modal, Notice, Switch, useAction, useLoad, useToast } from "../components/ui";

const EVENTS = ["crash", "tps_low", "memory_high", "disk_low", "player_join", "player_leave", "job_failed", "backup_failed"];

export function PanelSettingsPage() {
  const s = useSession();
  const [settings, reload] = useLoad<any>(() => get("/settings"), []);
  const [hooks, reloadHooks] = useLoad<any[]>(() => get("/webhooks"), []);
  const [edit, setEdit] = useState<any>(null);
  const [remove, setRemove] = useState<any>(null);
  const { busy, run } = useAction();
  const toast = useToast();
  if (!s.isAdmin) return <div className="page"><Notice kind="warn">Admins only.</Notice></div>;
  return (
    <div className="page">
      <div className="page-head">
        <div className="grow">
          <h1>Panel settings</h1>
          <div className="sub">Listener and TLS settings live in <code>panel.toml</code> in the data directory (restart the panel after editing).</div>
        </div>
      </div>
      <div className="grid cols-2" style={{ alignItems: "start" }}>
        <Card title="Security policy">
          <div className="stack">
            <label className="check">
              <Switch
                checked={!!settings?.require_2fa}
                disabled={busy}
                label="Require 2FA"
                onChange={async (v) => {
                  if (await run(() => put("/settings", { require_2fa: v }), v ? "2FA is now required for all users" : "2FA requirement removed")) reload();
                }}
              />
              Require two-factor authentication for every user
            </label>
            <div className="muted small">Users without 2FA can only reach their account page until they enable it. You must enable 2FA on your own account first.</div>
          </div>
        </Card>
        <Card title="Listener (read-only)">
          <div className="grid cols-2 small">
            <div>
              <div className="stat-label">Bind</div>
              <div className="mono">{settings?.bind}</div>
            </div>
            <div>
              <div className="stat-label">TLS</div>
              <div className="mono">{settings?.tls}</div>
            </div>
            <div>
              <div className="stat-label">Management ports</div>
              <div className="mono">{settings?.rpc_port_range?.join("–")}</div>
            </div>
            <div>
              <div className="stat-label">Upload limits</div>
              <div className="mono">
                {settings?.max_upload_mb} MB files · {settings?.max_world_import_mb} MB worlds
              </div>
            </div>
            <div>
              <div className="stat-label">Instances directory</div>
              <div className="mono ellipsis">{settings?.instances_dir}</div>
            </div>
            <div>
              <div className="stat-label">Benchmark results</div>
              <div className="mono ellipsis">{settings?.bench_dir}</div>
            </div>
          </div>
        </Card>
      </div>
      <div style={{ marginTop: 14 }}>
        <Card title="Webhooks" actions={<Button size="sm" variant="primary" onClick={() => setEdit({})}>Add webhook</Button>} pad={false}>
          {hooks?.length ? (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Type</th>
                    <th>URL</th>
                    <th>Events</th>
                    <th>Last delivery</th>
                    <th>Enabled</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {hooks.map((h) => (
                    <tr key={h.id}>
                      <td>{h.name}</td>
                      <td>
                        <Badge>{h.kind}</Badge>
                      </td>
                      <td className="mono small">{h.url}</td>
                      <td className="small">{h.events.join(", ")}</td>
                      <td className="small muted">{h.last_status ?? "—"}</td>
                      <td>
                        <Switch checked={h.enabled} label={`Enable ${h.name}`} onChange={async (v) => (await run(() => patch(`/webhooks/${h.id}`, { enabled: v }))) && reloadHooks()} />
                      </td>
                      <td className="actions">
                        <div className="row end" style={{ gap: 4 }}>
                          <Button
                            size="sm"
                            variant="ghost"
                            busy={busy}
                            onClick={async () => {
                              const r = await run(() => post(`/webhooks/${h.id}/test`));
                              if (r) toast(r.status.startsWith("error") ? "bad" : "ok", `Test: ${r.status}`);
                              reloadHooks();
                            }}
                          >
                            Test
                          </Button>
                          <Button size="sm" variant="ghost" onClick={() => setEdit(h)}>
                            Edit
                          </Button>
                          <Button size="sm" variant="ghost" onClick={() => setRemove(h)}>
                            Delete
                          </Button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <Empty title="No webhooks">Deliver alerts to Discord or any HTTP endpoint (JSON POST).</Empty>
          )}
        </Card>
      </div>
      {edit ? <WebhookModal hook={edit} onClose={() => setEdit(null)} onDone={reloadHooks} /> : null}
      {remove ? <Confirm title={`Delete webhook ${remove.name}?`} danger confirmLabel="Delete" onClose={() => setRemove(null)} onConfirm={async () => (await run(() => del(`/webhooks/${remove.id}`), "Deleted")) && reloadHooks()} /> : null}
    </div>
  );
}

function WebhookModal({ hook, onClose, onDone }: { hook: any; onClose: () => void; onDone: () => void }) {
  const isNew = !hook.id;
  const [name, setName] = useState(hook.name ?? "");
  const [url, setUrl] = useState("");
  const [kind, setKind] = useState(hook.kind ?? "discord");
  const [events, setEvents] = useState<string[]>(hook.events ?? ["*"]);
  const { busy, run } = useAction();
  const all = events.includes("*");
  return (
    <Modal
      title={isNew ? "Add webhook" : `Edit ${hook.name}`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={busy}
            disabled={isNew && !url}
            onClick={async () => {
              const body: any = { name, kind, events };
              if (url) body.url = url;
              if (await run(() => (isNew ? post("/webhooks", body) : patch(`/webhooks/${hook.id}`, body)), "Saved")) {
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
        <Field label="Name">
          <input className="input" value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field label="Type">
          <select className="input" value={kind} onChange={(e) => setKind(e.target.value)}>
            <option value="discord">Discord webhook</option>
            <option value="generic">Generic JSON POST</option>
          </select>
        </Field>
        <Field label={isNew ? "URL" : "URL (leave empty to keep the current one)"} hint="Stored on the server; shown redacted afterwards.">
          <input className="input mono" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://discord.com/api/webhooks/…" />
        </Field>
        <div className="field">
          <span className="label">Events</span>
          <label className="check">
            <input type="checkbox" checked={all} onChange={(e) => setEvents(e.target.checked ? ["*"] : [])} /> All events
          </label>
          {!all ? (
            <div className="grid cols-2">
              {EVENTS.map((ev) => (
                <label key={ev} className="check small">
                  <input type="checkbox" checked={events.includes(ev)} onChange={(e) => setEvents(e.target.checked ? [...events, ev] : events.filter((x) => x !== ev))} /> {ev}
                </label>
              ))}
            </div>
          ) : null}
        </div>
      </div>
    </Modal>
  );
}
