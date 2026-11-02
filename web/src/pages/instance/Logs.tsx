import { useEffect, useRef, useState } from "react";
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

const LEVELS = ["", "trace", "debug", "info", "warn", "error"];

/** Live tail of latest.log / debug.log with level, text and time filters (polls by byte offset). */
function LiveTail() {
  const { id } = useInst();
  const [name, setName] = useState("latest.log");
  const [level, setLevel] = useState("");
  const [q, setQ] = useState("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [paused, setPaused] = useState(false);
  const [lines, setLines] = useState<string[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const offset = useRef<number | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const filt = `&level=${enc(level)}${q ? `&q=${enc(q)}` : ""}${from ? `&from=${enc(from)}` : ""}${to ? `&to=${enc(to)}` : ""}`;
  // (re)load the tail whenever the file or a filter changes
  useEffect(() => {
    let stop = false;
    offset.current = null;
    setLines([]);
    const tick = async () => {
      if (stop) return;
      try {
        const first = offset.current == null;
        const r = await get(`/instances/${id}/logs/file?source=server&name=${enc(name)}&tail=${first ? 2000 : 5000}${filt}${first ? "" : `&offset=${offset.current}`}`);
        if (stop) return;
        offset.current = r.next_offset;
        setErr(null);
        if (first || r.reset) setLines(r.lines);
        else if (r.lines.length) setLines((old) => [...old, ...r.lines].slice(-5000));
      } catch (e: any) {
        if (!stop) setErr(e?.message ?? String(e));
      }
    };
    tick();
    const t = setInterval(() => !paused && tick(), 2000);
    return () => {
      stop = true;
      clearInterval(t);
    };
  }, [id, name, filt, paused]);
  useEffect(() => {
    const el = box.current;
    if (el && !paused) el.scrollTop = el.scrollHeight;
  }, [lines, paused]);
  const copy = async () => {
    const r = await get(`/instances/${id}/logs/file?source=server&name=${enc(name)}&tail=200`);
    await navigator.clipboard.writeText(r.lines.join("\n") + "\n");
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };
  return (
    <Card
      title="Live log"
      actions={
        <div className="row">
          <Button size="sm" variant="ghost" onClick={copy}>
            {copied ? "Copied" : "Copy last 200 lines"}
          </Button>
          <a className="btn sm ghost" href={`/api/v1/instances/${id}/logs/download?source=server&name=${enc(name)}`} download>
            Download {name}
          </a>
        </div>
      }
    >
      <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
        <select className="input" value={name} onChange={(e) => setName(e.target.value)} aria-label="Log file">
          <option value="latest.log">latest.log (server)</option>
          <option value="debug.log">debug.log (mcrs detailed)</option>
        </select>
        <select className="input" value={level} onChange={(e) => setLevel(e.target.value)} aria-label="Minimum level">
          {LEVELS.map((l) => (
            <option key={l} value={l}>
              {l ? `≥ ${l.toUpperCase()}` : "All levels"}
            </option>
          ))}
        </select>
        <input className="input mono" style={{ flex: 1, minWidth: 160 }} value={q} onChange={(e) => setQ(e.target.value)} placeholder="Filter text" aria-label="Filter text" />
        <input className="input mono" style={{ width: 110 }} value={from} onChange={(e) => setFrom(e.target.value)} placeholder="from 12:00" aria-label="From time" />
        <input className="input mono" style={{ width: 110 }} value={to} onChange={(e) => setTo(e.target.value)} placeholder="to 13:30" aria-label="To time" />
        <label className="check small">
          <input type="checkbox" checked={paused} onChange={(e) => setPaused(e.target.checked)} /> Pause
        </label>
      </div>
      {err ? <Notice kind="warn">{err}</Notice> : null}
      <div className="console" style={{ marginTop: 8 }}>
        <div className="console-out" ref={box} style={{ height: 380 }}>
          {lines.map((l, i) => (
            <span key={i} className={`console-line${/\/(ERROR|FATAL)\]/.test(l) ? " err" : /\/WARN\]/.test(l) ? " warnl" : ""}`}>
              {l}
              {"\n"}
            </span>
          ))}
        </div>
      </div>
      <div className="muted small" style={{ marginTop: 6 }}>
        Time filter: HH:MM[:SS] for latest.log, &quot;YYYY-MM-DD HH:MM&quot; for debug.log. Updates every 2 s.
      </div>
    </Card>
  );
}

function BundleCard() {
  const { id, can } = useInst();
  return (
    <Card title="Send logs to the developers">
      <div className="stack">
        <div>
          One zip with the server logs (latest, recent rotated, debug.log), crash reports, the panel&apos;s log about this instance,
          server.properties and mcrs.toml with all secrets removed, versions, system info and a metrics snapshot. See README.txt
          inside.
        </div>
        {can("admin") ? (
          <div>
            <a className="btn primary" href={`/api/v1/instances/${id}/diagnostics/bundle`} download>
              Download diagnostic bundle (.zip)
            </a>
          </div>
        ) : (
          <Notice kind="info">Only admins and owners can download the diagnostic bundle.</Notice>
        )}
      </div>
    </Card>
  );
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
      <BundleCard />
      <LiveTail />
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
                      <a className="btn sm ghost" href={`/api/v1/instances/${id}/logs/download?source=${f.source}&name=${enc(f.name)}`} download>
                        Download
                      </a>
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
