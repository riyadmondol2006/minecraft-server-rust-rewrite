import { useState } from "react";
import { fmtAgo, fmtDuration, fmtTime, get, post } from "../../api";
import { Badge, Button, Card, Empty, Field, Modal, Notice, Seg, useAction, useLoad } from "../../components/ui";
import { useInst } from "../Instance";

type ListId = "allowlist" | "operators" | "bans" | "ip_bans";

export function PlayersTab() {
  const { d, id, can } = useInst();
  const running = d.status === "running";
  const [online, reloadOnline, onlineErr] = useLoad<any[]>(() => (running ? get(`/instances/${id}/players`) : Promise.resolve([])), [id, running], 10000);
  const [list, setList] = useState<ListId>("allowlist");
  const [sessions] = useLoad<any>(() => get(`/instances/${id}/players/sessions?limit=100`), [id], 30000);
  const [kick, setKick] = useState<any>(null);

  return (
    <div className="stack">
      <Card title={`Online players${running && online ? ` (${online.length})` : ""}`} pad={false}>
        {!running ? (
          <Empty title="Server is not running" />
        ) : onlineErr ? (
          <div className="card-body">
            <Notice kind="warn">{onlineErr}</Notice>
          </div>
        ) : online?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>UUID</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {online.map((p) => (
                  <tr key={p.id}>
                    <td>{p.name}</td>
                    <td className="mono small muted">{p.id}</td>
                    <td className="actions">
                      {can("operator") ? (
                        <Button size="sm" variant="danger" onClick={() => setKick(p)}>
                          Kick
                        </Button>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="Nobody online" />
        )}
      </Card>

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
      {kick ? <KickModal player={kick} onClose={() => setKick(null)} onDone={reloadOnline} /> : null}
    </div>
  );
}

function KickModal({ player, onClose, onDone }: { player: any; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [msg, setMsg] = useState("Kicked by an operator");
  const { busy, run } = useAction();
  return (
    <Modal
      title={`Kick ${player.name}?`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="danger"
            busy={busy}
            onClick={async () => {
              if (await run(() => post(`/instances/${id}/players/kick`, { name: player.name, id: player.id, message: msg }), `Kicked ${player.name}`)) {
                onDone();
                onClose();
              }
            }}
          >
            Kick
          </Button>
        </>
      }
    >
      <Field label="Message shown to the player">
        <input className="input" value={msg} onChange={(e) => setMsg(e.target.value)} maxLength={256} />
      </Field>
    </Modal>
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
