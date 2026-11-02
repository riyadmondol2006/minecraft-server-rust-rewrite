import { useEffect, useState } from "react";
import { ApiError, fmtBytes, fmtDuration, fmtNum, get, live, post } from "../../api";
import { Button, Card, Empty, Field, Notice, Unsupported, useAction } from "../../components/ui";
import { useInst } from "../Instance";

// mcrs sends `mcrs:notification/pregen/progress` with positional params (the task object's values in
// key order, see mgmt.rs). Rebuild the object; ignore anything that is not a task.
const PREGEN_KEYS = ["center_x", "center_z", "chunks_per_sec", "dimension", "done", "elapsed_s", "eta_s", "id", "radius_chunks", "state", "total"];
function pregenTask(data: any): any | null {
  let d = data;
  if (Array.isArray(d)) d = d.length === 1 && d[0] && typeof d[0] === "object" ? d[0] : d.length === PREGEN_KEYS.length ? Object.fromEntries(PREGEN_KEYS.map((k, i) => [k, d[i]])) : null;
  return d && typeof d === "object" && d.id != null ? d : null;
}

export function PregenTab() {
  const { id, d, can } = useInst();
  const feature = d.features?.pregen;
  const [tasks, setTasks] = useState<any[] | null>(null);
  const [proc, setProc] = useState<any>(null);
  const [err, setErr] = useState<string | null>(null);
  const [dim, setDim] = useState("minecraft:overworld");
  const [cx, setCx] = useState(0);
  const [cz, setCz] = useState(0);
  const [radius, setRadius] = useState(64);
  const { busy, run } = useAction();
  const running = d.status === "running";

  const load = () =>
    get(`/instances/${id}/pregen`)
      .then((r) => {
        setTasks(Array.isArray(r.tasks) ? r.tasks : r.tasks ? [r.tasks] : []);
        setProc(r.process);
        setErr(null);
      })
      .catch((e: ApiError) => setErr(e.message));

  useEffect(() => {
    if (feature?.supported === false || !running) return;
    load();
    const t = window.setInterval(load, 5000);
    const off = live.on((e) => {
      const d = e.instance === id && e.kind === "pregen" ? pregenTask(e.data) : null;
      if (d) {
        setTasks((cur) => {
          const list = cur ? cur.slice() : [];
          const i = list.findIndex((x) => x.id === d.id);
          if (i >= 0) list[i] = { ...list[i], ...d };
          else list.push(d);
          return list;
        });
      }
    });
    return () => {
      window.clearInterval(t);
      off();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, running, feature?.supported]);

  if (feature?.supported === false) return <Unsupported title="Chunk pre-generation" reason={feature.reason} />;
  if (!running) return <Unsupported title="Chunk pre-generation" reason="Start the server to pre-generate chunks (runs inside mcrs via mcrs:pregen/*)." />;

  const total = (2 * radius + 1) ** 2;
  return (
    <div className="stack">
      {err ? <Notice kind="bad">{err}</Notice> : null}
      <Card title="Start a pre-generation task">
        <div className="grid cols-4">
          <Field label="Dimension">
            <select className="input" value={dim} onChange={(e) => setDim(e.target.value)}>
              <option value="minecraft:overworld">Overworld</option>
              <option value="minecraft:the_nether">Nether</option>
              <option value="minecraft:the_end">End</option>
            </select>
          </Field>
          <Field label="Center X (block)">
            <input className="input num" type="number" value={cx} onChange={(e) => setCx(+e.target.value)} />
          </Field>
          <Field label="Center Z (block)">
            <input className="input num" type="number" value={cz} onChange={(e) => setCz(+e.target.value)} />
          </Field>
          <Field label="Radius (chunks)" hint={`${fmtNum(total, 0)} chunks · ±${fmtNum(radius * 16, 0)} blocks around chunk ${Math.floor(cx / 16)}, ${Math.floor(cz / 16)}`}>
            <input className="input num" type="number" min={1} max={4000} value={radius} onChange={(e) => setRadius(+e.target.value)} />
          </Field>
        </div>
        <div className="row end" style={{ marginTop: 12 }}>
          <Button
            variant="primary"
            busy={busy}
            disabled={!can("operator")}
            onClick={async () => (await run(() => post(`/instances/${id}/pregen`, { dimension: dim, center_x: Math.floor(cx / 16), center_z: Math.floor(cz / 16), radius_chunks: radius }), "Pre-generation started")) && load()}
          >
            Start
          </Button>
        </div>
      </Card>
      <Card title="Tasks" pad={false}>
        {tasks?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Task</th>
                  <th>Area</th>
                  <th>State</th>
                  <th style={{ minWidth: 200 }}>Progress</th>
                  <th className="right">Speed</th>
                  <th className="right">ETA</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {tasks.map((t) => {
                  const frac = t.total ? t.done / t.total : 0;
                  return (
                    <tr key={t.id}>
                      <td className="mono small">{t.id}</td>
                      <td className="small">
                        {String(t.dimension ?? "").replace("minecraft:", "")} · chunk {t.center_x}, {t.center_z} · r {t.radius_chunks}
                      </td>
                      <td>{t.state}</td>
                      <td>
                        <div className="progress">
                          <i style={{ width: `${(frac * 100).toFixed(1)}%` }} />
                        </div>
                        <div className="muted small num">
                          {fmtNum(t.done, 0)} / {fmtNum(t.total, 0)} ({(frac * 100).toFixed(1)}%)
                        </div>
                      </td>
                      <td className="num right">{fmtNum(t.chunks_per_sec, 1)}/s</td>
                      <td className="num right">{t.eta_s != null ? fmtDuration(t.eta_s) : "—"}</td>
                      <td className="actions">
                        {can("operator") ? (
                          <div className="row end" style={{ gap: 4 }}>
                            {t.state === "paused" ? (
                              <Button size="sm" busy={busy} onClick={async () => (await run(() => post(`/instances/${id}/pregen/${t.id}/resume`))) && load()}>
                                Resume
                              </Button>
                            ) : t.state === "running" ? (
                              <Button size="sm" busy={busy} onClick={async () => (await run(() => post(`/instances/${id}/pregen/${t.id}/pause`))) && load()}>
                                Pause
                              </Button>
                            ) : null}
                            {t.state === "running" || t.state === "paused" ? (
                              <Button size="sm" variant="danger" busy={busy} onClick={async () => (await run(() => post(`/instances/${id}/pregen/${t.id}/cancel`))) && load()}>
                                Cancel
                              </Button>
                            ) : null}
                          </div>
                        ) : null}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No pre-generation tasks" />
        )}
        <div className="card-foot muted small" style={{ justifyContent: "flex-start" }}>
          Tasks live in the running server only (lost on restart). Server process while generating: CPU {fmtNum(proc?.cpu_pct, 0)}% · RSS {fmtBytes(proc?.rss_bytes)} · chunk generation {fmtNum(proc?.chunk_gen_per_sec, 1)}/s
        </div>
      </Card>
    </div>
  );
}
