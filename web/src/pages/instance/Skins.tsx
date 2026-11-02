// Skins page: built-in skin restoring of the mcrs server (docs/skins.md). Master switch,
// every [skins] option (field errors inline), MineSkin API key as a write-only secret, and
// per-player skins (Mojang username, URL, PNG upload, reset, clear). Official-server
// instances get an honest "unsupported" card.
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { ApiError, api, enc, get, post, upload } from "../../api";
import { Badge, Button, Card, Confirm, Empty, Field, Modal, Notice, Seg, Switch, Unsupported, useAction, useLoad, useToast } from "../../components/ui";
import { useInst } from "../Instance";
import { Head } from "./playerui";

export const JAVA_UNSUPPORTED = "Built-in skin restoring is only available on the mcrs server";
const REDACTED = "********";

type FieldDef = { path: string; label: string; type: "bool" | "int" | "text" | "list" | "enum" | "secret"; hint?: string; min?: number; max?: number; values?: string[] };
type Group = { title: string; fields: FieldDef[] };

const GROUPS: Group[] = [
  {
    title: "Command",
    fields: [
      { path: "command.enabled", label: "/skin command enabled", type: "bool" },
      { path: "command.permission_level", label: "Permission level for /skin on yourself", type: "int", min: 0, max: 4 },
      { path: "command.targets_permission_level", label: "Permission level for other targets", type: "int", min: 0, max: 4 },
    ],
  },
  {
    title: "Join",
    fields: [
      { path: "join.refresh_skin", label: "Re-fetch saved skins on join", type: "bool" },
      { path: "join.skip_refresh_providers", label: "Providers not refreshed on join", type: "list", hint: "comma-separated provider names" },
      { path: "join.apply_delay", label: "Apply delay (ticks)", type: "int", min: 0, max: 1200 },
      { path: "join.auto_fetch.enabled", label: "Auto-fetch for players without a skin", type: "bool", hint: "offline-mode servers: looks the player's name up at Mojang" },
      { path: "join.auto_fetch.override_existing", label: "Also replace skins players already have", type: "bool" },
      { path: "join.auto_fetch.providers", label: "Auto-fetch providers (in order)", type: "list", hint: "username providers, e.g. mojang" },
    ],
  },
  {
    title: "Storage & network",
    fields: [
      { path: "storage.location", label: "Storage location", type: "enum", values: ["world", "global"], hint: "world: <world>/skinrestorer; global: the directory below" },
      { path: "storage.global_directory", label: "Global directory", type: "text", hint: "relative to the server directory" },
      { path: "request.timeout", label: "Request timeout (s)", type: "int", min: 1, max: 300, hint: "also bounds how long a login waits" },
      { path: "request.proxy", label: "HTTP proxy", type: "text", hint: "host:port, empty = direct" },
      { path: "request.user_agent", label: "User agent", type: "text", hint: "empty = mcrs/<version>" },
    ],
  },
  {
    title: "Mojang provider",
    fields: [
      { path: "providers.mojang.enabled", label: "Offered by /skin set", type: "bool" },
      { path: "providers.mojang.name", label: "Name", type: "text" },
      { path: "providers.mojang.cache.enabled", label: "Cache", type: "bool" },
      { path: "providers.mojang.cache.duration", label: "Cache duration (s)", type: "int", min: 0 },
    ],
  },
  {
    title: "MineSkin (skins from URLs and uploads)",
    fields: [
      { path: "providers.mineskin.enabled", label: "Offered by /skin set", type: "bool" },
      { path: "providers.mineskin.name", label: "Name", type: "text" },
      { path: "providers.mineskin.api_key", label: "MineSkin API key", type: "secret", hint: "stored in mcrs.toml; never shown again" },
      { path: "providers.mineskin.allowed_domains", label: "Allowed image domains", type: "list", hint: "e.g. example.com, *.imgur.com; empty = any public host" },
      { path: "providers.mineskin.cache.enabled", label: "Cache", type: "bool" },
      { path: "providers.mineskin.cache.duration", label: "Cache duration (s)", type: "int", min: 0 },
    ],
  },
  {
    title: "Ely.by provider",
    fields: [
      { path: "providers.ely_by.enabled", label: "Offered by /skin set", type: "bool", hint: "vanilla clients reject Ely.by signatures (authlib-injector setups only)" },
      { path: "providers.ely_by.name", label: "Name", type: "text" },
      { path: "providers.ely_by.cache.enabled", label: "Cache", type: "bool" },
      { path: "providers.ely_by.cache.duration", label: "Cache duration (s)", type: "int", min: 0 },
    ],
  },
  {
    title: "Collection provider",
    fields: [
      { path: "providers.collection.enabled", label: "Offered by /skin set", type: "bool" },
      { path: "providers.collection.name", label: "Name", type: "text" },
      { path: "providers.collection.directory", label: "Pre-signed skins directory", type: "text", hint: "relative to <server>/skinrestorer" },
      { path: "providers.collection.cache.enabled", label: "Cache", type: "bool" },
      { path: "providers.collection.cache.duration", label: "Cache duration (s)", type: "int", min: 0 },
    ],
  },
];

const getPath = (o: any, p: string) => p.split(".").reduce((a, k) => (a == null ? undefined : a[k]), o);
function setPath(o: any, p: string, v: unknown): any {
  const keys = p.split(".");
  const out = structuredClone(o ?? {});
  let cur = out;
  keys.slice(0, -1).forEach((k) => {
    cur[k] = cur[k] ?? {};
    cur = cur[k];
  });
  cur[keys[keys.length - 1]] = v;
  return out;
}
type Mode = "auto" | "on" | "off";
type Effective = { active: boolean; reason: string; online_mode: boolean | null };
const MODES: Mode[] = ["auto", "on", "off"];
const MODE_LABEL: Record<Mode, string> = { auto: "Auto (recommended)", on: "On", off: "Off" };
const modeOf = (v: unknown): Mode => (v === true ? "on" : v === false ? "off" : "auto");
/** Fallback when the server/panel did not report the effective state (older builds). */
const effectiveOf = (m: Mode, online: boolean | null | undefined): Effective => {
  const o = online ?? null;
  if (m === "on") return { active: true, reason: "forced on", online_mode: o };
  if (m === "off") return { active: false, reason: "forced off", online_mode: o };
  if (o === null) return { active: false, reason: "auto: online-mode unknown", online_mode: o };
  return o
    ? { active: false, reason: "Inactive because online-mode is on (Mojang already provides skins)", online_mode: o }
    : { active: true, reason: "Active because online-mode is off (players would otherwise appear as Steve/Alex)", online_mode: o };
};

/** `join.auto_fetch.providers[1]` → `join.auto_fetch.providers`. */
const baseField = (f: string) => f.replace(/\[\d+\].*$/, "");

export function SkinsTab() {
  const { d, id, can } = useInst();
  if (d.kind !== "rust") {
    return (
      <Card title="Skins">
        <Unsupported title={JAVA_UNSUPPORTED} reason="The official server has no built-in skin restorer. Players keep the skins Mojang gives them (online mode), or appear as Steve/Alex (offline mode)." />
      </Card>
    );
  }
  return <SkinsRust key={id + d.status} running={d.status === "running"} transitional={["starting", "stopping"].includes(d.status)} canOp={can("operator")} canAdmin={can("admin")} />;
}

function SkinsRust({ running, transitional, canOp, canAdmin }: { running: boolean; transitional: boolean; canOp: boolean; canAdmin: boolean }) {
  const { id } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/skins`), [id]);
  const [busy, setBusy] = useState(false);
  const [confirmOff, setConfirmOff] = useState<null | Mode>(null);
  const toast = useToast();
  if (err && !data) return <Notice kind="bad">{err}</Notice>;
  if (!data) return <div className="muted">Loading…</div>;
  // `[skins] enabled`: true / false / "auto" (default: active exactly when online-mode=false)
  const mode: Mode = modeOf(data.config?.enabled);
  const eff: Effective = data.effective ?? effectiveOf(mode, data.online_mode);
  const activeAfter = (m: Mode) => m === "on" || (m === "auto" && eff.online_mode === false);

  const choose = async (m: Mode) => {
    if (m === mode) return;
    if (eff.active && !activeAfter(m) && !confirmOff) {
      setConfirmOff(m);
      return;
    }
    setBusy(true);
    try {
      const r = await post(`/instances/${id}/skins/enabled`, { enabled: m === "auto" ? "auto" : m === "on" });
      const e: Effective | undefined = r.effective;
      toast("ok", `Built-in skin restoring set to ${MODE_LABEL[m]}${e ? ` — ${e.active ? "active" : "inactive"}` : ""}${r.source === "live" ? " (applied live)" : " (saved to mcrs.toml)"}`);
      reload();
    } catch (e: any) {
      toast("bad", e?.message ?? String(e));
    } finally {
      setBusy(false);
      setConfirmOff(null);
    }
  };

  return (
    <div className="stack">
      <Card>
        <div className="skins-hero">
          <div className="grow">
            <div className="row">
              <h2 style={{ margin: 0 }}>Built-in skin restoring</h2>
              <Badge kind={eff.active ? "ok" : ""} title={eff.reason}>{eff.active ? "ACTIVE" : "INACTIVE"}</Badge>
              <Badge kind={data.source === "live" ? "info" : ""} title={data.source === "live" ? "changes are applied by the running server" : "the server is stopped: mcrs.toml is edited directly"}>
                {data.source === "live" ? "live" : "mcrs.toml"}
              </Badge>
            </div>
            <p className="muted small" style={{ margin: "6px 0 0" }}>
              Native replacement for the SkinRestorer mod: gives each player their own Mojang-signed skin (offline-mode servers show everyone as Steve/Alex otherwise) and lets operators set skins.
              Turning it off restores every online player's own textures; saved skins are kept.
            </p>
            <p className="small" style={{ margin: "6px 0 0" }}>
              <strong>{eff.active ? "Active" : "Inactive"}</strong> — {eff.reason}
            </p>
          </div>
          <div className="stack" style={{ gap: 4, alignItems: "flex-end" }}>
            {canOp && !transitional && !busy ? (
              <Seg<Mode> label="Built-in skin restoring" value={mode} onChange={choose} options={MODES.map((m) => ({ value: m, label: MODE_LABEL[m] }))} />
            ) : (
              <Badge>{MODE_LABEL[mode]}</Badge>
            )}
            <span className="muted small">Auto = on exactly when online-mode is off</span>
          </div>
        </div>
        {!canOp ? <div className="muted small" style={{ marginTop: 8 }}>Switching needs the operator role.</div> : null}
        {transitional ? <div className="muted small" style={{ marginTop: 8 }}>The server is starting or stopping; try again shortly.</div> : null}
        {data.warnings?.length ? (
          <div style={{ marginTop: 10 }}>
            <Notice kind="warn">
              {data.warnings.map((w: any) => (
                <div key={w.field + w.message}>
                  <code>{w.field}</code>: {w.message}
                </div>
              ))}
            </Notice>
          </div>
        ) : null}
      </Card>

      <PlayerSkins skins={data.skins ?? []} running={running} canOp={canOp} onChanged={reload} />

      <Options config={data.config} source={data.source} canAdmin={canAdmin} transitional={transitional} onSaved={reload} />

      {confirmOff ? (
        <Confirm
          title={`Switch built-in skin restoring to ${MODE_LABEL[confirmOff]}?`}
          body={
            (confirmOff === "auto" ? "online-mode is on, so Auto makes it inactive. " : "") +
            (running ? "Online players get their own textures back immediately (default Steve/Alex on offline-mode servers). Saved skins stay on disk and come back when it is active again." : "Takes effect when the server starts. Saved skins stay on disk.")
          }
          confirmLabel="Switch"
          danger
          onConfirm={() => choose(confirmOff)}
          onClose={() => setConfirmOff(null)}
        />
      ) : null}
    </div>
  );
}

function Options({ config, source, canAdmin, transitional, onSaved }: { config: any; source: string; canAdmin: boolean; transitional: boolean; onSaved: () => void }) {
  const { id } = useInst();
  const [draft, setDraft] = useState<any>(config);
  const [errors, setErrors] = useState<{ field: string; message: string }[]>([]);
  const [keyEdit, setKeyEdit] = useState<null | string>(null);
  const { busy, run } = useAction();
  useEffect(() => setDraft(config), [config]);
  const dirty = JSON.stringify(draft) !== JSON.stringify(config) || keyEdit !== null;
  const errFor = (path: string) => errors.filter((e) => baseField(e.field) === path).map((e) => e.message).join("; ") || null;
  const known = new Set(GROUPS.flatMap((g) => g.fields.map((f) => f.path)));
  const orphan = errors.filter((e) => !known.has(baseField(e.field)));
  const keyStored = getPath(config, "providers.mineskin.api_key") === REDACTED;

  const save = async () => {
    let body = draft;
    if (keyEdit !== null) body = setPath(body, "providers.mineskin.api_key", keyEdit);
    setErrors([]);
    try {
      await api("PUT", `/instances/${id}/skins/config`, { config: body });
      setKeyEdit(null);
      onSaved();
      return true;
    } catch (e: any) {
      if (e instanceof ApiError && e.code === "validation") {
        // field errors come back from the server (live) or from the panel (mcrs.toml)
        setErrors(e.fields ?? [{ field: "", message: e.message }]);
      }
      throw e;
    }
  };

  const input = (f: FieldDef): ReactNode => {
    const v = getPath(draft, f.path);
    const dis = !canAdmin;
    const set = (x: unknown) => setDraft((d: any) => setPath(d, f.path, x));
    const e = errFor(f.path);
    switch (f.type) {
      case "bool":
        return (
          <label className="opt-bool" key={f.path}>
            <Switch checked={!!v} disabled={dis} onChange={set} label={f.label} />
            <span>
              {f.label}
              {f.hint ? <span className="hint"> — {f.hint}</span> : null}
              {e ? <span className="err"> {e}</span> : null}
            </span>
          </label>
        );
      case "int":
        return (
          <Field key={f.path} label={f.label} hint={f.hint ?? (f.min != null ? `${f.min}${f.max != null ? ` – ${f.max}` : "+"}` : undefined)} error={e}>
            <input className={`input mono ${e ? "invalid" : ""}`} type="number" min={f.min} max={f.max} disabled={dis} value={v ?? ""} onChange={(ev) => set(ev.target.value === "" ? null : Number(ev.target.value))} />
          </Field>
        );
      case "text":
        return (
          <Field key={f.path} label={f.label} hint={f.hint} error={e}>
            <input className={`input ${e ? "invalid" : ""}`} disabled={dis} value={v ?? ""} onChange={(ev) => set(ev.target.value)} />
          </Field>
        );
      case "enum":
        return (
          <Field key={f.path} label={f.label} hint={f.hint} error={e}>
            <select className="input" disabled={dis} value={v ?? ""} onChange={(ev) => set(ev.target.value)}>
              {f.values!.map((x) => (
                <option key={x}>{x}</option>
              ))}
            </select>
          </Field>
        );
      case "list":
        return (
          <Field key={f.path} label={f.label} hint={f.hint} error={e}>
            <ListInput value={Array.isArray(v) ? v : []} disabled={dis} invalid={!!e} onChange={set} />
          </Field>
        );
      case "secret":
        return (
          <Field key={f.path} label={f.label} hint={f.hint} error={e}>
            {keyEdit === null ? (
              <div className="row">
                <Badge kind={keyStored ? "ok" : ""}>{keyStored ? "key stored" : "no key"}</Badge>
                {canAdmin ? (
                  <>
                    <Button size="sm" onClick={() => setKeyEdit("")}>
                      {keyStored ? "Replace" : "Set key"}
                    </Button>
                    {keyStored ? (
                      <Button size="sm" variant="ghost" onClick={() => setKeyEdit("")} title="Save with an empty key to remove it">
                        Remove
                      </Button>
                    ) : null}
                  </>
                ) : null}
              </div>
            ) : (
              <div className="row">
                <input className="input mono" type="password" autoComplete="new-password" placeholder={keyStored ? "new key (empty = remove)" : "MineSkin API key"} value={keyEdit} onChange={(ev) => setKeyEdit(ev.target.value)} />
                <Button size="sm" variant="ghost" onClick={() => setKeyEdit(null)}>
                  Keep current
                </Button>
              </div>
            )}
          </Field>
        );
    }
  };

  return (
    <Card
      title="Options"
      actions={
        canAdmin ? (
          <div className="row">
            <Button variant="ghost" disabled={!dirty || busy} onClick={() => (setDraft(config), setErrors([]), setKeyEdit(null))}>
              Revert
            </Button>
            <Button variant="primary" busy={busy} disabled={!dirty || transitional} onClick={() => run(save, source === "live" ? "Skins options applied" : "Saved to mcrs.toml")}>
              Save
            </Button>
          </div>
        ) : (
          <span className="muted small">Read-only: changing options needs the admin role</span>
        )
      }
    >
      <div className="stack">
        {orphan.length ? (
          <Notice kind="bad">
            {orphan.map((e) => (
              <div key={e.field + e.message}>
                {e.field ? <code>{e.field}</code> : null} {e.message}
              </div>
            ))}
          </Notice>
        ) : null}
        <div className="muted small">
          {source === "live" ? "Saving sends the options to the running server, which validates, applies and writes them to mcrs.toml." : "The server is stopped: saving rewrites only the [skins] table of mcrs.toml (other settings and comments are kept)."} Collection sources ({(getPath(draft, "providers.collection.sources") ?? []).length}) are kept as they are; edit them in mcrs.toml.
        </div>
        <div className="opt-groups">
          {GROUPS.map((g) => (
            <section key={g.title} className="opt-group">
              <h3>{g.title}</h3>
              <div className="stack">{g.fields.map(input)}</div>
            </section>
          ))}
        </div>
      </div>
    </Card>
  );
}

function ListInput({ value, onChange, disabled, invalid }: { value: string[]; onChange: (v: string[]) => void; disabled?: boolean; invalid?: boolean }) {
  const [text, setText] = useState(value.join(", "));
  useEffect(() => setText(value.join(", ")), [value.join(",")]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <input
      className={`input ${invalid ? "invalid" : ""}`}
      disabled={disabled}
      value={text}
      onChange={(e) => {
        setText(e.target.value);
        onChange(e.target.value.split(",").map((s) => s.trim()).filter(Boolean));
      }}
    />
  );
}

// ---------------------------------------------------------------------------------------------
// Per-player skins

type SkinRow = { name: string; uuid?: string; online: boolean; url?: string | null; model?: string | null; provider?: string; argument?: string | null; hasSaved: boolean };

function PlayerSkins({ skins, running, canOp, onChanged }: { skins: any[]; running: boolean; canOp: boolean; onChanged: () => void }) {
  const { id } = useInst();
  const [online, reloadOnline] = useLoad<any>(() => (running ? get(`/instances/${id}/players/live`) : Promise.resolve({ players: [] })), [id, running, skins], 15000);
  const [dialog, setDialog] = useState<{ row: SkinRow; mode: "set" | "upload" } | null>(null);
  const [confirm, setConfirm] = useState<{ row: SkinRow; what: "reset" | "clear" } | null>(null);
  const [addName, setAddName] = useState("");
  const toast = useToast();
  const rows: SkinRow[] = useMemo(() => {
    const m = new Map<string, SkinRow>();
    for (const p of online?.players ?? []) {
      m.set((p.uuid ?? p.name).toLowerCase(), { name: p.name, uuid: p.uuid, online: true, url: p.skin?.url, model: p.skin?.model, hasSaved: false });
    }
    for (const s of skins) {
      const key = (s.uuid ?? "").toLowerCase();
      const cur = m.get(key);
      const row: SkinRow = {
        name: s.name ?? cur?.name ?? s.uuid,
        uuid: s.uuid,
        online: !!cur,
        // online: what the server shows right now (e.g. own textures while disabled)
        url: cur ? cur.url : s.textures?.skin_url,
        model: cur ? cur.model : s.textures?.model,
        provider: s.provider,
        argument: s.argument,
        hasSaved: true,
      };
      m.set(key, row);
    }
    return [...m.values()].sort((a, b) => Number(b.online) - Number(a.online) || a.name.localeCompare(b.name));
  }, [online, skins]);
  const act = !running ? "Start the server to change skins (the server fetches, signs and applies them)." : !canOp ? "Changing skins needs the operator role." : null;

  const doConfirm = async () => {
    if (!confirm) return;
    try {
      const r = await post(`/instances/${id}/skins/players/${enc(confirm.row.uuid ?? confirm.row.name)}/${confirm.what}`, {});
      toast("ok", confirm.what === "reset" ? (r.changed === false ? `${confirm.row.name}: no saved skin to reset` : `${confirm.row.name}: back to their own skin`) : `${confirm.row.name}: skin cleared (default Steve/Alex)`);
      onChanged();
      reloadOnline();
    } catch (e: any) {
      toast("bad", e?.message ?? String(e));
    }
  };

  return (
    <Card
      title="Player skins"
      actions={
        act ? null : (
          <form
            className="row"
            onSubmit={(e) => {
              e.preventDefault();
              if (/^[A-Za-z0-9_]{1,16}$/.test(addName)) setDialog({ row: { name: addName, online: false, hasSaved: false }, mode: "set" });
              else toast("bad", "Player names are 1–16 characters of A–Z, a–z, 0–9 and _");
            }}
          >
            <input className="input" style={{ width: 170 }} placeholder="Player name" value={addName} onChange={(e) => setAddName(e.target.value)} aria-label="Player name for a new skin" />
            <Button type="submit" size="sm">
              Set skin…
            </Button>
          </form>
        )
      }
      pad={false}
    >
      {act ? (
        <div className="card-body">
          <div className="muted small">{act}</div>
        </div>
      ) : null}
      {rows.length ? (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Player</th>
                <th>Skin</th>
                <th>Source</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.uuid ?? r.name}>
                  <td>
                    <div className="row nowrap">
                      <Head inst={id} url={r.url} name={r.name} size={32} />
                      <div>
                        {r.name} {r.online ? <Badge kind="ok">online</Badge> : null}
                        <div className="mono small muted ellipsis" style={{ maxWidth: 200 }}>{r.uuid}</div>
                      </div>
                    </div>
                  </td>
                  <td className="small">{r.url ? `${r.model ?? "classic"} model` : <span className="muted">default (Steve/Alex)</span>}</td>
                  <td className="small">{r.hasSaved ? <><Badge>{r.provider}</Badge> {r.argument ? <span className="mono ellipsis" style={{ maxWidth: 220, display: "inline-block", verticalAlign: "bottom" }}>{r.argument}</span> : null}</> : <span className="muted">own / none saved</span>}</td>
                  <td className="actions">
                    {!act ? (
                      <div className="row nowrap" style={{ justifyContent: "flex-end" }}>
                        <Button size="sm" onClick={() => setDialog({ row: r, mode: "set" })}>
                          Set…
                        </Button>
                        <Button size="sm" onClick={() => setDialog({ row: r, mode: "upload" })}>
                          Upload…
                        </Button>
                        <Button size="sm" variant="ghost" disabled={!r.hasSaved} title={r.hasSaved ? "restore the player's own skin" : "no saved skin"} onClick={() => setConfirm({ row: r, what: "reset" })}>
                          Reset
                        </Button>
                        <Button size="sm" variant="danger" onClick={() => setConfirm({ row: r, what: "clear" })}>
                          Clear
                        </Button>
                      </div>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <Empty title="No players or saved skins yet" />
      )}
      {dialog ? <SkinDialog row={dialog.row} mode={dialog.mode} onClose={() => setDialog(null)} onDone={() => (onChanged(), reloadOnline())} /> : null}
      {confirm ? (
        <Confirm
          title={confirm.what === "reset" ? `Reset ${confirm.row.name}'s skin?` : `Clear ${confirm.row.name}'s skin?`}
          body={confirm.what === "reset" ? "Deletes the saved skin and gives the player their own skin back." : "Saves an empty skin: the player appears as the default Steve/Alex."}
          danger={confirm.what === "clear"}
          confirmLabel={confirm.what === "reset" ? "Reset" : "Clear"}
          onConfirm={doConfirm}
          onClose={() => setConfirm(null)}
        />
      ) : null}
    </Card>
  );
}

/** Client-side check of a skin PNG (the panel and the server check again). */
async function checkPng(file: File): Promise<string | null> {
  if (file.size > 1024 * 1024) return "the file is larger than 1 MiB";
  const head = new Uint8Array(await file.slice(0, 24).arrayBuffer());
  const sig = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  if (!sig.every((b, i) => head[i] === b)) return "not a PNG file";
  const dv = new DataView(head.buffer);
  const w = dv.getUint32(16), h = dv.getUint32(20);
  if (w !== 64 || (h !== 64 && h !== 32)) return `the image is ${w}×${h}; skins are 64×64 or 64×32`;
  return null;
}

function SkinDialog({ row, mode, onClose, onDone }: { row: SkinRow; mode: "set" | "upload"; onClose: () => void; onDone: () => void }) {
  const { id } = useInst();
  const [source, setSource] = useState<"mojang" | "url">("mojang");
  const [value, setValue] = useState("");
  const [variant, setVariant] = useState<"auto" | "classic" | "slim">("auto");
  const [file, setFile] = useState<File | null>(null);
  const [fileErr, setFileErr] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const toast = useToast();
  const target = enc(row.uuid ?? row.name);

  const submit = async () => {
    setErr(null);
    setBusy(true);
    try {
      let r: any;
      if (mode === "upload") {
        if (!file || fileErr) throw new Error(fileErr ?? "choose a PNG file");
        const q = variant === "auto" ? "" : `?variant=${variant}`;
        r = await upload(`/instances/${id}/skins/players/${target}/upload${q}`, file);
      } else {
        if (source === "mojang" && !/^[A-Za-z0-9_]{1,16}$/.test(value)) throw new Error("Mojang usernames are 1–16 characters of A–Z, a–z, 0–9 and _");
        if (source === "url" && !/^https?:\/\/\S+$/i.test(value)) throw new Error("enter an http(s) URL of a 64×64 PNG skin");
        r = await post(`/instances/${id}/skins/players/${target}/set`, { source, value, variant: source === "url" && variant !== "auto" ? variant : undefined });
      }
      toast("ok", r?.changed === false ? `${row.name} already has this skin` : `Skin set for ${row.name}${row.online ? " (refreshed for everyone)" : " (applies when they join)"}`);
      onDone();
      onClose();
    } catch (e: any) {
      setErr(e?.message ?? String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title={`${mode === "upload" ? "Upload a skin" : "Set skin"} — ${row.name}`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" busy={busy} onClick={submit}>
            {mode === "upload" ? "Upload & apply" : "Apply"}
          </Button>
        </>
      }
    >
      <div className="stack">
        {mode === "set" ? (
          <>
            <Seg value={source} onChange={setSource} label="Source" options={[{ value: "mojang", label: "Mojang username" }, { value: "url", label: "Image URL" }]} />
            <Field
              label={source === "mojang" ? "Minecraft username" : "Skin image URL"}
              hint={source === "mojang" ? "Uses that account's current skin, signed by Mojang." : "The server downloads the PNG (public hosts only, allow-list in options) and has it signed by MineSkin."}
            >
              <input className="input mono" value={value} onChange={(e) => setValue(e.target.value.trim())} placeholder={source === "mojang" ? "Notch" : "https://example.com/skin.png"} maxLength={source === "mojang" ? 16 : 2048} autoFocus spellCheck={false} />
            </Field>
          </>
        ) : (
          <Field label="Skin PNG (64×64 or 64×32, at most 1 MiB)" hint="Signed through MineSkin (configure an API key in the options). The image is sent to MineSkin." error={fileErr}>
            <input
              className="input"
              type="file"
              accept="image/png"
              onChange={async (e) => {
                const f = e.target.files?.[0] ?? null;
                setFile(f);
                setFileErr(f ? await checkPng(f) : null);
              }}
            />
          </Field>
        )}
        {mode === "upload" || source === "url" ? (
          <Field label="Arm model">
            <Seg value={variant} onChange={setVariant} label="Model" options={[{ value: "auto", label: "Auto" }, { value: "classic", label: "Classic" }, { value: "slim", label: "Slim" }]} />
          </Field>
        ) : null}
        {err ? <Notice kind="bad">{err}</Notice> : null}
      </div>
    </Modal>
  );
}
