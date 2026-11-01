import { useEffect, useMemo, useRef, useState } from "react";
import { get, live, post } from "../../api";
import { Button, useAction } from "../../components/ui";
import { useInst } from "../Instance";

type Line = { seq: number; ts: number; stream: string; text: string; probe: boolean };
const MAX = 5000;

function lineClass(l: Line) {
  let c = `console-line ${l.stream}`;
  if (l.probe) c += " probe";
  if (l.stream === "out") {
    if (l.text.includes("/WARN]")) c += " warnl";
    else if (l.text.includes("/ERROR]") || l.text.includes("Exception")) c += " errl";
  }
  return c;
}

export function ConsoleTab() {
  const { id, can, d } = useInst();
  const [lines, setLines] = useState<Line[]>([]);
  const [cmd, setCmd] = useState("");
  const [history, setHistory] = useState<string[]>(() => JSON.parse(sessionStorage.getItem(`hist:${id}`) ?? "[]"));
  const [hIdx, setHIdx] = useState(-1);
  const [filter, setFilter] = useState("");
  const [showProbe, setShowProbe] = useState(false);
  const [follow, setFollow] = useState(true);
  const [showTs, setShowTs] = useState(false);
  const out = useRef<HTMLDivElement>(null);
  const { busy, run } = useAction();

  useEffect(() => {
    let alive = true;
    get<Line[]>(`/instances/${id}/console?limit=${MAX}`).then((l) => alive && setLines(l));
    const off = live.on((e) => {
      if (e.instance !== id) return;
      if (e.kind === "console") setLines((cur) => (cur.length && cur[cur.length - 1].seq >= e.data.seq ? cur : [...cur.slice(-(MAX - 1)), e.data]));
      if (e.kind === "console_backlog" && Array.isArray(e.data))
        setLines((cur) => {
          const last = cur.length ? cur[cur.length - 1].seq : 0;
          return [...cur, ...e.data.filter((x: Line) => x.seq > last)].slice(-MAX);
        });
    });
    return () => {
      alive = false;
      off();
    };
  }, [id]);

  const shown = useMemo(() => {
    const f = filter.toLowerCase();
    return lines.filter((l) => (showProbe || !l.probe) && (!f || l.text.toLowerCase().includes(f)));
  }, [lines, filter, showProbe]);

  useEffect(() => {
    if (follow && out.current) out.current.scrollTop = out.current.scrollHeight;
  }, [shown, follow]);

  const send = async () => {
    const c = cmd.trim();
    if (!c) return;
    const ok = await run(() => post(`/instances/${id}/command`, { command: c }));
    if (ok) {
      const h = [c, ...history.filter((x) => x !== c)].slice(0, 100);
      setHistory(h);
      sessionStorage.setItem(`hist:${id}`, JSON.stringify(h));
      setCmd("");
      setHIdx(-1);
      setFollow(true);
    }
  };
  const canSend = can("operator") && ["running", "starting"].includes(d.status);

  return (
    <div className="stack">
      <div className="row">
        <input className="input" style={{ maxWidth: 320 }} placeholder="Filter output…" value={filter} onChange={(e) => setFilter(e.target.value)} aria-label="Filter console output" />
        <label className="check small">
          <input type="checkbox" checked={showProbe} onChange={(e) => setShowProbe(e.target.checked)} /> Show TPS-probe output
        </label>
        <label className="check small">
          <input type="checkbox" checked={showTs} onChange={(e) => setShowTs(e.target.checked)} /> Panel timestamps
        </label>
        <label className="check small">
          <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} /> Follow
        </label>
        <span className="spacer" />
        <span className="muted small">
          {shown.length} / {lines.length} lines (last {MAX} kept in memory; full history on the Logs tab)
        </span>
      </div>
      <div className="console">
        <div
          className="console-out"
          ref={out}
          role="log"
          aria-live="off"
          onScroll={(e) => {
            const el = e.currentTarget;
            const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 30;
            if (atBottom !== follow) setFollow(atBottom);
          }}
        >
          {shown.length === 0 ? <span className="muted">No output yet. Start the server to see its console.</span> : null}
          {shown.map((l) => (
            <span key={l.seq} className={lineClass(l)}>
              {showTs ? <span className="ts">{new Date(l.ts).toLocaleTimeString()}</span> : null}
              {l.text}
              {"\n"}
            </span>
          ))}
        </div>
        <form
          className="console-in"
          onSubmit={(e) => {
            e.preventDefault();
            send();
          }}
        >
          <span className="prompt" aria-hidden>
            &gt;
          </span>
          <input
            value={cmd}
            onChange={(e) => setCmd(e.target.value)}
            placeholder={canSend ? "Type a command (without /) — ↑/↓ for history" : can("operator") ? "Server is not running" : "Your role cannot send commands"}
            disabled={!canSend}
            aria-label="Console command"
            maxLength={1000}
            spellCheck={false}
            autoComplete="off"
            onKeyDown={(e) => {
              if (e.key === "ArrowUp" && history.length) {
                e.preventDefault();
                const i = Math.min(history.length - 1, hIdx + 1);
                setHIdx(i);
                setCmd(history[i]);
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                const i = hIdx - 1;
                setHIdx(Math.max(-1, i));
                setCmd(i < 0 ? "" : history[i]);
              }
            }}
          />
          <Button type="submit" size="sm" variant="primary" busy={busy} disabled={!canSend || !cmd.trim()}>
            Send
          </Button>
        </form>
      </div>
    </div>
  );
}
