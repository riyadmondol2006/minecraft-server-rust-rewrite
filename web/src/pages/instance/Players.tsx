import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { fmtAgo, fmtDuration, fmtNum, fmtTime, get, live, post } from "../../api";
import { Badge, Button, Card, Empty, Notice, Seg, useAction, useLoad, useToast } from "../../components/ui";
import { useInst } from "../Instance";
import { ACTIONS, ActionButtons, ActionDialog, Drawer, Head, HealthBar, PlayerDetails, runAction, type ActionId } from "./playerui";

type ListId = "allowlist" | "operators" | "bans" | "ip_bans";
type Row = any;

/** Live online players: mcrs pushes `players` events; the official server is polled. */
function useLivePlayers(id: string, running: boolean, kind: string) {
  const [data, setData] = useState<{ players: Row[]; source?: string; note?: string; at?: number } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [n, setN] = useState(0);
  const reload = useCallback(() => setN((x) => x + 1), []);
  const ref = useRef(data);
  ref.current = data;
  useEffect(() => {
    if (!running) {
      setData({ players: [] });
      return;
    }
    let alive = true;
    const load = () => {
      if (document.visibilityState === "hidden") return;
      get(`/instances/${id}/players/live`)
        .then((d) => {
          if (alive) {
            setData(d);
            setErr(null);
          }
        })
        .catch((e) => alive && setErr(e?.message ?? String(e)));
    };
    load();
    // mcrs: push + slow safety refresh; Java: console-based snapshot every 5 s
    const t = window.setInterval(load, kind === "rust" ? 15000 : 5000);
    const off = live.on((e) => {
      if (e.instance !== id) return;
      if (e.kind === "players") {
        const cur = ref.current;
        if (!cur) return;
        const incoming: Row[] = e.data?.players ?? [];
        const known = new Set(cur.players.map((p) => p.uuid));
        if (incoming.length !== cur.players.length || incoming.some((p) => !known.has(p.uuid))) {
          load(); // joined/left: fetch full details
          return;
        }
        // positions, health, food, ping… merged into the full rows
        setData({ ...cur, players: cur.players.map((p) => ({ ...p, ...(incoming.find((q) => q.uuid === p.uuid) ?? {}) })), at: Date.now() });
      }
      if (e.kind === "notification" && /players\/(joined|left)$/.test(e.data?.method ?? "")) load();
    });
    return () => {
      alive = false;
      window.clearInterval(t);
      off();
    };
  }, [id, running, kind, n]);
  return { data, err, reload };
}

export function PlayersTab() {
  const { d, id, can } = useInst();
  const running = d.status === "running";
  const kind: "rust" | "java" = d.kind;
  const { data, err, reload } = useLivePlayers(id, running, kind);
  const [q, setQ] = useState("");
  const [sort, setSort] = useState<"name" | "health" | "session">("name");
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [open, setOpen] = useState<string | null>(null);
  const [dialog, setDialog] = useState<{ action: ActionId; players: string[] } | null>(null);
  const [list, setList] = useState<ListId>("allowlist");
  const [sessions] = useLoad<any>(() => get(`/instances/${id}/players/sessions?limit=100`), [id], 30000);
  const toast = useToast();
  const players: Row[] = data?.players ?? [];
  const names = players.map((p) => p.name as string);
  const shown = useMemo(() => {
    const f = players.filter((p) => !q || p.name?.toLowerCase().includes(q.toLowerCase()) || p.uuid?.includes(q.toLowerCase()));
    const key = (p: Row) => (sort === "health" ? p.health ?? 0 : sort === "session" ? -(p.session_seconds ?? 0) : (p.name ?? "").toLowerCase());
    return [...f].sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0));
  }, [players, q, sort]);
  useEffect(() => setSel((s) => new Set([...s].filter((n) => names.includes(n)))), [names.join(",")]); // eslint-disable-line react-hooks/exhaustive-deps
  const openRow = players.find((p) => p.name === open);
  const canAct = can("operator") && running;

  const pick = async (action: ActionId, targets: string[]) => {
    const meta = ACTIONS.find((a) => a.id === action)!;
    if (meta.instant) {
      try {
        const r = await runAction(id, action, targets);
        const bad = r.results.filter((x) => !x.ok);
        if (bad.length) toast("bad", bad.map((x) => `${x.player}: ${x.message}`).join("; "));
        else toast("ok", `${meta.label}: ${targets.length === 1 ? r.results[0].message : `${targets.length} players`}`);
        reload();
      } catch (e: any) {
        toast("bad", e?.message ?? String(e));
      }
      return;
    }
    setDialog({ action, players: targets });
  };
  const allSel = shown.length > 0 && shown.every((p) => sel.has(p.name));

  return (
    <div className="stack">
      <Card
        title={
          <div className="row">
            <h2>Online players{running ? ` (${players.length})` : ""}</h2>
            {running && data?.source ? (
              <Badge kind={data.source === "mcrs" ? "ok" : "info"} title={data.note}>
                {data.source === "mcrs" ? "live · server push" : "polled · console"}
              </Badge>
            ) : null}
          </div>
        }
        actions={
          running && players.length ? (
            <div className="row">
              <input className="input" style={{ width: 180 }} placeholder="Search name or UUID" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search players" />
              <Seg value={sort} onChange={setSort} label="Sort" options={[{ value: "name", label: "Name" }, { value: "health", label: "Health" }, { value: "session", label: "Session" }]} />
            </div>
          ) : null
        }
        pad={false}
      >
        {!running ? (
          <Empty title="Server is not running">Offline player data is listed below.</Empty>
        ) : err ? (
          <div className="card-body">
            <Notice kind="warn">{err}</Notice>
          </div>
        ) : !players.length ? (
          <Empty title={data ? "Nobody online" : "Loading…"} />
        ) : (
          <>
            {canAct && sel.size ? (
              <div className="bulk-bar">
                <strong>{sel.size} selected</strong>
                <ActionButtons compact onPick={(a) => pick(a, [...sel])} />
                <Button size="sm" variant="ghost" onClick={() => setSel(new Set())}>
                  Clear selection
                </Button>
              </div>
            ) : null}
            <div className="table-wrap">
              <table className="table players">
                <thead>
                  <tr>
                    {canAct ? (
                      <th className="cb">
                        <input type="checkbox" aria-label="Select all" checked={allSel} onChange={(e) => setSel(e.target.checked ? new Set(shown.map((p) => p.name)) : new Set())} />
                      </th>
                    ) : null}
                    <th>Player</th>
                    <th>Mode</th>
                    <th>Dimension</th>
                    <th>Position</th>
                    <th>Health</th>
                    <th className="num">Food</th>
                    <th className="num">XP</th>
                    <th className="num">Ping</th>
                    <th className="num">Session</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {shown.map((p) => (
                    <tr key={p.uuid ?? p.name} className="clickable" onClick={() => setOpen(p.name)}>
                      {canAct ? (
                        <td className="cb" onClick={(e) => e.stopPropagation()}>
                          <input
                            type="checkbox"
                            aria-label={`Select ${p.name}`}
                            checked={sel.has(p.name)}
                            onChange={(e) => setSel((s) => { const n = new Set(s); if (e.target.checked) n.add(p.name); else n.delete(p.name); return n; })}
                          />
                        </td>
                      ) : null}
                      <td>
                        <div className="row nowrap">
                          <Head inst={id} url={p.skin?.url} name={p.name} />
                          <div>
                            <div>
                              {p.name} {p.op_level ? <Badge kind="accent" title="operator permission level">op {p.op_level}</Badge> : null}
                            </div>
                            <div className="mono small muted ellipsis" style={{ maxWidth: 160 }}>{p.uuid}</div>
                          </div>
                        </div>
                      </td>
                      <td>{p.error ? <span className="muted" title={p.error}>unavailable</span> : p.game_mode ?? "—"}</td>
                      <td className="small">{p.dimension?.replace("minecraft:", "") ?? "—"}</td>
                      <td className="mono small nowrap">{p.pos ? `${fmtNum(p.pos.x, 1)}, ${fmtNum(p.pos.y, 1)}, ${fmtNum(p.pos.z, 1)}` : "—"}</td>
                      <td><HealthBar health={p.health} max={p.max_health} /></td>
                      <td className="num">{p.food ?? "—"}</td>
                      <td className="num">{p.xp_level ?? "—"}</td>
                      <td className="num">{p.ping_ms != null ? `${p.ping_ms} ms` : <span className="muted" title={kind === "java" ? "not available from the official server" : undefined}>—</span>}</td>
                      <td className="num small">{fmtDuration(p.session_seconds)}</td>
                      <td className="actions">
                        <Button size="sm" onClick={(e) => (e.stopPropagation(), setOpen(p.name))}>
                          Manage
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {data?.note ? <div className="card-foot muted small" style={{ justifyContent: "flex-start" }}>{data.note}</div> : null}
          </>
        )}
      </Card>

      <OfflinePlayers online={names} />

      <Card
        title="Access lists"
        actions={
          <Seg
            value={list}
            onChange={setList}
            label="List"
            options={[
              { value: "allowlist", label: "Allowlist" },
              { value: "operators", label: "Operators" },
              { value: "bans", label: "Bans" },
              { value: "ip_bans", label: "IP bans" },
            ]}
          />
        }
        pad={false}
      >
        <PlayerList key={list} list={list} />
      </Card>

      <Card title="Recent sessions" pad={false}>
        {sessions?.sessions?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Player</th>
                  <th>Joined</th>
                  <th>Left</th>
                  <th>Duration</th>
                </tr>
              </thead>
              <tbody>
                {sessions.sessions.map((s: any, i: number) => (
                  <tr key={i}>
                    <td>{s.name}</td>
                    <td className="small">{fmtTime(s.joined_at)}</td>
                    <td className="small">{s.left_at ? fmtTime(s.left_at) : <Badge kind="ok">online</Badge>}</td>
                    <td className="num small">{s.duration_secs != null ? fmtDuration(s.duration_secs) : fmtDuration(Date.now() / 1000 - s.joined_at)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="No sessions recorded">{sessions?.note}</Empty>
        )}
      </Card>

      {open ? (
        <Drawer
          title={
            <div className="row">
              <Head inst={id} url={openRow?.skin?.url} name={open} size={36} />
              <div>
                <h2 style={{ margin: 0 }}>{open}</h2>
                <div className="small muted">{openRow ? "online" : "left the server"}</div>
              </div>
            </div>
          }
          onClose={() => setOpen(null)}
          actions={canAct && openRow ? <ActionButtons onPick={(a) => pick(a, [open])} /> : !can("operator") ? <div className="muted small">Actions need the operator role.</div> : null}
        >
          {openRow ? <PlayerDetails inst={id} p={openRow} /> : <Empty title="Player is no longer online" />}
        </Drawer>
      ) : null}
      {dialog ? (
        <ActionDialog
          inst={id}
          action={dialog.action}
          players={dialog.players}
          online={names}
          kind={kind}
          current={dialog.players.length === 1 ? players.find((p) => p.name === dialog.players[0]) : undefined}
          onClose={() => setDialog(null)}
          onDone={reload}
        />
      ) : null}
    </div>
  );
}

function OfflinePlayers({ online }: { online: string[] }) {
  const { id, d } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/players/offline`), [id, d.status]);
  const [open, setOpen] = useState<any>(null);
  const [detail, setDetail] = useState<any>(null);
  const [q, setQ] = useState("");
  useEffect(() => {
    setDetail(null);
    if (open) get(`/instances/${id}/players/offline/${open.uuid}`).then(setDetail).catch((e) => setDetail({ error: e.message, uuid: open.uuid }));
  }, [open, id]);
  const rows: any[] = (data?.players ?? []).filter((p: any) => !q || (p.name ?? "").toLowerCase().includes(q.toLowerCase()) || p.uuid.includes(q.toLowerCase()));
  return (
    <Card
      title={`Player data${data ? ` (${data.players.length}${data.truncated ? "+" : ""})` : ""}`}
      actions={
        <div className="row">
          <input className="input" style={{ width: 180 }} placeholder="Search" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search player data" />
          <Button size="sm" variant="ghost" onClick={reload}>
            Refresh
          </Button>
        </div>
      }
      pad={false}
    >
      {err ? (
        <div className="card-body">
          <Notice kind="bad">{err}</Notice>
        </div>
      ) : rows.length ? (
        <div className="table-wrap" style={{ maxHeight: 360, overflowY: "auto" }}>
          <table className="table">
            <thead>
              <tr>
                <th>Player</th>
                <th>Last saved</th>
                <th>Mode</th>
                <th>Dimension</th>
                <th>Position</th>
                <th className="num">Health</th>
                <th className="num">XP</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((p) => (
                <tr key={p.uuid} className="clickable" onClick={() => setOpen(p)}>
                  <td>
                    {p.name ?? <span className="muted">unknown name</span>} {online.includes(p.name) ? <Badge kind="ok">online</Badge> : null}
                    <div className="mono small muted">{p.uuid}</div>
                  </td>
                  <td className="small">{fmtAgo(p.last_saved)}</td>
                  <td>{p.error ? <span className="muted" title={p.error}>unreadable</span> : p.game_mode ?? "—"}</td>
                  <td className="small">{p.dimension?.replace("minecraft:", "") ?? "—"}</td>
                  <td className="mono small">{p.pos ? `${fmtNum(p.pos.x, 0)}, ${fmtNum(p.pos.y, 0)}, ${fmtNum(p.pos.z, 0)}` : "—"}</td>
                  <td className="num">{fmtNum(p.health, 1)}</td>
                  <td className="num">{p.xp_level ?? "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <Empty title="No player data">Players appear here after they joined once (players/data/*.dat).</Empty>
      )}
      <div className="card-foot muted small" style={{ justifyContent: "flex-start" }}>
        Read-only{data?.server_running ? " while the server runs (values are as last saved)" : ""}. Editing offline player files is not supported yet.
      </div>
      {open ? (
        <Drawer title={<h2 style={{ margin: 0 }}>{open.name ?? open.uuid}</h2>} onClose={() => setOpen(null)}>
          {detail ? detail.error && !detail.inventory ? <Notice kind="bad">{detail.error}</Notice> : <PlayerDetails inst={id} p={detail} readOnly /> : <div className="muted">Loading…</div>}
        </Drawer>
      ) : null}
    </Card>
  );
}

function PlayerList({ list }: { list: ListId }) {
  const { id, can, d } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/lists/${list}`), [id, list, d.status]);
  const [name, setName] = useState("");
  const [reason, setReason] = useState("");
  const [level, setLevel] = useState(4);
  const { busy, run } = useAction();
  const isIp = list === "ip_bans";
  const transitional = ["starting", "stopping"].includes(d.status);

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    const body: any = isIp ? { ip: name } : { name };
    if (list === "bans" || isIp) body.reason = reason || undefined;
    if (list === "operators") body.level = level;
    if (await run(() => post(`/instances/${id}/lists/${list}`, body), "Added")) {
      setName("");
      setReason("");
      reload();
    }
  };
  const remove = async (e: any) => {
    const body = isIp ? { ip: e.ip } : { name: e.player?.name ?? e.name, id: e.player?.id ?? e.id };
    if (await run(() => post(`/instances/${id}/lists/${list}/remove`, body), "Removed")) reload();
  };

  return (
    <div>
      <div className="card-body stack">
        <div className="muted small">
          {data?.source === "live"
            ? "Live: changes go through the management protocol and apply immediately."
            : `Server stopped: editing ${data?.file ?? "the JSON file"} directly. Names are resolved via usercache.json, offline UUIDs (online-mode=false) or the Mojang API.`}
        </div>
        {err ? <Notice kind="bad">{err}</Notice> : null}
        {can("operator") ? (
          <form className="row" onSubmit={add}>
            <input className="input" style={{ maxWidth: 240 }} placeholder={isIp ? "IP address" : "Player name"} value={name} onChange={(e) => setName(e.target.value)} required disabled={transitional} aria-label={isIp ? "IP address" : "Player name"} />
            {list === "bans" || isIp ? <input className="input" style={{ maxWidth: 280 }} placeholder="Reason (optional)" value={reason} onChange={(e) => setReason(e.target.value)} aria-label="Reason" /> : null}
            {list === "operators" ? (
              <select className="input" style={{ width: 150 }} value={level} onChange={(e) => setLevel(+e.target.value)} aria-label="Permission level">
                {[1, 2, 3, 4].map((l) => (
                  <option key={l} value={l}>
                    Level {l}
                  </option>
                ))}
              </select>
            ) : null}
            <Button type="submit" variant="primary" busy={busy} disabled={transitional}>
              Add
            </Button>
          </form>
        ) : null}
      </div>
      {data?.entries?.length ? (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>{isIp ? "IP" : "Player"}</th>
                {!isIp ? <th>UUID</th> : null}
                {list === "operators" ? <th>Level</th> : null}
                {list === "bans" || isIp ? (
                  <>
                    <th>Reason</th>
                    <th>Source</th>
                    <th>Expires</th>
                  </>
                ) : null}
                <th />
              </tr>
            </thead>
            <tbody>
              {data.entries.map((e: any, i: number) => {
                const p = list === "allowlist" ? e : e.player;
                return (
                  <tr key={i}>
                    <td>{isIp ? <span className="mono">{e.ip}</span> : p?.name}</td>
                    {!isIp ? <td className="mono small muted">{p?.id}</td> : null}
                    {list === "operators" ? <td className="num">{e.permissionLevel}</td> : null}
                    {list === "bans" || isIp ? (
                      <>
                        <td className="small">{e.reason ?? "—"}</td>
                        <td className="small muted">{e.source ?? "—"}</td>
                        <td className="small">{e.expires ?? "forever"}</td>
                      </>
                    ) : null}
                    <td className="actions">
                      {can("operator") ? (
                        <Button size="sm" variant="ghost" busy={busy} onClick={() => remove(e)} disabled={transitional}>
                          Remove
                        </Button>
                      ) : null}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : (
        <Empty title="Empty list" />
      )}
      {list === "allowlist" ? <div className="card-foot muted small" style={{ justifyContent: "flex-start" }}>The allowlist is enforced when <code>white-list=true</code> (26.3 default). Last refreshed {fmtAgo(Date.now() / 1000)}.</div> : null}
    </div>
  );
}
