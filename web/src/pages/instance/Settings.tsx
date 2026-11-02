import { useMemo, useState } from "react";
import { del as api_del, get, patch, post, put } from "../../api";
import { useSession } from "../../App";
import { Badge, Button, Card, Diff, Empty, Field, Modal, Notice, Seg, Switch, Unsupported, useAction, useLoad, useToast } from "../../components/ui";
import { useInst } from "../Instance";

type Sub = "properties" | "gamerules" | "mcrs" | "instance" | "profiles";

export function SettingsTab() {
  const { d } = useInst();
  const [sub, setSub] = useState<Sub>("properties");
  return (
    <div className="stack">
      <Seg
        value={sub}
        onChange={setSub}
        label="Settings section"
        options={[
          { value: "properties", label: "server.properties" },
          { value: "gamerules", label: "Game rules" },
          { value: "mcrs", label: "mcrs.toml" },
          { value: "instance", label: "Instance & resources" },
          { value: "profiles", label: "Import / export" },
        ]}
      />
      {sub === "properties" && <PropertiesEditor />}
      {sub === "gamerules" && <GameRules />}
      {sub === "mcrs" && (d.kind === "rust" ? <McrsToml /> : <Unsupported title="mcrs.toml" reason={d.features?.mcrs_toml?.reason} />)}
      {sub === "instance" && <InstanceConfig />}
      {sub === "profiles" && <Profiles />}
    </div>
  );
}

// ---------------------------------------------------------------------------------------------

function PropInput({ def, value, onChange, disabled }: { def: any; value: string; onChange: (v: string) => void; disabled?: boolean }) {
  const k = def?.kind?.type;
  if (k === "bool") return <Switch checked={value === "true"} onChange={(v) => onChange(v ? "true" : "false")} disabled={disabled} label={def.key} />;
  if (k === "enum")
    return (
      <select className="input" value={def.kind.values.includes(value) ? value : (def.kind.values[+value] ?? value)} onChange={(e) => onChange(e.target.value)} disabled={disabled} aria-label={def.key}>
        {def.kind.values.map((v: string) => (
          <option key={v}>{v}</option>
        ))}
      </select>
    );
  if (k === "int" || k === "long") return <input className="input num" inputMode="numeric" value={value} onChange={(e) => onChange(e.target.value)} disabled={disabled} aria-label={def.key} />;
  if (k === "json_object") return <textarea className="input" rows={2} value={value} onChange={(e) => onChange(e.target.value)} disabled={disabled} aria-label={def.key} spellCheck={false} />;
  if (k === "password" || k === "secret40") return <input className="input mono" type="password" autoComplete="new-password" value={value} onChange={(e) => onChange(e.target.value)} disabled={disabled} aria-label={def.key} />;
  return <input className="input" value={value} onChange={(e) => onChange(e.target.value)} disabled={disabled} aria-label={def?.key} />;
}

function localError(def: any, v: string, maxView: number): string | null {
  const k = def?.kind;
  if (!k) return null;
  if (k.type === "int") {
    if (!/^[+-]?\d+$/.test(v)) return "integer required";
    let max = k.max;
    if (def.key === "view-distance" || def.key === "simulation-distance") max = Math.max(max, maxView);
    if (+v < k.min || +v > max) return `${k.min}–${max}`;
  }
  if (k.type === "json_object" && v.trim()) {
    try {
      const j = JSON.parse(v);
      if (!j || typeof j !== "object" || Array.isArray(j)) return "JSON object required";
    } catch {
      return "invalid JSON";
    }
  }
  if (k.type === "secret40" && !/^[A-Za-z0-9]{40}$/.test(v)) return "40 letters/digits";
  return null;
}

function PropertiesEditor() {
  const { id, can, d } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/properties`), [id]);
  const [edits, setEdits] = useState<Record<string, string | null>>({});
  const [q, setQ] = useState("");
  const [preview, setPreview] = useState<any>(null);
  const [applyLive, setApplyLive] = useState(true);
  const { busy, run } = useAction();
  const toast = useToast();
  const admin = can("admin");

  const values = useMemo(() => Object.fromEntries((data?.entries ?? []).map((e: any) => [e.key, e.value])), [data]);
  const schemaKeys = useMemo(() => new Set((data?.schema ?? []).map((p: any) => p.key)), [data]);
  const groups = useMemo(() => {
    const g: Record<string, any[]> = {};
    for (const p of data?.schema ?? []) {
      if (q && !(p.key.includes(q.toLowerCase()) || p.description.toLowerCase().includes(q.toLowerCase()))) continue;
      (g[p.category] ??= []).push(p);
    }
    return g;
  }, [data, q]);
  if (err) return <Notice kind="bad">{err}</Notice>;
  if (!data) return <div className="muted">Loading…</div>;
  const unknown = (data.entries ?? []).filter((e: any) => !schemaKeys.has(e.key));
  const changed = Object.keys(edits);
  const errors = Object.fromEntries(
    changed.map((k) => [k, edits[k] == null ? null : localError(data.schema.find((p: any) => p.key === k), edits[k] as string, data.max_view_distance)]).filter((x) => x[1]),
  );

  return (
    <div className="stack">
      <div className="row">
        <input className="input" style={{ maxWidth: 320 }} placeholder="Search keys and descriptions…" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search properties" />
        <span className="muted small">
          {data.exists ? `${data.entries.length} keys in server.properties` : "server.properties does not exist yet (created on first start)"}
          {d.status === "running" ? " · keys marked live can be applied without a restart" : ""}
        </span>
        <span className="spacer" />
        {changed.length ? (
          <>
            <Button variant="ghost" onClick={() => setEdits({})}>
              Discard ({changed.length})
            </Button>
            <Button
              variant="primary"
              busy={busy}
              disabled={!admin || Object.keys(errors).length > 0}
              onClick={async () => {
                const r = await run(() => post(`/instances/${id}/properties/preview`, { changes: edits }));
                if (r) setPreview(r);
              }}
            >
              Review changes
            </Button>
          </>
        ) : null}
      </div>
      {Object.entries(groups).map(([cat, props]) => (
        <Card key={cat} title={cat[0].toUpperCase() + cat.slice(1).replace("-", " ")} pad={false}>
          {props.map((p: any) => {
            const cur = p.key in edits ? (edits[p.key] ?? "") : (values[p.key] ?? p.default);
            const isChanged = p.key in edits;
            const managed = data.managed_keys.includes(p.key);
            return (
              <div key={p.key} className={`prop-row ${isChanged ? "changed" : ""}`}>
                <div>
                  <div className="k">{p.key}</div>
                  <div className="d">
                    {p.description} <span className="muted">Default: <code>{p.default || '""'}</code></span>
                    {data.kind === "rust" && data.mcrs_notes?.[p.key] ? <div className="small" style={{ color: "var(--warn)" }}>{data.mcrs_notes[p.key]}</div> : null}
                  </div>
                </div>
                <div>
                  <PropInput
                    def={p}
                    value={String(cur)}
                    disabled={!admin || managed}
                    onChange={(v) =>
                      setEdits((e) => {
                        const n = { ...e };
                        if (v === (values[p.key] ?? null)) delete n[p.key];
                        else n[p.key] = v;
                        return n;
                      })
                    }
                  />
                  {errors[p.key] ? <div className="err small" style={{ color: "var(--bad)" }}>{errors[p.key]}</div> : null}
                </div>
                <div className="tags">
                  {managed ? <Badge kind="info" title="Set by the panel on every start">panel-managed</Badge> : data.effects?.[p.key] === "live" ? <Badge kind="ok" title={p.rpc_set?.[0]}>live</Badge> : data.effects?.[p.key] === "new_world" ? <Badge title="Only read when a new world is created; an existing world keeps its own settings">new worlds only</Badge> : <Badge title="Read at startup: takes effect after a restart">restart</Badge>}
                  {data.kind === "rust" && data.mcrs_notes?.[p.key] ? <Badge kind="warn" title={data.mcrs_notes[p.key]}>not effective on mcrs</Badge> : null}
                  {!(p.key in values) ? <Badge>unset</Badge> : null}
                </div>
              </div>
            );
          })}
        </Card>
      ))}
      {unknown.length ? (
        <Card title="Other keys (not part of vanilla 26.3)" pad={false}>
          {unknown.map((e: any) => (
            <div key={e.key} className="prop-row">
              <div className="k">{e.key}</div>
              <div className="mono small">{e.value}</div>
              <div className="tags">
                {admin ? (
                  <Button size="sm" variant="ghost" onClick={() => setEdits((x) => ({ ...x, [e.key]: null }))}>
                    Remove
                  </Button>
                ) : null}
              </div>
            </div>
          ))}
        </Card>
      ) : null}
      {preview ? (
        <Modal
          title="Review server.properties changes"
          wide
          onClose={() => setPreview(null)}
          footer={
            <>
              {d.status === "running" && preview.live_applicable?.length ? (
                <label className="check small" style={{ marginRight: "auto" }}>
                  <input type="checkbox" checked={applyLive} onChange={(e) => setApplyLive(e.target.checked)} /> Apply {preview.live_applicable.length} live-capable key(s) to the running server now
                </label>
              ) : null}
              <Button variant="ghost" onClick={() => setPreview(null)}>
                Back
              </Button>
              <Button
                variant="primary"
                busy={busy}
                disabled={Object.keys(preview.errors ?? {}).length > 0}
                onClick={async () => {
                  const r = await run(() => put(`/instances/${id}/properties`, { changes: edits, apply_live: applyLive }));
                  if (r) {
                    const fails = Object.entries(r.applied_live ?? {}).filter(([, v]: any) => !v.ok);
                    toast(fails.length ? "warn" : "ok", `Saved${Object.keys(r.applied_live ?? {}).length ? `, ${Object.keys(r.applied_live).length - fails.length} applied live` : ""}${r.restart_required?.length ? `; restart needed for ${r.restart_required.join(", ")}` : ""}${r.new_world_only?.length ? `; only affects new worlds: ${r.new_world_only.join(", ")}` : ""}`);
                    setEdits({});
                    setPreview(null);
                    reload();
                  }
                }}
              >
                Save
              </Button>
            </>
          }
        >
          <div className="stack">
            {Object.entries(preview.errors ?? {}).map(([k, v]: any) => (
              <Notice kind="bad" key={k}>
                <code>{k}</code>: {v}
              </Notice>
            ))}
            <Diff lines={preview.diff} />
          </div>
        </Modal>
      ) : null}
    </div>
  );
}

// ---------------------------------------------------------------------------------------------

function GameRules() {
  const { id, can, d } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/gamerules`), [id, d.status]);
  const [q, setQ] = useState("");
  const { busy, run } = useAction();
  if (err) return <Notice kind="bad">{err}</Notice>;
  if (!data) return <div className="muted">Loading…</div>;
  const values: Record<string, any> = Object.fromEntries((data.rules ?? []).map((r: any) => [r.key.replace("minecraft:", ""), r.value]));
  const groups: Record<string, any[]> = {};
  for (const r of data.schema) {
    if (q && !r.key.includes(q.toLowerCase().replace(/ /g, "_"))) continue;
    (groups[r.category] ??= []).push(r);
  }
  const editable = can("admin") && data.source !== "none" && !["starting", "stopping"].includes(d.status);
  const set = async (key: string, value: any) => {
    if (await run(() => put(`/instances/${id}/gamerules`, { key, value }), `${key} = ${value}`)) reload();
  };
  return (
    <div className="stack">
      <div className="row">
        <input className="input" style={{ maxWidth: 300 }} placeholder="Filter game rules…" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Filter game rules" />
        <Badge kind={data.source.startsWith("management") ? "ok" : "info"}>{data.source}</Badge>
        {data.note ? <span className="muted small">{data.note}</span> : null}
      </div>
      {data.source === "none" ? <Empty title="No world yet">{data.note}</Empty> : null}
      <div className="grid cols-2" style={{ alignItems: "start" }}>
        {Object.entries(groups).map(([cat, rules]) => (
          <Card key={cat} title={cat[0].toUpperCase() + cat.slice(1)} pad={false}>
            {rules.map((r: any) => {
              const v = values[r.key];
              const present = r.key in values;
              return (
                <div key={r.key} className="prop-row" style={{ gridTemplateColumns: "1fr auto" }}>
                  <div>
                    <div className="k">{r.key}</div>
                    <div className="d">
                      default {String(r.default)}
                      {r.type === "int" ? ` · ${r.min}–${r.max === 2147483647 ? "∞" : r.max}` : ""}
                      {r.experimental ? " · experimental feature" : ""}
                      {!present && data.source !== "none" ? " · not present in this world" : ""}
                    </div>
                  </div>
                  <div>
                    {r.type === "bool" ? (
                      <Switch checked={!!(present ? v : r.default)} disabled={!editable || busy || !present} onChange={(x) => set(r.key, x)} label={r.key} />
                    ) : (
                      <IntRule value={present ? v : r.default} min={r.min} max={r.max} disabled={!editable || busy || !present} onSet={(x) => set(r.key, x)} />
                    )}
                  </div>
                </div>
              );
            })}
          </Card>
        ))}
      </div>
    </div>
  );
}

function IntRule({ value, min, max, disabled, onSet }: { value: number; min: number; max: number; disabled: boolean; onSet: (v: number) => void }) {
  const [v, setV] = useState(String(value));
  const n = Number(v);
  const bad = !/^-?\d+$/.test(v) || n < min || n > max;
  return (
    <form
      className="row"
      style={{ gap: 6 }}
      onSubmit={(e) => {
        e.preventDefault();
        if (!bad) onSet(n);
      }}
    >
      <input className={`input num ${bad ? "invalid" : ""}`} style={{ width: 110 }} value={v} onChange={(e) => setV(e.target.value)} disabled={disabled} />
      {String(value) !== v ? (
        <Button size="sm" type="submit" disabled={disabled || bad}>
          Set
        </Button>
      ) : null}
    </form>
  );
}

// ---------------------------------------------------------------------------------------------

function McrsToml() {
  const { id, can } = useInst();
  const [data, reload, err] = useLoad<any>(() => get(`/instances/${id}/mcrs-toml`), [id]);
  const [edits, setEdits] = useState<Record<string, any>>({});
  const [raw, setRaw] = useState<string | null>(null);
  const [preview, setPreview] = useState<any>(null);
  const { busy, run } = useAction();
  if (err) return <Notice kind="bad">{err}</Notice>;
  if (!data) return <div className="muted">Loading…</div>;
  const body = raw != null ? { text: raw } : { changes: edits };
  return (
    <div className="stack">
      <Notice kind="info">
        Engine settings for mcrs (documented in <code>docs/mcrs-toml.md</code>). Unknown sections such as <code>[skins]</code> and comments are preserved. Changes apply on the next restart.
      </Notice>
      {data.parse_error ? <Notice kind="bad">Current file does not parse: {data.parse_error}</Notice> : null}
      <div className="row">
        <Seg value={raw == null ? "form" : "raw"} onChange={(v) => setRaw(v === "raw" ? data.text : null)} options={[{ value: "form", label: "Form" }, { value: "raw", label: "Raw TOML" }]} />
        <span className="spacer" />
        <Button
          variant="primary"
          busy={busy}
          disabled={!can("admin") || (raw == null && !Object.keys(edits).length)}
          onClick={async () => {
            const r = await run(() => post(`/instances/${id}/mcrs-toml/preview`, body));
            if (r) setPreview(r);
          }}
        >
          Review changes
        </Button>
      </div>
      {raw != null ? (
        <textarea className="input" rows={22} value={raw} onChange={(e) => setRaw(e.target.value)} spellCheck={false} aria-label="mcrs.toml" />
      ) : (
        <Card pad={false}>
          {data.schema.filter((k: any) => k.key !== "skins.enabled").map((k: any) => {
            const cur = k.key in edits ? edits[k.key] : (data.values[k.key] ?? null);
            return (
              <div key={k.key} className={`prop-row ${k.key in edits ? "changed" : ""}`}>
                <div>
                  <div className="k">{k.key}</div>
                  <div className="d">
                    {k.description} <span className="muted">Default: <code>{k.default}</code></span>
                  </div>
                </div>
                <div>
                  {k.kind.type === "bool" ? (
                    <Switch checked={(cur ?? k.default === "true") === true} onChange={(v) => setEdits({ ...edits, [k.key]: v })} label={k.key} />
                  ) : (
                    <input className="input num" placeholder={k.default} value={cur ?? ""} onChange={(e) => setEdits({ ...edits, [k.key]: e.target.value === "" ? null : Number(e.target.value) })} aria-label={k.key} />
                  )}
                </div>
                <div className="tags">{data.values[k.key] == null ? <Badge>default</Badge> : null}{k.effective === false ? <Badge kind="warn" title="Accepted by mcrs but without effect">not effective</Badge> : null}</div>
              </div>
            );
          })}
        </Card>
      )}
      {preview ? (
        <Modal
          title="Review mcrs.toml changes"
          wide
          onClose={() => setPreview(null)}
          footer={
            <>
              <Button variant="ghost" onClick={() => setPreview(null)}>
                Back
              </Button>
              <Button
                variant="primary"
                busy={busy}
                disabled={Object.keys(preview.errors ?? {}).length > 0}
                onClick={async () => {
                  if (await run(() => put(`/instances/${id}/mcrs-toml`, body), "mcrs.toml saved (restart to apply)")) {
                    setPreview(null);
                    setEdits({});
                    setRaw(null);
                    reload();
                  }
                }}
              >
                Save
              </Button>
            </>
          }
        >
          {Object.entries(preview.errors ?? {}).map(([k, v]: any) => (
            <Notice kind="bad" key={k}>
              <code>{k}</code>: {v}
            </Notice>
          ))}
          <Diff lines={preview.diff} />
        </Modal>
      ) : null}
    </div>
  );
}

// ---------------------------------------------------------------------------------------------

const lines = (a?: string[]) => (a ?? []).join("\n");
const unlines = (s: string) => s.split("\n").map((x) => x.trim()).filter(Boolean);

function InstanceConfig() {
  const { d, id, can, reload } = useInst();
  const { me } = useSession();
  const c = d.config;
  const [f, setF] = useState<any>(() => ({ ...c, jvm: lines(c.jvm_args), engine: lines(c.engine_args), sargs: lines(c.server_args), envs: Object.entries(c.env ?? {}).map(([k, v]) => `${k}=${v}`).join("\n"), aff: (c.cpu_affinity ?? []).join(",") }));
  const { busy, run } = useAction();
  const admin = can("admin");
  const set = (k: string, v: any) => setF((x: any) => ({ ...x, [k]: v }));
  const setAlert = (k: string, v: any) => setF((x: any) => ({ ...x, alerts: { ...x.alerts, [k]: v } }));
  const optNum = (v: string) => (v === "" ? null : Number(v));
  const caps = me.capabilities;

  const save = async () => {
    const env: Record<string, string> = {};
    for (const l of unlines(f.envs)) {
      const i = l.indexOf("=");
      if (i > 0) env[l.slice(0, i)] = l.slice(i + 1);
    }
    const body: any = {
      name: f.name,
      auto_start: f.auto_start,
      auto_restart: f.auto_restart,
      restart_backoff_initial_secs: +f.restart_backoff_initial_secs,
      restart_backoff_max_secs: +f.restart_backoff_max_secs,
      max_consecutive_restarts: +f.max_consecutive_restarts,
      stop_timeout_secs: +f.stop_timeout_secs,
      term_timeout_secs: +f.term_timeout_secs,
      nice: f.nice === "" || f.nice == null ? null : +f.nice,
      cpu_affinity: f.aff.split(",").map((x: string) => x.trim()).filter(Boolean).map(Number),
      memory_limit_mb: f.memory_limit_mb === "" ? null : f.memory_limit_mb,
      cpu_quota_percent: f.cpu_quota_percent === "" ? null : f.cpu_quota_percent,
      server_args: unlines(f.sargs),
      env,
      tps_probe_secs: +f.tps_probe_secs,
      rpc_port: +f.rpc_port,
      manage_rpc: f.manage_rpc,
      alerts: f.alerts,
    };
    if (d.kind === "java") Object.assign(body, { java_path: f.java_path, server_jar: f.server_jar, xms_mb: +f.xms_mb, xmx_mb: +f.xmx_mb, jvm_args: unlines(f.jvm) });
    else Object.assign(body, { binary: f.binary, engine_args: unlines(f.engine) });
    if (await run(() => patch(`/instances/${id}`, body), "Instance settings saved (process settings apply on next start)")) reload();
  };

  return (
    <div className="stack">
      <div className="grid cols-2" style={{ alignItems: "start" }}>
        <Card title={d.kind === "java" ? "Java runtime" : "mcrs engine"}>
          <div className="stack">
            <Field label="Display name">
              <input className="input" value={f.name} onChange={(e) => set("name", e.target.value)} disabled={!admin} />
            </Field>
            {d.kind === "java" ? (
              <>
                <div className="grid cols-2">
                  <Field label="Java executable">
                    <input className="input mono" value={f.java_path} onChange={(e) => set("java_path", e.target.value)} disabled={!admin} />
                  </Field>
                  <Field label="Server jar">
                    <input className="input mono" value={f.server_jar} onChange={(e) => set("server_jar", e.target.value)} disabled={!admin} />
                  </Field>
                  <Field label="-Xms (MB)">
                    <input className="input num" type="number" value={f.xms_mb} onChange={(e) => set("xms_mb", e.target.value)} disabled={!admin} />
                  </Field>
                  <Field label="-Xmx (MB)">
                    <input className="input num" type="number" value={f.xmx_mb} onChange={(e) => set("xmx_mb", e.target.value)} disabled={!admin} />
                  </Field>
                </div>
                <Field label="Extra JVM arguments (one per line)" hint="e.g. -XX:+UseZGC">
                  <textarea className="input" rows={3} value={f.jvm} onChange={(e) => set("jvm", e.target.value)} disabled={!admin} />
                </Field>
              </>
            ) : (
              <>
                <Field label="mcrs binary">
                  <input className="input mono" value={f.binary} onChange={(e) => set("binary", e.target.value)} disabled={!admin} />
                </Field>
                <Field label="Engine arguments (one per line)">
                  <textarea className="input" rows={3} value={f.engine} onChange={(e) => set("engine", e.target.value)} disabled={!admin} />
                </Field>
              </>
            )}
            <Field label="Extra server arguments (one per line)" hint={d.kind === "java" ? "Appended after nogui" : "Appended after engine arguments"}>
              <textarea className="input" rows={2} value={f.sargs} onChange={(e) => set("sargs", e.target.value)} disabled={!admin} />
            </Field>
            <Field label="Environment (KEY=value per line)">
              <textarea className="input" rows={2} value={f.envs} onChange={(e) => set("envs", e.target.value)} disabled={!admin} />
            </Field>
          </div>
        </Card>
        <div className="stack">
          <Card title="Lifecycle">
            <div className="stack">
              <label className="check">
                <Switch checked={f.auto_start} onChange={(v) => set("auto_start", v)} disabled={!admin} label="Start with the panel" /> Start when the panel starts
              </label>
              <label className="check">
                <Switch checked={f.auto_restart} onChange={(v) => set("auto_restart", v)} disabled={!admin} label="Auto restart" /> Restart automatically after a crash
              </label>
              <div className="grid cols-3">
                <Field label="Backoff start (s)">
                  <input className="input num" type="number" value={f.restart_backoff_initial_secs} onChange={(e) => set("restart_backoff_initial_secs", e.target.value)} disabled={!admin} />
                </Field>
                <Field label="Backoff max (s)">
                  <input className="input num" type="number" value={f.restart_backoff_max_secs} onChange={(e) => set("restart_backoff_max_secs", e.target.value)} disabled={!admin} />
                </Field>
                <Field label="Give up after">
                  <input className="input num" type="number" value={f.max_consecutive_restarts} onChange={(e) => set("max_consecutive_restarts", e.target.value)} disabled={!admin} />
                </Field>
                <Field label="Graceful stop timeout (s)">
                  <input className="input num" type="number" value={f.stop_timeout_secs} onChange={(e) => set("stop_timeout_secs", e.target.value)} disabled={!admin} />
                </Field>
                <Field label="SIGTERM timeout (s)" hint="then SIGKILL">
                  <input className="input num" type="number" value={f.term_timeout_secs} onChange={(e) => set("term_timeout_secs", e.target.value)} disabled={!admin} />
                </Field>
                {d.kind === "java" ? (
                  <Field label="TPS probe (s)" hint="tick query; 0 = off">
                    <input className="input num" type="number" value={f.tps_probe_secs} onChange={(e) => set("tps_probe_secs", e.target.value)} disabled={!admin} />
                  </Field>
                ) : null}
              </div>
            </div>
          </Card>
          <Card title="Resource limits">
            <div className="stack">
              {!caps.systemd_scope ? (
                <Notice kind="warn">cgroup control is unavailable on this host (no systemd user session): memory and CPU-quota limits cannot be enforced. Nice and CPU affinity still work.</Notice>
              ) : !caps.memory_controller || !caps.cpu_controller ? (
                <Notice kind="warn">{caps.notes.join(" ")}</Notice>
              ) : (
                <div className="muted small">Memory and CPU quota are enforced with a transient systemd user scope (cgroup v2).</div>
              )}
              <div className="grid cols-2">
                <Field label="Memory limit (MB)" hint="cgroup MemoryMax; empty = none">
                  <input className="input num" type="number" value={f.memory_limit_mb ?? ""} onChange={(e) => set("memory_limit_mb", optNum(e.target.value))} disabled={!admin || !caps.systemd_scope} />
                </Field>
                <Field label="CPU quota (%)" hint="100 = one core; empty = none">
                  <input className="input num" type="number" value={f.cpu_quota_percent ?? ""} onChange={(e) => set("cpu_quota_percent", optNum(e.target.value))} disabled={!admin || !caps.systemd_scope} />
                </Field>
                <Field label="Nice (-20…19)" hint="Negative values need privileges">
                  <input className="input num" type="number" value={f.nice ?? ""} onChange={(e) => set("nice", e.target.value)} disabled={!admin} />
                </Field>
                <Field label="CPU affinity" hint="e.g. 0,1,2,3; empty = all">
                  <input className="input mono" value={f.aff} onChange={(e) => set("aff", e.target.value)} disabled={!admin} />
                </Field>
              </div>
            </div>
          </Card>
        </div>
      </div>
      <div className="grid cols-2" style={{ alignItems: "start" }}>
        <Card title="Alerts">
          <div className="grid cols-2">
            <Field label="TPS below" hint="empty = off">
              <input className="input num" type="number" step="0.5" value={f.alerts.tps_below ?? ""} onChange={(e) => setAlert("tps_below", optNum(e.target.value))} disabled={!admin} />
            </Field>
            <Field label="…for N samples">
              <input className="input num" type="number" value={f.alerts.tps_samples} onChange={(e) => setAlert("tps_samples", +e.target.value)} disabled={!admin} />
            </Field>
            <Field label="Memory above (MB)" hint="empty = off">
              <input className="input num" type="number" value={f.alerts.memory_above_mb ?? ""} onChange={(e) => setAlert("memory_above_mb", optNum(e.target.value))} disabled={!admin} />
            </Field>
            <Field label="Disk free below (MB)" hint="empty = off">
              <input className="input num" type="number" value={f.alerts.disk_free_below_mb ?? ""} onChange={(e) => setAlert("disk_free_below_mb", optNum(e.target.value))} disabled={!admin} />
            </Field>
          </div>
          <div className="row" style={{ marginTop: 12, gap: 18 }}>
            {[
              ["on_crash", "Crash"],
              ["on_player_join", "Player join"],
              ["on_player_leave", "Player leave"],
            ].map(([k, l]) => (
              <label key={k} className="check">
                <Switch checked={!!f.alerts[k]} onChange={(v) => setAlert(k, v)} disabled={!admin} label={l} /> {l}
              </label>
            ))}
          </div>
        </Card>
        <Card title="Management protocol">
          <div className="stack">
            <label className="check">
              <Switch checked={f.manage_rpc} onChange={(v) => set("manage_rpc", v)} disabled={!admin} label="Manage management server" /> Configure the management server on start (127.0.0.1, no TLS, random secret)
            </label>
            <Field label="Management port" hint="Must be free and unique per instance">
              <input className="input num" type="number" value={f.rpc_port} onChange={(e) => set("rpc_port", e.target.value)} disabled={!admin} />
            </Field>
            {!f.manage_rpc ? <Notice kind="warn">Without the management connection, players/allowlist/gamerules use files only while stopped, and graceful stop falls back to the console.</Notice> : null}
          </div>
        </Card>
      </div>
      {admin ? (
        <div className="row end">
          <Button variant="primary" busy={busy} onClick={save}>
            Save instance settings
          </Button>
        </div>
      ) : null}
      <DangerZone />
    </div>
  );
}

function DangerZone() {
  const { d, id, can } = useInst();
  const s = useSession();
  const [open, setOpen] = useState(false);
  const [files, setFiles] = useState(false);
  const [backups, setBackups] = useState(false);
  const [typed, setTyped] = useState("");
  const { busy, run } = useAction();
  if (!can("admin")) return null;
  return (
    <Card title="Danger zone">
      <div className="row">
        <div style={{ flex: 1 }}>
          <strong>Delete this instance</strong>
          <div className="muted small">Removes it from the panel (jobs, access grants). Files and backups are kept unless you choose otherwise.</div>
        </div>
        <Button variant="danger" onClick={() => setOpen(true)} disabled={["running", "starting", "stopping"].includes(d.status)}>
          Delete instance
        </Button>
      </div>
      {open ? (
        <Modal
          title={`Delete ${d.name}?`}
          onClose={() => setOpen(false)}
          footer={
            <>
              <Button variant="ghost" onClick={() => setOpen(false)}>
                Cancel
              </Button>
              <Button
                variant="danger"
                busy={busy}
                disabled={typed !== id}
                onClick={async () => {
                  if (await run(() => api_del(`/instances/${id}?confirm=${id}&delete_files=${files}&delete_backups=${backups}`), "Instance deleted")) {
                    s.reloadInstances();
                    location.assign("/");
                  }
                }}
              >
                Delete
              </Button>
            </>
          }
        >
          <div className="stack">
            <label className="check">
              <input type="checkbox" checked={files} onChange={(e) => setFiles(e.target.checked)} /> Also delete the instance directory <code>{d.dir}</code>
            </label>
            <label className="check">
              <input type="checkbox" checked={backups} onChange={(e) => setBackups(e.target.checked)} /> Also delete its backups
            </label>
            <Field label={<>Type <code>{id}</code> to confirm</>}>
              <input className="input mono" value={typed} onChange={(e) => setTyped(e.target.value)} />
            </Field>
          </div>
        </Modal>
      ) : null}
    </Card>
  );
}


// ---------------------------------------------------------------------------------------------

function Profiles() {
  const { id, can, reload } = useInst();
  const [profile, setProfile] = useState<any>(null);
  const [preview, setPreview] = useState<any>(null);
  const [err, setErr] = useState<string | null>(null);
  const { busy, run } = useAction();
  return (
    <div className="grid cols-2" style={{ alignItems: "start" }}>
      <Card title="Export configuration profile">
        <div className="stack">
          <div className="muted small">A JSON file with the instance settings (JVM/engine args, limits, alerts, backup policy), all server.properties keys and mcrs.toml. Secrets (management secret, RCON and keystore passwords) are not exported.</div>
          <div>
            <Button
              disabled={!can("admin")}
              onClick={async () => {
                const p = await run(() => get(`/instances/${id}/profile`));
                if (!p) return;
                const url = URL.createObjectURL(new Blob([JSON.stringify(p, null, 2)], { type: "application/json" }));
                const a = document.createElement("a");
                a.href = url;
                a.download = `${id}-profile.json`;
                a.click();
                URL.revokeObjectURL(url);
              }}
            >
              Download profile
            </Button>
          </div>
        </div>
      </Card>
      <Card title="Import a profile">
        <div className="stack">
          <input
            type="file"
            accept="application/json,.json"
            className="input"
            aria-label="Profile file"
            disabled={!can("admin")}
            onChange={async (e) => {
              setErr(null);
              setPreview(null);
              const f = e.target.files?.[0];
              if (!f) return;
              try {
                const p = JSON.parse(await f.text());
                setProfile(p);
                const r = await run(() => post(`/instances/${id}/profile/preview`, p));
                if (r) setPreview(r);
              } catch (x: any) {
                setErr(`Not valid JSON: ${x.message}`);
              }
            }}
          />
          {err ? <Notice kind="bad">{err}</Notice> : null}
          {preview ? (
            <div className="stack">
              {preview.errors.map((x: string) => (
                <Notice kind="bad" key={x}>
                  {x}
                </Notice>
              ))}
              <h3>Instance settings</h3>
              {preview.instance_changes.length ? (
                <div className="diff">
                  {preview.instance_changes.map((c: any) => (
                    <div key={c.key}>
                      <span className="del">- {c.key}: {JSON.stringify(c.from)}</span>
                      <br />
                      <span className="add">+ {c.key}: {JSON.stringify(c.to)}</span>
                    </div>
                  ))}
                </div>
              ) : (
                <div className="muted small">No changes.</div>
              )}
              <h3>server.properties</h3>
              <Diff lines={preview.properties_diff} />
              {preview.mcrs_toml_diff ? (
                <>
                  <h3>mcrs.toml</h3>
                  <Diff lines={preview.mcrs_toml_diff} />
                </>
              ) : null}
              <div className="row end">
                <Button variant="primary" busy={busy} disabled={preview.errors.length > 0} onClick={async () => (await run(() => post(`/instances/${id}/profile/apply`, profile), "Profile applied")) && (setPreview(null), reload())}>
                  Apply profile
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      </Card>
    </div>
  );
}
