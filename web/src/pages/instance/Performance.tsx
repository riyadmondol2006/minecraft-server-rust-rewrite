// Performance advisor (feature D): read-only bottleneck detection and recommendations.
// Data: GET /instances/{id}/performance (advisor analysis + mcrs:perf/report on mcrs).
import { useEffect, useState } from "react";
import { ApiError, fmtBytes, fmtNum, get } from "../../api";
import { Badge, Card, Empty, Meter, Notice, Stat } from "../../components/ui";
import { useInst } from "../Instance";

const sevKind = (s: string) => (s === "critical" ? "bad" : s === "warning" ? "warn" : "info");
const ms = (v: any) => (typeof v === "number" ? `${v.toFixed(v >= 10 ? 1 : 2)} ms` : "–");
const short = (t?: string) => (t ?? "").replace(/^minecraft:/, "");

export function PerformanceTab() {
  const { id, d } = useInst();
  const [r, setR] = useState<any>(null);
  const [err, setErr] = useState<string | null>(null);
  const running = d.status === "running";

  useEffect(() => {
    let stop = false;
    const load = () =>
      get(`/instances/${id}/performance`)
        .then((x) => {
          if (!stop) {
            setR(x);
            setErr(null);
          }
        })
        .catch((e: ApiError) => !stop && setErr(e.message));
    load();
    const t = window.setInterval(load, running ? 10000 : 30000);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, [id, running]);

  if (err) return <Notice kind="bad">{err}</Notice>;
  if (!r) return <Empty title="Analysing…">Sampling host CPU and asking the server for its performance report.</Empty>;

  const a = r.analysis ?? {};
  const p = r.perf;
  const status = a.status as string;
  return (
    <div className="stack">
      <div className="row">
        <Badge kind={status === "critical" ? "bad" : status === "warning" ? "warn" : status === "ok" ? "ok" : ""}>{status}</Badge>
        <strong>{a.summary}</strong>
        <span className="muted small">read-only: the advisor never changes settings</span>
        <span className="row end" />
        <a className="btn sm ghost" href={`/api/v1/instances/${id}/performance/report?format=md`} download>
          Download report (Markdown)
        </a>
        <a className="btn sm ghost" href={`/api/v1/instances/${id}/performance/report?format=json`} download>
          JSON
        </a>
      </div>

      <div className="grid cols-4">
        <Stat label="TPS" value={fmtNum(p?.tps ?? r.java_tick?.tps ?? r.sample?.tps, 2)} tone={(p?.tps ?? r.java_tick?.tps ?? 20) < 19 ? "bad" : "good"} />
        <Stat label="MSPT (1 min avg)" value={fmtNum(p?.tick?.mspt?.avg_1m ?? r.java_tick?.mspt_avg ?? r.sample?.mspt_avg, 1)} unit="ms" foot={p ? `max ${ms(p.tick?.mspt?.max_1m)} · 5 min ${ms(p.tick?.mspt?.avg_5m)}` : r.java_tick ? "from tick query" : undefined} />
        <Stat label="Process CPU" value={fmtNum(r.sample?.cpu_pct, 0)} unit="%" foot={r.host?.cpu_measured ? `host ${fmtNum(r.host.busy_pct, 0)} % · steal ${fmtNum(r.host.steal_pct, 1)} % · iowait ${fmtNum(r.host.iowait_pct, 1)} %` : "host CPU unavailable"} />
        <Stat label="Memory (RSS)" value={fmtBytes(r.sample?.rss_bytes)} foot={r.memory_limit?.bytes ? `limit ${fmtBytes(r.memory_limit.bytes)} (${r.memory_limit.source})` : "no memory limit configured"} />
      </div>

      <Card title="Bottlenecks">
        {(a.bottlenecks ?? []).length === 0 ? (
          <p className="muted">None detected with the available measurements.</p>
        ) : (
          <div className="stack">
            {a.bottlenecks.map((b: any, i: number) => (
              <div key={i}>
                <div className="row">
                  <Badge kind={sevKind(b.severity)}>{b.severity}</Badge>
                  <Badge>{b.area}</Badge>
                  <strong>{b.title}</strong>
                </div>
                <ul className="small muted">
                  {(b.evidence ?? []).map((e: string, j: number) => (
                    <li key={j}>{e}</li>
                  ))}
                </ul>
              </div>
            ))}
          </div>
        )}
      </Card>

      <Card title="Recommendations">
        {(a.recommendations ?? []).length === 0 ? (
          <p className="muted">Nothing to change right now.</p>
        ) : (
          <div className="stack">
            {a.recommendations.map((x: any) => (
              <div key={x.id}>
                <div className="row">
                  <Badge kind={sevKind(x.severity)}>{x.severity}</Badge>
                  <strong>{x.title}</strong>
                </div>
                <p className="small">
                  <b>Why:</b> {x.explanation}
                </p>
                <p className="small">
                  <b>Expected effect:</b> {x.expected_effect}
                </p>
                {x.change?.key ? (
                  <p className="small muted">
                    How: set <code>{x.change.key}</code> in {x.change.file} from <code>{String(x.change.current)}</code> to <code>{String(x.change.proposed)}</code>
                    {x.change.live ? " (Settings tab; applied live)" : " (needs a restart)"}.
                  </p>
                ) : x.change?.action === "pregen" ? (
                  <p className="small muted">
                    How: Pre-generation tab → {x.change.dimension}, centre chunk {x.change.center_x}, {x.change.center_z} (block {x.change.center_x * 16}, {x.change.center_z * 16}), radius {x.change.radius_chunks} chunks.
                  </p>
                ) : null}
              </div>
            ))}
          </div>
        )}
      </Card>

      {p ? <McrsDetails p={p} /> : null}

      {(a.unavailable ?? []).length ? (
        <Card title="Not available for this instance">
          <ul className="small muted">
            {a.unavailable.map((u: string, i: number) => (
              <li key={i}>{u}</li>
            ))}
          </ul>
        </Card>
      ) : null}
    </div>
  );
}

function McrsDetails({ p }: { p: any }) {
  const phases: any[] = (p.tick?.phases ?? []).filter((x: any) => (x.avg_ms_1m ?? 0) >= 0.01 || (x.max_ms_1m ?? 0) >= 0.5);
  phases.sort((a, b) => (b.avg_ms_1m ?? 0) - (a.avg_ms_1m ?? 0));
  const worst: any[] = p.tick?.slow_ticks?.worst_15m ?? [];
  const hot: any[] = p.entities?.hotspots ?? [];
  const prof: any[] = p.tick?.entity_profile?.by_type ?? [];
  const players: any[] = p.chunks?.per_player ?? [];
  const sumDims = (o: any) => Object.values(o ?? {}).reduce((s: number, v: any) => s + (Number(v) || 0), 0);
  return (
    <>
      <Card title="Tick phases (last minute)" pad={false}>
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Phase</th>
                <th>Avg</th>
                <th>p95</th>
                <th>Max</th>
                <th>5 min</th>
                <th>Share</th>
              </tr>
            </thead>
            <tbody>
              {phases.map((x) => (
                <tr key={x.key} title={x.label}>
                  <td>
                    <code>{x.key}</code> <span className="muted small">{x.label}</span>
                  </td>
                  <td>{ms(x.avg_ms_1m)}</td>
                  <td>{ms(x.p95_ms_1m)}</td>
                  <td>{ms(x.max_ms_1m)}</td>
                  <td>{ms(x.avg_ms_5m)}</td>
                  <td>
                    <Meter value={x.share_1m ?? 0} tone={(x.share_1m ?? 0) > 0.5 ? "bad" : (x.share_1m ?? 0) > 0.25 ? "warn" : ""} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Card>

      <Card title={`Slow ticks (> 50 ms): ${p.tick?.slow_ticks?.last_1m ?? 0} in the last minute, ${p.tick?.slow_ticks?.total ?? 0} since start`} pad={worst.length === 0}>
        {worst.length === 0 ? (
          <p className="muted">No slow tick in the last 15 minutes.</p>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Tick</th>
                  <th>When</th>
                  <th>Total</th>
                  <th>Dominant phase</th>
                  <th>Other phases</th>
                  <th>Entities / chunks (if profiled)</th>
                </tr>
              </thead>
              <tbody>
                {worst.map((w) => (
                  <tr key={w.tick}>
                    <td>{w.tick}</td>
                    <td>{new Date(w.at_ms).toLocaleTimeString()}</td>
                    <td>{ms(w.total_ms)}</td>
                    <td>
                      <code>{w.dominant}</code> {ms(w.dominant_ms)} ({Math.round((w.dominant_share ?? 0) * 100)} %)
                    </td>
                    <td className="small">{(w.phases ?? []).slice(1, 4).map((x: any) => `${x.key} ${ms(x.ms)}`).join(", ")}</td>
                    <td className="small">
                      {w.profiled
                        ? [...(w.top_entity_types ?? []).slice(0, 2).map((t: any) => `${t.count}× ${short(t.type)} ${ms(t.ms)}`), ...(w.top_chunks ?? []).slice(0, 1).map((c: any) => `chunk ${c.chunk_x},${c.chunk_z} ${ms(c.ms)}`)].join(" · ")
                        : `${w.entities} entities (not profiled)`}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>

      <div className="grid cols-2">
        <Card title={`Entity hotspots (${p.entities?.total ?? 0} entities)`} pad={hot.length === 0}>
          {hot.length === 0 ? (
            <p className="muted">No entities.</p>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>Where (block x, z)</th>
                    <th>Entities</th>
                    <th>Mostly</th>
                  </tr>
                </thead>
                <tbody>
                  {hot.map((h, i) => (
                    <tr key={i}>
                      <td>
                        {short(h.dimension)} {h.block_x}, {h.block_z} <span className="muted small">chunk {h.chunk_x},{h.chunk_z}{h.entity_ticking ? "" : " · not ticking"}</span>
                      </td>
                      <td>{h.count}</td>
                      <td className="small">{(h.top_types ?? []).map((t: any) => `${t.count}× ${short(t.type)}`).join(", ")}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
        <Card title="Entity tick cost by type (measured)" pad={prof.length === 0}>
          {prof.length === 0 ? (
            <p className="muted">No profiled entity ticks yet.</p>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>Type</th>
                    <th>Count</th>
                    <th>ms / tick</th>
                    <th>µs each</th>
                    <th>Share</th>
                  </tr>
                </thead>
                <tbody>
                  {prof.slice(0, 10).map((t) => (
                    <tr key={t.type}>
                      <td>{short(t.type)}</td>
                      <td>{t.avg_count}</td>
                      <td>{ms(t.avg_ms)}</td>
                      <td>{t.us_per_entity}</td>
                      <td>
                        <Meter value={t.share ?? 0} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
      </div>

      <Card title={`Players and chunks — ${sumDims(p.chunks?.loaded)} loaded chunks, ${sumDims(p.chunk_gen?.in_flight)} queued for generation/loading, ${fmtNum(p.chunk_gen?.per_second, 0)} generated/s`} pad={players.length === 0}>
        {players.length === 0 ? (
          <p className="muted">Nobody online.</p>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Player</th>
                  <th>Where (chunk)</th>
                  <th>View</th>
                  <th>Loaded in view</th>
                  <th>Waiting to send</th>
                  <th>Outbound backlog</th>
                  <th>Ping</th>
                </tr>
              </thead>
              <tbody>
                {players.map((x) => (
                  <tr key={x.uuid}>
                    <td>{x.name}</td>
                    <td>
                      {short(x.dimension)} {x.chunk_x}, {x.chunk_z}
                    </td>
                    <td>{x.view_distance}</td>
                    <td>
                      {x.loaded_chunks_in_view} / {x.view_area}
                    </td>
                    <td>{x.chunks_waiting_to_send}</td>
                    <td>{fmtBytes(x.outbound_queued_bytes)}</td>
                    <td>{x.ping_ms} ms</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>
      <p className="muted small">
        view-distance {p.config?.view_distance} · simulation-distance {p.config?.simulation_distance} · generation threads {p.config?.threads?.chunk_gen_threads_effective} of {p.config?.cpu_cores} cores · pending saves {(p.io?.pending_chunk_saves ?? 0) + (p.io?.pending_entity_saves ?? 0)} · network out {fmtBytes(p.network?.bytes_out_per_sec)}/s
      </p>
    </>
  );
}
