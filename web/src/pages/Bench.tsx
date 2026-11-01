import { useState } from "react";
import { enc, fmtNum, get } from "../api";
import { PALETTE } from "../components/Chart";
import { Badge, Card, Empty, Notice, useLoad } from "../components/ui";

export function BenchPage() {
  const [list] = useLoad<any>(() => get("/bench"), []);
  const [sel, setSel] = useState<string | null>(null);
  const files = list?.files ?? [];
  const current = sel ?? files.find((f: any) => f.ok)?.file ?? null;
  return (
    <div className="page">
      <div className="page-head">
        <div className="grow">
          <h1>Benchmarks</h1>
          <div className="sub">
            Java vs mcrs comparison results from <code>{list?.dir ?? "bench-results/"}</code> (schema <code>{list?.schema}</code>, see docs/bench-results-schema.md).
          </div>
        </div>
      </div>
      {!list ? (
        <div className="muted">Loading…</div>
      ) : !list.exists || files.length === 0 ? (
        <Card>
          <Empty title="No benchmark results yet">
            The benchmark suite writes JSON files to <code>{list.dir}</code>. Nothing is shown until real measurements exist — no placeholder numbers.
          </Empty>
        </Card>
      ) : (
        <div className="grid" style={{ gridTemplateColumns: "minmax(220px, 280px) 1fr", alignItems: "start" }}>
          <Card title="Result files" pad={false}>
            {files.map((f: any) => (
              <button key={f.file} className={`nav-item ${f.file === current ? "active" : ""}`} onClick={() => setSel(f.file)} style={{ borderRadius: 0, padding: "10px 16px" }}>
                <div style={{ minWidth: 0 }}>
                  <div className="ellipsis">{f.title ?? f.suite ?? f.file}</div>
                  <div className="muted small ellipsis">{f.ok ? `${f.metrics} metrics · ${f.timestamp ?? f.file}` : `invalid: ${f.error}`}</div>
                </div>
              </button>
            ))}
          </Card>
          {current ? <BenchFile file={current} /> : <Notice kind="warn">No valid result file.</Notice>}
        </div>
      )}
    </div>
  );
}

function Bar({ value, max, color }: { value: number | null; max: number; color: string }) {
  if (value == null) return <span className="muted small">no data</span>;
  return (
    <div className="row" style={{ gap: 8, flexWrap: "nowrap" }}>
      <div className="meter" style={{ flex: 1, margin: 0, height: 10 }}>
        <i style={{ width: `${(value / (max || 1)) * 100}%`, background: color }} />
      </div>
      <span className="num small nowrap">{fmtNum(value, 2)}</span>
    </div>
  );
}

function BenchFile({ file }: { file: string }) {
  const [data, , err] = useLoad<any>(() => get(`/bench/${enc(file)}`), [file]);
  if (err) return <Notice kind="bad">{err}</Notice>;
  if (!data) return <div className="muted">Loading…</div>;
  const r = data.data;
  const cond = r.conditions ?? {};
  return (
    <div className="stack">
      {!data.valid ? (
        <Notice kind="warn">
          This file does not fully match the schema: {data.problems.join("; ")}
        </Notice>
      ) : null}
      <Card title={r.title ?? r.suite}>
        <div className="stack">
          {r.description ? <p>{r.description}</p> : null}
          <div className="grid cols-3 small">
            {Object.entries(cond).map(([k, v]) => (
              <div key={k}>
                <div className="stat-label">{k}</div>
                <div className="mono">{typeof v === "object" ? Object.entries(v as any).map(([a, b]) => `${a}: ${b}`).join(" · ") : String(v)}</div>
              </div>
            ))}
          </div>
        </div>
      </Card>
      <Card title="Metrics" pad={false}>
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Metric</th>
                <th style={{ minWidth: 180 }}>Java (vanilla)</th>
                <th style={{ minWidth: 180 }}>mcrs</th>
                <th className="right">mcrs / Java</th>
                <th>Better</th>
              </tr>
            </thead>
            <tbody>
              {(r.metrics ?? []).map((m: any) => {
                const j = m.java?.value ?? null;
                const rs = m.rust?.value ?? null;
                const max = Math.max(j ?? 0, rs ?? 0);
                const c = m.comparison ?? {};
                return (
                  <tr key={m.name}>
                    <td>
                      <div>{m.label ?? m.name}</div>
                      <div className="muted small">
                        {m.unit} · {m.better} is better{m.java?.samples || m.rust?.samples ? ` · n=${m.java?.samples?.length ?? 0}/${m.rust?.samples?.length ?? 0}` : ""}
                      </div>
                    </td>
                    <td>
                      <Bar value={j} max={max} color={PALETTE.info} />
                    </td>
                    <td>
                      <Bar value={rs} max={max} color={PALETTE.accent} />
                    </td>
                    <td className="num right">{c.ratio != null ? `${c.ratio.toFixed(2)}×` : "—"}</td>
                    <td>{c.winner ? <Badge kind={c.winner === "rust" ? "accent" : c.winner === "java" ? "info" : ""}>{c.winner === "rust" ? "mcrs" : c.winner}</Badge> : <span className="muted small">incomplete</span>}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </Card>
      {r.notes ? <Notice kind="info">{r.notes}</Notice> : null}
    </div>
  );
}
