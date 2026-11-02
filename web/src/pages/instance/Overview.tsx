import { useEffect, useState, type ReactNode } from "react";
import { fmtBytes, fmtNum, get, live, post } from "../../api";
import { TimeChart, PALETTE } from "../../components/Chart";
import { Badge, Button, Card, Empty, Field, Stat, Unsupported, useAction } from "../../components/ui";
import { useInst } from "../Instance";

type Series = { ts: number[]; series: Record<string, (number | null)[]> };

/** Metrics for the last `range` seconds, extended live from WebSocket samples. */
export function useLiveSeries(id: string, range: number): Series {
  const [s, setS] = useState<Series>({ ts: [], series: {} });
  useEffect(() => {
    let alive = true;
    get(`/instances/${id}/metrics?range=${range}&points=800`).then((r) => alive && setS({ ts: r.ts, series: r.series }));
    const off = live.on((e) => {
      if (e.instance !== id || e.kind !== "metrics") return;
      const t = Math.floor((e.ts ?? Date.now()) / 1000);
      setS((cur) => {
        const keys = new Set([...Object.keys(cur.series), ...Object.keys(e.data)]);
        const series: Record<string, (number | null)[]> = {};
        const cut = cur.ts.findIndex((x) => x >= t - range);
        const start = cut < 0 ? cur.ts.length : cut;
        keys.forEach((k) => {
          const col = (cur.series[k] ?? cur.ts.map(() => null)).slice(start);
          col.push(typeof e.data[k] === "number" ? e.data[k] : null);
          series[k] = col;
        });
        return { ts: [...cur.ts.slice(start), t], series };
      });
    });
    return () => {
      alive = false;
      off();
    };
  }, [id, range]);
  return s;
}

type JoinInfo = { port: number; server_ip: string | null; this_machine: string; local: string[]; public: { address: string | null; error: string | null } };

function CopyAddr({ addr }: { addr: string }) {
  const [done, setDone] = useState(false);
  return (
    <span className="row" style={{ gap: 8, alignItems: "center" }}>
      <code style={{ fontSize: "1.05em", userSelect: "all" }}>{addr}</code>
      <Button
        size="sm"
        onClick={() => {
          navigator.clipboard?.writeText(addr).then(() => {
            setDone(true);
            setTimeout(() => setDone(false), 1500);
          });
        }}
      >
        {done ? "Copied" : "Copy"}
      </Button>
    </span>
  );
}

/** Where players connect: Multiplayer → Add Server / Direct Connection. */
function JoinCard({ id, running }: { id: string; running: boolean }) {
  const [j, setJ] = useState<JoinInfo | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    get(`/instances/${id}/join`)
      .then((r) => alive && setJ(r))
      .catch((e) => alive && setErr(String(e?.message ?? e)));
    return () => {
      alive = false;
    };
  }, [id]);
  const row = (label: string, hint: string, body: ReactNode) => (
    <div className="row" style={{ justifyContent: "space-between", flexWrap: "wrap", gap: 8, padding: "6px 0" }}>
      <div>
        <strong>{label}</strong>
        <div className="muted small">{hint}</div>
      </div>
      <div>{body}</div>
    </div>
  );
  return (
    <Card title="Join address" actions={running ? <Badge kind="ok">online</Badge> : <Badge>server stopped</Badge>}>
      {err ? (
        <div className="muted small">Could not load the join address: {err}</div>
      ) : !j ? (
        <div className="muted small">Loading…</div>
      ) : (
        <div className="stack" style={{ gap: 0 }}>
          {row("This computer", "Minecraft running on the same machine as the server", <CopyAddr addr={j.this_machine} />)}
          {row(
            "Local network",
            "Players on the same Wi-Fi / LAN",
            j.local.length ? (
              <span className="stack" style={{ gap: 4, alignItems: "flex-end" }}>
                {j.local.map((a) => (
                  <CopyAddr key={a} addr={a} />
                ))}
              </span>
            ) : (
              <span className="muted small">{j.server_ip ? `bound to ${j.server_ip} only` : "no network interface found"}</span>
            ),
          )}
          {row(
            "Internet",
            `Players anywhere — needs TCP port ${j.port} open in your firewall / port-forwarded on your router`,
            j.public.address ? <CopyAddr addr={j.public.address} /> : <span className="muted small">unknown ({j.public.error})</span>,
          )}
          <div className="muted small" style={{ paddingTop: 6 }}>
            In Minecraft: Multiplayer → Add Server (or Direct Connection) → paste the address.{j.port === 25565 ? " Port 25565 is the default, so it is left out." : ""}
          </div>
        </div>
      )}
    </Card>
  );
}

export function Overview() {
  const { d, id, can } = useInst();
  const sm = d.sample ?? {};
  const g = d.game ?? {};
  const running = d.status === "running";
  const series = useLiveSeries(id, 1800);
  const rust = d.kind === "rust";
  const ext = d.features?.extended_metrics;
  const tps = sm.tps ?? g.tps;
  const tpsTone = tps == null ? undefined : tps < 15 ? "bad" : tps < 19 ? "warn" : "good";
  const dims = g.loaded_chunks && typeof g.loaded_chunks === "object" ? Object.entries(g.loaded_chunks) : [];

  return (
    <div className="stack">
      <JoinCard id={id} running={running} />
      <div className="grid cols-4">
        <Stat label="TPS" value={running ? fmtNum(tps, 2) : "—"} tone={running ? tpsTone : undefined} foot={running ? (g.source ? `source: ${g.source}` : "waiting for first measurement") : "server not running"} />
        <Stat label="MSPT avg / p95" value={running ? `${fmtNum(sm.mspt_avg ?? g.mspt_avg, 1)}` : "—"} unit={running ? `/ ${fmtNum(sm.mspt_p95 ?? g.mspt_p95, 1)} ms` : undefined} foot={g.mspt_p99 != null && running ? `p99 ${fmtNum(g.mspt_p99, 1)} ms` : "tick duration"} />
        <Stat label="Players" value={running ? fmtNum(sm.players ?? g.players, 0) : "—"} foot="via management protocol" />
        <Stat label="CPU" value={running ? fmtNum(sm.cpu_pct, 0) : "—"} unit={running ? "%" : undefined} foot={`${sm.threads ?? "—"} threads · 100% = one core`} />
        <Stat label="Memory (RSS)" value={running ? fmtBytes(sm.rss_bytes) : "—"} foot={d.kind === "java" ? `heap -Xmx ${d.config?.xmx_mb} MB` : d.config?.memory_limit_mb ? `limit ${d.config.memory_limit_mb} MB` : "resident set size"} />
        <Stat label="Disk" value={fmtBytes(sm.disk_bytes)} foot={`instance dir · ${fmtBytes(sm.disk_free_bytes)} free`} />
        <Stat label="Disk I/O" value={running ? fmtBytes(sm.io_write_bps) : "—"} unit={running ? "/s w" : undefined} foot={running ? `${fmtBytes(sm.io_read_bps)}/s read` : "process read/write"} />
        {rust && ext?.supported !== false ? (
          <Stat label="Loaded chunks" value={running ? fmtNum(sm.chunks, 0) : "—"} foot={dims.length ? dims.map(([k, v]) => `${k.replace("minecraft:", "")} ${v}`).join(" · ") : "from mcrs:metrics"} />
        ) : (
          <Stat label="Loaded chunks" value="n/a" foot={ext?.reason ?? "not supported by the official server"} />
        )}
      </div>

      {rust && (
        <div className="muted small">
          mcrs binary: <code>{d.resolved_binary ?? d.config?.binary ?? "—"}</code> · vanilla data: <code>{d.resolved_vanilla ?? "not set (mcrs falls back to $MCRS_VANILLA)"}</code>
        </div>
      )}

      {rust ? (
        ext?.supported === false ? (
          <Unsupported title="Extended metrics unavailable" reason={ext.reason} />
        ) : (
          <div className="grid cols-4">
            <Stat label="Entities" value={running ? fmtNum(g.entities, 0) : "—"} foot="mcrs:metrics" />
            <Stat label="Chunk generation" value={running ? fmtNum(g.chunk_gen?.per_second, 1) : "—"} unit="/s" foot={g.chunk_gen ? `${fmtNum(g.chunk_gen.queued, 0)} queued · ${fmtNum(g.chunk_gen.completed_total, 0)} total` : "—"} />
            <Stat label="Network in" value={running ? fmtBytes(g.net?.bytes_in_per_sec) : "—"} unit="/s" foot="server-reported" />
            <Stat label="Network out" value={running ? fmtBytes(g.net?.bytes_out_per_sec) : "—"} unit="/s" foot="server-reported" />
          </div>
        )
      ) : (
        <div className="muted small">
          Entities, chunk-generation rate and per-server network traffic are <strong>not supported by the official server</strong> (no management method exposes them). TPS/MSPT come from the vanilla <code>tick query</code> command
          {d.config?.tps_probe_secs ? `, polled every ${d.config.tps_probe_secs}s` : " (probe disabled in settings)"}.
        </div>
      )}

      <div className="grid cols-2">
        <Card title="TPS & MSPT (30 min)" pad={false}>
          <div className="chart-card">
            {series.ts.length > 1 ? (
              <TimeChart
                ts={series.ts}
                data={series.series}
                series={[
                  { key: "tps", label: "TPS", color: PALETTE.ok },
                  { key: "mspt_avg", label: "MSPT", color: PALETTE.accent },
                  { key: "mspt_p95", label: "MSPT p95", color: PALETTE.warn },
                ]}
                yMin={0}
              />
            ) : (
              <Empty title="No samples yet">Samples are recorded while the server runs.</Empty>
            )}
          </div>
        </Card>
        <Card title="CPU & memory (30 min)" pad={false}>
          <div className="chart-card">
            {series.ts.length > 1 ? (
              <TimeChart
                ts={series.ts}
                data={{ ...series.series, rss_mb: (series.series.rss_bytes ?? []).map((v) => (v == null ? null : v / 1048576)) }}
                series={[
                  { key: "cpu_pct", label: "CPU %", color: PALETTE.accent, fill: true },
                  { key: "rss_mb", label: "RSS MiB", color: PALETTE.info },
                ]}
                yMin={0}
              />
            ) : (
              <Empty title="No samples yet" />
            )}
          </div>
        </Card>
      </div>

      {can("operator") ? <Broadcast /> : null}
    </div>
  );
}

function Broadcast() {
  const { id, d } = useInst();
  const [msg, setMsg] = useState("");
  const { busy, run } = useAction();
  const disabled = d.status !== "running" || d.rpc !== "connected";
  return (
    <Card title="Broadcast message">
      <form
        className="row"
        onSubmit={async (e) => {
          e.preventDefault();
          if (await run(() => post(`/instances/${id}/message`, { message: msg }), "Message sent")) setMsg("");
        }}
      >
        <div style={{ flex: 1, minWidth: 220 }}>
          <Field label="System message to all players" hint={disabled ? "Needs a running server with a management connection." : "Sent with minecraft:server/system_message."}>
            <input className="input" value={msg} onChange={(e) => setMsg(e.target.value)} maxLength={1000} disabled={disabled} />
          </Field>
        </div>
        <Button type="submit" busy={busy} disabled={disabled || !msg}>
          Send
        </Button>
      </form>
    </Card>
  );
}
