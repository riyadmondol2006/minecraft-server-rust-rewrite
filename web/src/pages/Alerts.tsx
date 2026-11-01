import { useState } from "react";
import { fmtAgo, fmtTime, get, post } from "../api";
import { useSession } from "../App";
import { Badge, Button, Card, Empty, Link, useAction, useLoad } from "../components/ui";

export function AlertsPage() {
  const s = useSession();
  const [unackedOnly, setUnackedOnly] = useState(false);
  const [alerts, reload] = useLoad<any[]>(() => get(`/alerts?limit=500${unackedOnly ? "&unacked=true" : ""}`), [unackedOnly, s.unacked]);
  const { busy, run } = useAction();
  return (
    <div className="page">
      <div className="page-head">
        <div className="grow">
          <h1>Alerts</h1>
          <div className="sub">Crashes, low TPS, high memory, low disk, failed jobs, player join/leave (opt-in per instance). Webhooks are configured in panel settings.</div>
        </div>
        <label className="check">
          <input type="checkbox" checked={unackedOnly} onChange={(e) => setUnackedOnly(e.target.checked)} /> Unacknowledged only
        </label>
        <Button
          busy={busy}
          onClick={async () => {
            if (await run(() => post("/alerts/ack", { all: true }), "All alerts acknowledged")) {
              s.setUnacked(() => 0);
              reload();
            }
          }}
        >
          Acknowledge all
        </Button>
      </div>
      <Card pad={false}>
        {alerts?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>When</th>
                  <th>Instance</th>
                  <th>Kind</th>
                  <th>Message</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {alerts.map((a) => (
                  <tr key={a.id} style={a.acknowledged ? { opacity: 0.6 } : undefined}>
                    <td className="small nowrap" title={fmtTime(a.ts)}>
                      {fmtAgo(a.ts)}
                    </td>
                    <td>{a.instance ? <Link to={`/instances/${a.instance}`}>{a.instance}</Link> : <span className="muted">panel</span>}</td>
                    <td>
                      <Badge kind={a.severity === "critical" ? "bad" : a.severity === "warning" ? "warn" : "info"}>{a.kind}</Badge>
                    </td>
                    <td>{a.message}</td>
                    <td className="actions">
                      {!a.acknowledged ? (
                        <Button
                          size="sm"
                          variant="ghost"
                          busy={busy}
                          onClick={async () => {
                            if (await run(() => post("/alerts/ack", { ids: [a.id] }))) {
                              s.setUnacked((n) => Math.max(0, n - 1));
                              reload();
                            }
                          }}
                        >
                          Acknowledge
                        </Button>
                      ) : (
                        <span className="muted small">acknowledged</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No alerts" />
        )}
      </Card>
    </div>
  );
}
