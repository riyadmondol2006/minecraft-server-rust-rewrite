import { useState } from "react";
import { enc, fmtBytes, fmtTime, get } from "../../api";
import { Badge, Button, Card, Empty, Modal, Notice, useAction, useLoad } from "../../components/ui";
import { useInst } from "../Instance";

function highlight(text: string, q: string, regex: boolean, cs: boolean) {
  if (!q) return text;
  try {
    const re = new RegExp(regex ? q : q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), cs ? "g" : "gi");
    const out: (string | React.ReactElement)[] = [];
    let last = 0;
    let m: RegExpExecArray | null;
    let n = 0;
    while ((m = re.exec(text)) && n++ < 50) {
      if (m[0] === "") {
        re.lastIndex++;
        continue;
      }
      out.push(text.slice(last, m.index), <mark key={m.index}>{m[0]}</mark>);
      last = m.index + m[0].length;
    }
    out.push(text.slice(last));
    return out;
  } catch {
    return text;
  }
}

export function LogsTab() {
  const { id } = useInst();
  const [diag] = useLoad<any>(() => get(`/instances/${id}/diagnostics`), [id]);
  const [files] = useLoad<any[]>(() => get(`/instances/${id}/logs`), [id]);
  const [q, setQ] = useState("");
  const [regex, setRegex] = useState(false);
  const [cs, setCs] = useState(false);
  const [res, setRes] = useState<any>(null);
  const [open, setOpen] = useState<{ source: string; name: string } | null>(null);
  const [crash, setCrash] = useState<string | null>(null);
  const { busy, run } = useAction();

  return (
    <div className="stack">
      <Card title="Diagnostics">
        {!diag ? (
          <div className="muted">Analysing…</div>
        ) : diag.findings.length === 0 ? (
          <Notice kind="ok">No known problem patterns in the recent console output and logs/latest.log.</Notice>
        ) : (
          <div className="stack">
            {diag.findings.map((f: any) => (
              <Notice key={f.id} kind={f.severity === "critical" ? "bad" : f.severity === "warning" ? "warn" : "info"}>
                <strong>{f.title}</strong> {f.count > 1 ? <Badge>{f.count}×</Badge> : null}
                <div>{f.hint}</div>
                <div className="mono small muted ellipsis" title={f.example}>
                  {f.example}
                </div>
              </Notice>
            ))}
          </div>
        )}
        {diag?.last_exit ? (
          <div className="muted small" style={{ marginTop: 10 }}>
            Last exit: {diag.last_exit.code != null ? `code ${diag.last_exit.code}` : `signal ${diag.last_exit.signal}`} at {fmtTime(diag.last_exit.at)} after {diag.last_exit.uptime_secs}s{diag.last_exit.crashed ? " (unexpected)" : ""}
          </div>
        ) : null}
      </Card>

      <Card title="Crash reports" pad={false}>
        {diag?.crash_reports?.length ? (
          <div className="table-wrap">
            <table className="table">
              <tbody>
                {diag.crash_reports.map((c: any) => (
                  <tr key={c.file}>
                    <td className="small">{fmtTime(c.modified)}</td>
                    <td>
                      <div>{c.description ?? c.file}</div>
                      <div className="mono small muted ellipsis" style={{ maxWidth: 600 }}>
                        {c.exception}
                      </div>
                    </td>
                    <td className="actions">
                      <Button size="sm" variant="ghost" onClick={() => setCrash(c.file)}>
                        Open
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No crash reports" />
        )}
      </Card>

      <Card title="Search logs">
        <form
          className="row"
          onSubmit={async (e) => {
            e.preventDefault();
            setRes(await run(() => get(`/instances/${id}/logs/search?q=${enc(q)}&regex=${regex}&case=${cs}&limit=1000`)));
          }}
        >
          <input className="input mono" style={{ flex: 1, minWidth: 200 }} value={q} onChange={(e) => setQ(e.target.value)} placeholder="e.g. joined the game, Exception, Can't keep up" aria-label="Search query" />
          <label className="check small">
            <input type="checkbox" checked={regex} onChange={(e) => setRegex(e.target.checked)} /> Regex
          </label>
          <label className="check small">
            <input type="checkbox" checked={cs} onChange={(e) => setCs(e.target.checked)} /> Match case
          </label>
          <Button type="submit" variant="primary" busy={busy} disabled={!q}>
            Search
          </Button>
        </form>
        {res ? (
          <div style={{ marginTop: 12 }}>
            <div className="muted small">
              {res.results.length} matches in {res.files_scanned} files{res.limited ? " (limit reached)" : ""} — searches logs/latest.log, rotated logs/*.log.gz and the panel's console captures.
            </div>
            <div className="console" style={{ marginTop: 8 }}>
              <div className="console-out" style={{ height: 380 }}>
                {res.results.map((r: any, i: number) => (
                  <span className="console-line" key={i}>
                    <span className="ts">
                      {r.source}/{r.file}:{r.line}
                    </span>
                    {highlight(r.text, q, regex, cs)}
                    {"\n"}
                  </span>
                ))}
              </div>
            </div>
          </div>
        ) : null}
      </Card>

      <Card title="Log files" pad={false}>
        {files?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>File</th>
                  <th>Source</th>
                  <th className="right">Size</th>
                  <th>Modified</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {files.map((f) => (
                  <tr key={f.source + f.name}>
                    <td className="mono small">{f.name}</td>
                    <td>
                      <Badge kind={f.source === "server" ? "info" : "accent"}>{f.source === "server" ? "server logs/" : "panel capture"}</Badge>
                    </td>
                    <td className="num right small">{fmtBytes(f.size)}</td>
                    <td className="small">{fmtTime(f.modified)}</td>
                    <td className="actions">
                      <Button size="sm" variant="ghost" onClick={() => setOpen({ source: f.source, name: f.name })}>
                        View
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No log files yet" />
        )}
      </Card>
      {open ? <LogViewer source={open.source} name={open.name} onClose={() => setOpen(null)} /> : null}
      {crash ? <CrashViewer name={crash} onClose={() => setCrash(null)} /> : null}
    </div>
  );
}

function LogViewer({ source, name, onClose }: { source: string; name: string; onClose: () => void }) {
  const { id } = useInst();
  const [data] = useLoad<any>(() => get(`/instances/${id}/logs/file?source=${source}&name=${enc(name)}&tail=5000`), [name]);
  return (
    <Modal title={name} wide onClose={onClose} footer={<Button onClick={onClose}>Close</Button>}>
      {data ? (
        <>
          <div className="muted small">
            {data.total_lines} lines{data.truncated ? " (showing the last 5000)" : ""}
          </div>
          <div className="console">
            <div className="console-out">{data.lines.join("\n")}</div>
          </div>
        </>
      ) : (
        <div className="muted">Loading…</div>
      )}
    </Modal>
  );
}

function CrashViewer({ name, onClose }: { name: string; onClose: () => void }) {
  const { id } = useInst();
  const [data] = useLoad<any>(() => get(`/instances/${id}/crash-reports/${enc(name)}`), [name]);
  return (
    <Modal title={name} wide onClose={onClose} footer={<Button onClick={onClose}>Close</Button>}>
      <div className="console">
        <div className="console-out">{data?.text ?? "Loading…"}</div>
      </div>
    </Modal>
  );
}
