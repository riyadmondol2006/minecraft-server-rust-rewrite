import { useState } from "react";
import { enc, fmtTime, get } from "../api";
import { useSession } from "../App";
import { Badge, Button, Card, Empty, Link, Modal, useLoad } from "../components/ui";

export function AuditPage() {
  const s = useSession();
  const [action, setAction] = useState("");
  const [user, setUser] = useState("");
  const [before, setBefore] = useState<number | null>(null);
  const qs = `limit=100${action ? `&action=${enc(action)}` : ""}${user ? `&user=${enc(user)}` : ""}${before ? `&before=${before}` : ""}`;
  const [rows] = useLoad<any[]>(() => get(`/audit?${qs}`), [qs]);
  const [detail, setDetail] = useState<any>(null);
  return (
    <div className="page">
      <div className="page-head">
        <div className="grow">
          <h1>{s.isAdmin ? "Audit log" : "My activity"}</h1>
          <div className="sub">Every mutating action, login and failure is recorded with user, IP and outcome. Secrets are redacted.</div>
        </div>
      </div>
      <div className="row" style={{ marginBottom: 12 }}>
        <input className="input" style={{ maxWidth: 240 }} placeholder="Action prefix, e.g. instance." value={action} onChange={(e) => (setBefore(null), setAction(e.target.value))} aria-label="Filter by action" />
        {s.isAdmin ? <input className="input" style={{ maxWidth: 200 }} placeholder="Username" value={user} onChange={(e) => (setBefore(null), setUser(e.target.value))} aria-label="Filter by user" /> : null}
      </div>
      <Card pad={false}>
        {rows?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Time</th>
                  <th>User</th>
                  <th>IP</th>
                  <th>Action</th>
                  <th>Instance</th>
                  <th>Target</th>
                  <th>Result</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((r) => (
                  <tr key={r.id} onClick={() => setDetail(r)} style={{ cursor: "pointer" }}>
                    <td className="small nowrap">{fmtTime(r.ts)}</td>
                    <td>{r.username}</td>
                    <td className="mono small">{r.ip}</td>
                    <td className="mono small">{r.action}</td>
                    <td>{r.instance_id ? <Link to={`/instances/${r.instance_id}`}>{r.instance_id}</Link> : <span className="muted">—</span>}</td>
                    <td className="small ellipsis" style={{ maxWidth: 260 }}>
                      {r.target}
                    </td>
                    <td>{r.success ? <Badge kind="ok">ok</Badge> : <Badge kind="bad">failed</Badge>}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No entries" />
        )}
        <div className="card-foot">
          {before ? (
            <Button size="sm" variant="ghost" onClick={() => setBefore(null)}>
              Newest
            </Button>
          ) : null}
          <Button size="sm" disabled={!rows || rows.length < 100} onClick={() => rows && setBefore(rows[rows.length - 1].id)}>
            Older
          </Button>
        </div>
      </Card>
      {detail ? (
        <Modal title={detail.action} onClose={() => setDetail(null)} footer={<Button onClick={() => setDetail(null)}>Close</Button>}>
          <pre className="diff" style={{ padding: 12 }}>
            {JSON.stringify(detail, null, 2)}
          </pre>
        </Modal>
      ) : null}
    </div>
  );
}
