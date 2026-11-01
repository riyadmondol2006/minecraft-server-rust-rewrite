import { useEffect, useState } from "react";
import { fmtAgo, fmtBytes, fmtDuration, fmtNum, get, live } from "../api";
import { useSession, type InstanceSummary } from "../App";
import { TimeChart, PALETTE } from "../components/Chart";
import { Badge, Button, Card, Empty, KindBadge, Meter, Notice, Seg, Stat, StatusPill, navigate, useLoad } from "../components/ui";

export function Dashboard() {
  const s = useSession();
  const [host] = useLoad(() => get("/host"), [], 15000);
  const [latest, setLatest] = useState<any>(null);
  const [range, setRange] = useState("3600");
  const [series, reloadSeries] = useLoad(() => get(`/host/metrics?range=${range}&points=600`), [range], 30000);
  const [alerts] = useLoad(() => get<any[]>("/alerts?limit=6"), [s.unacked]);

  useEffect(() => live.on((e) => e.kind === "host" && setLatest(e.data)), []);
  useEffect(() => reloadSeries(), [reloadSeries]);
  const h = latest ?? host?.latest ?? {};
  const mem = host?.memory;
  const disk = host?.disks?.[0];
  const running = s.instances.filter((i) => i.status === "running").length;

  return (
    <div className="page">
      <div className="page-head">
        <div className="grow">
          <h1>Overview</h1>
          <div className="sub">
            {s.instances.length} instance{s.instances.length === 1 ? "" : "s"} · {running} running · host {host?.hostname ?? "…"} · {host?.cpus ?? "?"} CPUs · up {fmtDuration(host?.uptime_s)}
          </div>
        </div>
        {s.isAdmin ? (
          <Button variant="primary" onClick={() => navigate("/instances/new")}>
            New instance
          </Button>
        ) : null}
      </div>

      {s.me.capabilities?.notes?.length ? (
        <div className="stack" style={{ marginBottom: 14 }}>
          {s.me.capabilities.notes.map((n) => (
            <Notice kind="warn" key={n}>
              {n}
            </Notice>
          ))}
        </div>
      ) : null}

      <div className="grid cols-4" style={{ marginBottom: 14 }}>
        <Stat label="Host CPU" value={fmtNum(h.cpu_pct)} unit="%" foot={`load ${host?.loadavg?.map((x: number) => x.toFixed(2)).join(" ") ?? "—"}`} tone={h.cpu_pct > 90 ? "bad" : h.cpu_pct > 70 ? "warn" : undefined}>
          <Meter value={(h.cpu_pct ?? 0) / 100} tone={h.cpu_pct > 90 ? "bad" : h.cpu_pct > 70 ? "warn" : "ok"} />
        </Stat>
        <Stat label="Memory" value={fmtBytes(h.mem_used_bytes)} foot={`of ${fmtBytes(mem?.total_bytes)} · ${fmtBytes(mem?.available_bytes)} available`}>
          <Meter value={h.mem_used_bytes / (mem?.total_bytes || 1)} tone={h.mem_used_bytes / (mem?.total_bytes || 1) > 0.9 ? "bad" : "ok"} />
        </Stat>
        <Stat label="Disk (panel data)" value={fmtBytes(disk?.available_bytes)} unit="free" foot={disk ? `of ${fmtBytes(disk.total_bytes)} · ${disk.path}` : "—"}>
          <Meter value={disk ? 1 - disk.available_bytes / disk.total_bytes : 0} tone={disk && disk.available_bytes / disk.total_bytes < 0.1 ? "bad" : "ok"} />
        </Stat>
        <Stat label="Network (host)" value={fmtBytes(h.net_rx_bps)} unit="/s in" foot={`${fmtBytes(h.net_tx_bps)}/s out · host-wide, not per server`} title={host?.network_note} />
      </div>

      <div className="grid cols-2" style={{ marginBottom: 14, alignItems: "start" }}>
        <Card
          title="Host load"
          actions={
            <Seg
              value={range}
              onChange={setRange}
              label="Range"
              options={[
                { value: "3600", label: "1h" },
                { value: "21600", label: "6h" },
                { value: "86400", label: "24h" },
                { value: "604800", label: "7d" },
              ]}
            />
          }
        >
          {series?.ts?.length ? (
            <TimeChart
              ts={series.ts}
              data={{ cpu: series.series.cpu_pct, mem: (series.series.mem_used_bytes ?? []).map((v: number | null, i: number) => (v == null ? null : (v / (series.series.mem_total_bytes?.[i] || 1)) * 100)) }}
              series={[
                { key: "cpu", label: "CPU %", color: PALETTE.accent, fill: true },
                { key: "mem", label: "Memory %", color: PALETTE.info },
              ]}
              yMin={0}
              yMax={100}
            />
          ) : (
            <Empty title="Collecting samples…">Host metrics are sampled every few seconds.</Empty>
          )}
        </Card>
        <Card title="Recent alerts" actions={<Button size="sm" variant="ghost" onClick={() => navigate("/alerts")}>All alerts</Button>} pad={false}>
          {alerts?.length ? (
            <div>
              {alerts.map((a) => (
                <div key={a.id} className="row" style={{ padding: "9px 18px", borderBottom: "1px solid var(--line)" }}>
                  <Badge kind={a.severity === "critical" ? "bad" : a.severity === "warning" ? "warn" : "info"}>{a.kind}</Badge>
                  <span className="ellipsis" style={{ flex: 1, minWidth: 0 }}>
                    {a.message}
                  </span>
                  <span className="muted small nowrap">{fmtAgo(a.ts)}</span>
                </div>
              ))}
            </div>
          ) : (
            <Empty title="No alerts">Crashes, low TPS, high memory and low disk show up here.</Empty>
          )}
        </Card>
      </div>

      <h3 style={{ margin: "22px 0 10px" }}>Instances</h3>
      {s.instances.length === 0 ? (
        <Card>
          <Empty title="No instances yet">
            {s.isAdmin ? (
              <div style={{ marginTop: 10 }}>
                <Button variant="primary" onClick={() => navigate("/instances/new")}>
                  Create your first instance
                </Button>
              </div>
            ) : (
              "Ask an administrator to grant you access to an instance."
            )}
          </Empty>
        </Card>
      ) : (
        <div className="grid auto">
          {s.instances.map((i) => (
            <InstanceCard key={i.id} i={i} />
          ))}
        </div>
      )}
    </div>
  );
}

function InstanceCard({ i }: { i: InstanceSummary }) {
  const sm = i.sample ?? {};
  const g = i.game ?? {};
  const tps = sm.tps ?? g.tps;
  const alive = i.status === "running";
  return (
    <div className="card inst-card" role="link" tabIndex={0} onClick={() => navigate(`/instances/${i.id}`)} onKeyDown={(e) => e.key === "Enter" && navigate(`/instances/${i.id}`)}>
      <div className="top">
        <KindBadge kind={i.kind} />
        <span className="name ellipsis">{i.name}</span>
        <span className="spacer" />
        <StatusPill status={i.status} />
      </div>
      <div className="kv">
        <div>
          <span>TPS</span>
          <span className={tps != null && tps < 15 ? "lose" : ""}>{alive ? fmtNum(tps, 1) : "—"}</span>
        </div>
        <div>
          <span>Players</span>
          <span>{alive ? fmtNum(sm.players ?? g.players, 0) : "—"}</span>
        </div>
        <div>
          <span>MSPT</span>
          <span>{alive ? fmtNum(sm.mspt_avg ?? g.mspt_avg, 1) : "—"}</span>
        </div>
        <div>
          <span>CPU</span>
          <span>{alive ? `${fmtNum(sm.cpu_pct, 0)}%` : "—"}</span>
        </div>
        <div>
          <span>Memory</span>
          <span>{alive ? fmtBytes(sm.rss_bytes, 0) : "—"}</span>
        </div>
        <div>
          <span>Uptime</span>
          <span>{alive && i.started_at ? fmtDuration(Date.now() / 1000 - i.started_at) : "—"}</span>
        </div>
      </div>
      {i.last_error ? <div className="small lose ellipsis">{i.last_error}</div> : null}
      {i.status === "backoff" && i.next_restart_at ? <div className="small muted">Restarting {fmtAgo(i.next_restart_at)}</div> : null}
    </div>
  );
}
