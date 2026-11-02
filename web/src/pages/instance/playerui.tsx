// Shared pieces of the Players and Skins pages: head avatars, item grids, the action dialog
// (single + bulk) and the player detail drawer. See docs/panel-players.md.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { enc, fmtDuration, fmtNum, get, post } from "../../api";
import { Badge, Button, Field, Modal, Notice, Seg, useToast } from "../../components/ui";

// ---------------------------------------------------------------------------------------------
// Registry metadata (items/effects from mc-data, cached for the session)

export type ItemMeta = { id: string; name: string; max_stack: number };
let itemsCache: Promise<ItemMeta[]> | null = null;
let effectsCache: Promise<{ id: string; name: string }[]> | null = null;
export function useItems(): ItemMeta[] {
  const [v, setV] = useState<ItemMeta[]>([]);
  useEffect(() => {
    itemsCache ??= get("/meta/items").then((r) => r.items as ItemMeta[]);
    itemsCache.then(setV).catch(() => (itemsCache = null));
  }, []);
  return v;
}
export function useEffects() {
  const [v, setV] = useState<{ id: string; name: string }[]>([]);
  useEffect(() => {
    effectsCache ??= get("/meta/effects").then((r) => r.effects);
    effectsCache.then(setV).catch(() => (effectsCache = null));
  }, []);
  return v;
}

/** "minecraft:diamond_sword" → "Diamond Sword" (same rule as the backend). */
export function humanize(id?: string | null): string {
  if (!id) return "—";
  const path = id.includes(":") ? id.split(":")[1] : id;
  return path
    .split("_")
    .filter(Boolean)
    .map((w) => w[0].toUpperCase() + w.slice(1))
    .join(" ");
}

export const DIMENSIONS = ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"];
export const GAME_MODES = ["survival", "creative", "adventure", "spectator"] as const;

// ---------------------------------------------------------------------------------------------
// Heads

/** 8×8 head rendered by the panel from the skin texture (never loaded from the texture host by the browser). */
export function Head({ inst, url, name, size = 28 }: { inst: string; url?: string | null; name?: string | null; size?: number }) {
  const [failed, setFailed] = useState(false);
  useEffect(() => setFailed(false), [url]);
  if (url && !failed) {
    return <img className="head" width={size} height={size} src={`/api/v1/instances/${inst}/skins/face?url=${enc(url)}`} alt="" onError={() => setFailed(true)} loading="lazy" />;
  }
  const letter = (name ?? "?").slice(0, 1).toUpperCase();
  return (
    <span className="head head-letter" style={{ width: size, height: size, fontSize: size * 0.5 }} aria-hidden title={url ? "skin preview unavailable" : "no skin information"}>
      {letter}
    </span>
  );
}

// ---------------------------------------------------------------------------------------------
// Item grids

type Item = { slot: number; id: string; count: number; components?: string[]; custom_name?: string; damage?: number; enchantments?: { id: string; level: number }[] };

function abbrev(id: string): string {
  const words = humanize(id).split(" ");
  return words.length === 1 ? words[0].slice(0, 3) : words.slice(0, 3).map((w) => w[0]).join("");
}

function Slot({ item, label }: { item?: Item; label?: string }) {
  if (!item) return <div className="slot slot-empty" title={label} aria-label={label ? `${label}: empty` : "empty"} />;
  const ench = item.enchantments?.length ? item.enchantments.map((e) => `${humanize(e.id)} ${e.level}`).join(", ") : null;
  const tip = [item.custom_name ? `“${item.custom_name}”` : null, `${humanize(item.id)} × ${item.count}`, item.id, item.damage ? `damage ${item.damage}` : null, ench ? `enchantments: ${ench}` : null, item.components?.length ? `components: ${item.components.join(", ")}` : null, label ? `slot: ${label}` : null]
    .filter(Boolean)
    .join("\n");
  return (
    <div className={`slot ${ench || item.components?.includes("minecraft:enchantments") ? "ench" : ""}`} title={tip} aria-label={`${humanize(item.id)} × ${item.count}`}>
      <span className="slot-name">{abbrev(item.id)}</span>
      {item.count > 1 ? <span className="slot-count">{item.count}</span> : null}
      {item.damage ? <span className="slot-dmg" /> : null}
    </div>
  );
}

/** Inventory in vanilla `Inventory` numbering: 0-8 hotbar, 9-35 main, 36-39 armor (feet→head), 40 offhand. */
export function InventoryGrid({ items }: { items?: Item[] | null }) {
  if (!items) return <div className="muted small">unavailable</div>;
  const at = (s: number) => items.find((i) => i.slot === s);
  const range = (a: number, b: number) => Array.from({ length: b - a }, (_, i) => a + i);
  return (
    <div className="inv">
      <div className="inv-side">
        <div className="label">Armor</div>
        {[39, 38, 37, 36].map((s, i) => (
          <Slot key={s} item={at(s)} label={["head", "chest", "legs", "feet"][i]} />
        ))}
        <div className="label" style={{ marginTop: 6 }}>Offhand</div>
        <Slot item={at(40)} label="offhand" />
      </div>
      <div>
        <div className="label">Inventory</div>
        <div className="inv-grid">{range(9, 36).map((s) => <Slot key={s} item={at(s)} />)}</div>
        <div className="label" style={{ marginTop: 6 }}>Hotbar</div>
        <div className="inv-grid">{range(0, 9).map((s) => <Slot key={s} item={at(s)} label={`hotbar ${s + 1}`} />)}</div>
      </div>
    </div>
  );
}

export function EnderGrid({ items }: { items?: Item[] | null }) {
  if (!items) return <div className="muted small">unavailable on this server</div>;
  return <div className="inv-grid">{Array.from({ length: 27 }, (_, s) => <Slot key={s} item={items.find((i) => i.slot === s)} />)}</div>;
}

export function HealthBar({ health, max }: { health?: number | null; max?: number | null }) {
  if (health == null) return <span className="muted">—</span>;
  const m = max ?? 20;
  const f = Math.max(0, Math.min(1, health / m));
  return (
    <span className="hbar" title={`${fmtNum(health, 1)} / ${fmtNum(m, 1)}`}>
      <i style={{ width: `${f * 100}%` }} className={f < 0.3 ? "low" : ""} />
      <span>{fmtNum(health, 1)}</span>
    </span>
  );
}

// ---------------------------------------------------------------------------------------------
// Actions

export type ActionId =
  | "teleport" | "heal" | "feed" | "gamemode" | "give" | "clear" | "effect_give" | "effect_clear" | "xp" | "spawnpoint" | "kill" | "message"
  | "kick" | "ban" | "ip_ban" | "pardon" | "op" | "deop" | "allowlist_add" | "allowlist_remove";

export const ACTIONS: { id: ActionId; label: string; group: string; danger?: boolean; instant?: boolean }[] = [
  { id: "teleport", label: "Teleport…", group: "Position" },
  { id: "spawnpoint", label: "Set spawn point…", group: "Position" },
  { id: "heal", label: "Heal", group: "Health", instant: true },
  { id: "feed", label: "Feed", group: "Health", instant: true },
  { id: "effect_give", label: "Give effect…", group: "Health" },
  { id: "effect_clear", label: "Clear effects", group: "Health", instant: true },
  { id: "kill", label: "Kill…", group: "Health", danger: true },
  { id: "gamemode", label: "Game mode…", group: "Player" },
  { id: "xp", label: "Experience…", group: "Player" },
  { id: "give", label: "Give item…", group: "Inventory" },
  { id: "clear", label: "Clear inventory…", group: "Inventory", danger: true },
  { id: "message", label: "Private message…", group: "Moderation" },
  { id: "kick", label: "Kick…", group: "Moderation", danger: true },
  { id: "ban", label: "Ban…", group: "Moderation", danger: true },
  { id: "ip_ban", label: "IP ban…", group: "Moderation", danger: true },
  { id: "pardon", label: "Pardon (unban)", group: "Moderation" },
  { id: "op", label: "Make operator…", group: "Access" },
  { id: "deop", label: "Remove operator…", group: "Access", danger: true },
  { id: "allowlist_add", label: "Add to allowlist", group: "Access", instant: true },
  { id: "allowlist_remove", label: "Remove from allowlist", group: "Access" },
];

type Result = { player: string; ok: boolean; status: string; message: string };

function statusBadge(r: Result) {
  if (r.ok && r.status === "confirmed") return <Badge kind="ok">done</Badge>;
  if (r.ok) return <Badge kind="warn" title="the server printed no confirmation">sent</Badge>;
  if (r.status === "unsupported") return <Badge kind="info">unsupported</Badge>;
  return <Badge kind="bad">failed</Badge>;
}

/** Run an action for players; returns the per-player results. */
export async function runAction(inst: string, action: ActionId, players: string[], params: Record<string, unknown> = {}, confirm = false) {
  return post(`/instances/${inst}/players/action`, { action, players, params, confirm }) as Promise<{ ok: number; failed: number; results: Result[] }>;
}

function num(s: string): number | undefined {
  if (s.trim() === "") return undefined;
  const n = Number(s);
  return Number.isFinite(n) ? n : NaN;
}

/** Dialog for one action on one or more players. */
export function ActionDialog({
  inst,
  action,
  players,
  online,
  kind,
  current,
  onClose,
  onDone,
}: {
  inst: string;
  action: ActionId;
  players: string[];
  online: string[];
  kind: "rust" | "java";
  current?: any;
  onClose: () => void;
  onDone: () => void;
}) {
  const meta = ACTIONS.find((a) => a.id === action)!;
  const items = useItems();
  const effects = useEffects();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<Result[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [f, setF] = useState<Record<string, any>>(() => ({
    mode: action === "gamemode" ? current?.game_mode ?? "survival" : action === "xp" ? "add" : "coords",
    x: current?.pos ? String(current.pos.x) : "",
    y: current?.pos ? String(current.pos.y) : "",
    z: current?.pos ? String(current.pos.z) : "",
    dimension: current?.dimension ?? "minecraft:overworld",
    yaw: "",
    pitch: "",
    target: online.find((o) => !players.includes(o)) ?? "",
    item: "",
    count: "1",
    max_count: "",
    effect: "minecraft:speed",
    seconds: "30",
    infinite: false,
    amplifier: "0",
    particles: true,
    amount: "1",
    unit: "levels",
    text: "",
    message: "Kicked by an operator",
    reason: "",
    expires: "",
    level: "4",
  }));
  const set = (k: string, v: any) => setF((x) => ({ ...x, [k]: v }));
  const itemMeta = items.find((i) => i.id === f.item || i.id === `minecraft:${f.item}`);
  const who = players.length === 1 ? players[0] : `${players.length} players`;

  const params = (): Record<string, unknown> | string => {
    const coords = () => {
      const x = num(f.x), y = num(f.y), z = num(f.z);
      if (x === undefined || y === undefined || z === undefined || [x, y, z].some((v) => Number.isNaN(v))) return "x, y and z must be numbers";
      return { x, y, z };
    };
    switch (action) {
      case "teleport": {
        if (f.mode === "player") return f.target ? { mode: "player", target: f.target } : "choose a target player";
        if (f.mode === "spawn") return { mode: "spawn" };
        const c = coords();
        if (typeof c === "string") return c;
        const p: Record<string, unknown> = { ...c, dimension: f.dimension };
        if (f.yaw !== "" || f.pitch !== "") {
          const yaw = num(f.yaw), pitch = num(f.pitch);
          if (yaw === undefined || pitch === undefined || Number.isNaN(yaw) || Number.isNaN(pitch)) return "give both yaw and pitch";
          Object.assign(p, { yaw, pitch });
        }
        return p;
      }
      case "spawnpoint": {
        const c = coords();
        if (typeof c === "string") return c;
        if (![c.x, c.y, c.z].every(Number.isInteger)) return "spawn coordinates must be whole numbers";
        return { ...c, dimension: f.dimension };
      }
      case "gamemode":
        return { mode: f.mode };
      case "give":
        if (!itemMeta) return "choose an item from the list";
        return { item: itemMeta.id, count: Number(f.count) };
      case "clear":
        return { item: f.item ? itemMeta?.id ?? f.item : undefined, max_count: f.max_count === "" ? undefined : Number(f.max_count) };
      case "effect_give":
        return f.infinite ? { effect: f.effect, infinite: true, amplifier: Number(f.amplifier), particles: f.particles } : { effect: f.effect, seconds: Number(f.seconds), amplifier: Number(f.amplifier), particles: f.particles };
      case "xp":
        return { mode: f.mode === "set" ? "set" : "add", amount: Number(f.amount), unit: f.unit };
      case "message":
        return f.text.trim() ? { text: f.text } : "enter a message";
      case "kick":
        return { message: f.message };
      case "ban":
        return { reason: f.reason || undefined, expires: f.expires ? new Date(f.expires).toISOString() : undefined };
      case "ip_ban":
        return { reason: f.reason || undefined };
      case "op":
        return { level: Number(f.level) };
      default:
        return {};
    }
  };

  const submit = async () => {
    const p = params();
    if (typeof p === "string") {
      setErr(p);
      return;
    }
    setErr(null);
    setBusy(true);
    try {
      const r = await runAction(inst, action, players, p, !!meta.danger);
      const failed = r.results.filter((x) => !x.ok);
      if (failed.length === 0 && r.results.every((x) => x.status === "confirmed")) {
        toast("ok", `${meta.label.replace("…", "")}: ${who}${r.results.length === 1 && r.results[0].message !== "done" ? ` — ${r.results[0].message}` : ""}`);
        onDone();
        onClose();
      } else {
        setResults(r.results);
        onDone();
      }
    } catch (e: any) {
      setErr(e?.message ?? String(e));
    } finally {
      setBusy(false);
    }
  };

  const coordInputs = (
    <div className="grid cols-3">
      {(["x", "y", "z"] as const).map((k) => (
        <Field key={k} label={k.toUpperCase()}>
          <input className="input mono" inputMode="decimal" value={f[k]} onChange={(e) => set(k, e.target.value)} aria-label={k} />
        </Field>
      ))}
    </div>
  );
  const dimSelect = (
    <Field label="Dimension" hint={kind === "rust" ? "mcrs may refuse other dimensions (shown as unsupported)" : undefined}>
      <select className="input" value={f.dimension} onChange={(e) => set("dimension", e.target.value)}>
        {[...new Set([...DIMENSIONS, f.dimension])].map((d) => (
          <option key={d} value={d}>
            {d}
          </option>
        ))}
      </select>
    </Field>
  );

  let body: ReactNode = null;
  switch (action) {
    case "teleport":
      body = (
        <div className="stack">
          <Seg value={f.mode} onChange={(v) => set("mode", v)} label="Destination" options={[{ value: "coords", label: "Coordinates" }, { value: "player", label: "To player" }, { value: "spawn", label: "World spawn" }]} />
          {f.mode === "coords" ? (
            <>
              {coordInputs}
              {dimSelect}
              <div className="grid cols-2">
                <Field label="Yaw (optional)">
                  <input className="input mono" inputMode="decimal" value={f.yaw} onChange={(e) => set("yaw", e.target.value)} />
                </Field>
                <Field label="Pitch (optional, −90…90)">
                  <input className="input mono" inputMode="decimal" value={f.pitch} onChange={(e) => set("pitch", e.target.value)} />
                </Field>
              </div>
            </>
          ) : f.mode === "player" ? (
            <Field label="Target player">
              <select className="input" value={f.target} onChange={(e) => set("target", e.target.value)}>
                <option value="">Choose…</option>
                {online.filter((o) => !(players.length === 1 && players[0] === o)).map((o) => (
                  <option key={o}>{o}</option>
                ))}
              </select>
            </Field>
          ) : (
            <div className="muted small">{kind === "java" ? "The spawn is read from level.dat (as last saved by the server)." : "Uses the server's current world spawn."}</div>
          )}
        </div>
      );
      break;
    case "spawnpoint":
      body = (
        <div className="stack">
          {coordInputs}
          {dimSelect}
          {current?.pos ? (
            <Button size="sm" variant="ghost" onClick={() => setF((x) => ({ ...x, x: String(Math.floor(current.pos.x)), y: String(Math.floor(current.pos.y)), z: String(Math.floor(current.pos.z)), dimension: current.dimension ?? x.dimension }))}>
              Use current position
            </Button>
          ) : null}
        </div>
      );
      break;
    case "gamemode":
      body = <Seg value={f.mode} onChange={(v) => set("mode", v)} label="Game mode" options={GAME_MODES.map((g) => ({ value: g, label: g[0].toUpperCase() + g.slice(1) }))} />;
      break;
    case "give":
    case "clear":
      body = (
        <div className="stack">
          <ItemPicker items={items} value={f.item} onChange={(v) => set("item", v)} optional={action === "clear"} />
          {action === "give" ? (
            <Field label="Count" hint={itemMeta ? `1 – ${itemMeta.max_stack * 100} (stacks of ${itemMeta.max_stack})` : undefined}>
              <input className="input mono" type="number" min={1} max={itemMeta ? itemMeta.max_stack * 100 : undefined} value={f.count} onChange={(e) => set("count", e.target.value)} />
            </Field>
          ) : (
            <Field label="Maximum count (optional)" hint="Empty = remove all matching items. 0 = only count them.">
              <input className="input mono" type="number" min={0} value={f.max_count} onChange={(e) => set("max_count", e.target.value)} />
            </Field>
          )}
        </div>
      );
      break;
    case "effect_give":
      body = (
        <div className="stack">
          <Field label="Effect">
            <select className="input" value={f.effect} onChange={(e) => set("effect", e.target.value)}>
              {effects.map((e) => (
                <option key={e.id} value={e.id}>
                  {e.name}
                </option>
              ))}
            </select>
          </Field>
          <div className="grid cols-2">
            <Field label="Seconds (1 – 1 000 000)">
              <input className="input mono" type="number" min={1} max={1000000} value={f.seconds} disabled={f.infinite} onChange={(e) => set("seconds", e.target.value)} />
            </Field>
            <Field label="Amplifier (0 – 255)" hint="0 = level I">
              <input className="input mono" type="number" min={0} max={255} value={f.amplifier} onChange={(e) => set("amplifier", e.target.value)} />
            </Field>
          </div>
          <label className="check">
            <input type="checkbox" checked={f.infinite} onChange={(e) => set("infinite", e.target.checked)} /> Infinite duration
          </label>
          <label className="check">
            <input type="checkbox" checked={f.particles} onChange={(e) => set("particles", e.target.checked)} /> Show particles
          </label>
        </div>
      );
      break;
    case "xp":
      body = (
        <div className="stack">
          <div className="row">
            <Seg value={f.mode === "set" ? "set" : "add"} onChange={(v) => set("mode", v)} label="Mode" options={[{ value: "add", label: "Add" }, { value: "set", label: "Set" }]} />
            <Seg value={f.unit} onChange={(v) => set("unit", v)} label="Unit" options={[{ value: "levels", label: "Levels" }, { value: "points", label: "Points" }]} />
          </div>
          <Field label="Amount" hint={f.mode === "set" ? "0 or more" : "negative removes"}>
            <input className="input mono" type="number" value={f.amount} onChange={(e) => set("amount", e.target.value)} />
          </Field>
        </div>
      );
      break;
    case "message":
      body = (
        <Field label="Message" hint={kind === "java" ? "Sent with /tell (shown as from “Server”). Target selectors like @a are not allowed." : "Shown to the player as a whisper from “Server”."}>
          <input className="input" maxLength={256} value={f.text} onChange={(e) => set("text", e.target.value)} autoFocus />
        </Field>
      );
      break;
    case "kick":
      body = (
        <Field label="Message shown to the player">
          <input className="input" maxLength={256} value={f.message} onChange={(e) => set("message", e.target.value)} />
        </Field>
      );
      break;
    case "ban":
    case "ip_ban":
      body = (
        <div className="stack">
          <Field label="Reason (optional)">
            <input className="input" maxLength={256} value={f.reason} onChange={(e) => set("reason", e.target.value)} />
          </Field>
          {action === "ban" ? (
            <Field label="Expires (optional)" hint="Empty = permanent">
              <input className="input" type="datetime-local" value={f.expires} onChange={(e) => set("expires", e.target.value)} />
            </Field>
          ) : (
            <div className="muted small">Bans the player's current IP address (the player must be online). Remove IP bans under Access lists.</div>
          )}
        </div>
      );
      break;
    case "op":
      body = (
        <Field label="Permission level">
          <select className="input" value={f.level} onChange={(e) => set("level", e.target.value)}>
            {[1, 2, 3, 4].map((l) => (
              <option key={l} value={l}>
                Level {l}
              </option>
            ))}
          </select>
        </Field>
      );
      break;
    case "kill":
      body = <div>The player dies; items and experience are dropped unless the keep_inventory rule is on.</div>;
      break;
    case "deop":
      body = <div>Removes operator rights.</div>;
      break;
    case "allowlist_remove":
      body = <div>Removes the player from the allowlist. With white-list=true they cannot join again.</div>;
      break;
    case "pardon":
      body = <div>Removes the player's name ban.</div>;
      break;
    default:
      body = <div>Run this action now?</div>;
  }

  return (
    <Modal
      title={`${meta.label.replace("…", "")} — ${who}`}
      onClose={onClose}
      footer={
        results ? (
          <Button onClick={onClose}>Close</Button>
        ) : (
          <>
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button variant={meta.danger ? "danger" : "primary"} busy={busy} onClick={submit}>
              {meta.label.replace("…", "")}
            </Button>
          </>
        )
      }
    >
      {results ? (
        <div className="stack">
          <div className="muted small">Results per player:</div>
          <table className="table">
            <tbody>
              {results.map((r) => (
                <tr key={r.player}>
                  <td>{r.player}</td>
                  <td>{statusBadge(r)}</td>
                  <td className="small">{r.message}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="stack">
          {players.length > 1 ? <div className="muted small">Applies to: {players.join(", ")}</div> : null}
          {body}
          {err ? <Notice kind="bad">{err}</Notice> : null}
        </div>
      )}
    </Modal>
  );
}

/** Searchable item picker (native datalist over the mc-data item registry). */
export function ItemPicker({ items, value, onChange, optional }: { items: ItemMeta[]; value: string; onChange: (v: string) => void; optional?: boolean }) {
  const id = useRef(`items-${Math.random().toString(36).slice(2)}`).current;
  const match = items.find((i) => i.id === value || i.id === `minecraft:${value}`);
  return (
    <Field label={optional ? "Item (optional)" : "Item"} hint={match ? `${match.name} · ${match.id}` : value ? "not an item — pick one from the list" : `${items.length} items; type to search by name or id`} error={value && !match && items.length ? "unknown item" : null}>
      <input className="input mono" list={id} value={value} onChange={(e) => onChange(e.target.value.trim())} placeholder="Search, e.g. diamond" spellCheck={false} autoComplete="off" />
      <datalist id={id}>
        {items.map((i) => (
          <option key={i.id} value={i.id}>
            {i.name}
          </option>
        ))}
      </datalist>
    </Field>
  );
}

// ---------------------------------------------------------------------------------------------
// Detail drawer

export function Drawer({ title, onClose, children, actions }: { title: ReactNode; onClose: () => void; children: ReactNode; actions?: ReactNode }) {
  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);
  return (
    <div className="drawer-scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <aside className="drawer" role="dialog" aria-modal="true">
        <div className="drawer-head">
          <div className="grow">{title}</div>
          <Button size="sm" variant="ghost" onClick={onClose} aria-label="Close">
            ✕
          </Button>
        </div>
        {actions ? <div className="drawer-actions">{actions}</div> : null}
        <div className="drawer-body">{children}</div>
      </aside>
    </div>
  );
}

function KV({ k, v }: { k: string; v: ReactNode }) {
  return (
    <div className="kv">
      <span>{k}</span>
      <strong>{v ?? "—"}</strong>
    </div>
  );
}

const pos = (p: any) => (p ? `${fmtNum(p.x, 2)}, ${fmtNum(p.y, 2)}, ${fmtNum(p.z, 2)}` : "—");
const bpos = (p: any) => (p && p.x != null ? `${p.x}, ${p.y}, ${p.z}${p.dimension ? ` · ${p.dimension.replace("minecraft:", "")}` : ""}` : "none");

export function PlayerDetails({ inst, p, readOnly }: { inst: string; p: any; readOnly?: boolean }) {
  const [tab, setTab] = useState<"overview" | "inventory" | "ender">("overview");
  const unsupported: string[] = p.unsupported ?? [];
  const effects: any[] = p.effects ?? [];
  return (
    <div className="stack">
      {p.error ? <Notice kind="warn">Live data unavailable: {p.error}</Notice> : null}
      {readOnly ? <Notice kind="info">Read-only: last saved player data from players/data/{p.uuid}.dat.</Notice> : null}
      <Seg value={tab} onChange={setTab} label="Section" options={[{ value: "overview", label: "Overview" }, { value: "inventory", label: "Inventory" }, { value: "ender", label: "Ender chest" }]} />
      {tab === "overview" ? (
        <>
          <div className="kv-grid">
            <KV k="Game mode" v={p.game_mode} />
            <KV k="Dimension" v={p.dimension?.replace("minecraft:", "")} />
            <KV k="Position" v={pos(p.pos)} />
            <KV k="Rotation" v={p.rot ? `${fmtNum(p.rot.yaw, 1)}°, ${fmtNum(p.rot.pitch, 1)}°` : null} />
            <KV k="Health" v={<HealthBar health={p.health} max={p.max_health} />} />
            <KV k="Max health" v={fmtNum(p.max_health, 1)} />
            <KV k="Absorption" v={fmtNum(p.absorption, 1)} />
            <KV k="Food / saturation" v={p.food != null ? `${p.food} / ${fmtNum(p.saturation, 1)}` : null} />
            <KV k="XP level" v={p.xp_level != null ? `${p.xp_level} (+${fmtNum((p.xp_progress ?? 0) * 100, 0)}%)` : null} />
            <KV k="Air" v={p.air} />
            {!readOnly ? <KV k="Op level" v={p.op_level} /> : null}
            {!readOnly ? <KV k="Ping" v={unsupported.includes("ping_ms") ? <span className="muted">not available</span> : p.ping_ms != null ? `${p.ping_ms} ms` : null} /> : null}
            {!readOnly ? <KV k="Session" v={fmtDuration(p.session_seconds)} /> : null}
            <KV k="Spawn point" v={p.spawn === undefined ? null : bpos(p.spawn)} />
            <KV k="Last death" v={p.last_death === undefined ? null : bpos(p.last_death)} />
            <KV k="UUID" v={<span className="mono small">{p.uuid}</span>} />
          </div>
          <div>
            <div className="label">Effects</div>
            {effects.length ? (
              <div className="row" style={{ flexWrap: "wrap" }}>
                {effects.map((e) => (
                  <Badge key={e.effect} kind="info" title={e.effect}>
                    {humanize(e.effect)} {e.amplifier ? ["", "II", "III", "IV", "V"][e.amplifier] ?? e.amplifier + 1 : ""} · {e.duration < 0 ? "∞" : fmtDuration(e.duration / 20)}
                  </Badge>
                ))}
              </div>
            ) : (
              <div className="muted small">{p.effects == null ? "unavailable" : "none"}</div>
            )}
          </div>
          {!readOnly ? (
            <div className="row">
              <Head inst={inst} url={p.skin?.url} name={p.name} size={48} />
              <div className="small muted">{p.skin ? `skin: ${p.skin.model ?? "classic"} model` : unsupported.includes("skin") ? "Skins are not available from the official server." : "No skin (default Steve/Alex)."}</div>
            </div>
          ) : null}
        </>
      ) : tab === "inventory" ? (
        <InventoryGrid items={p.inventory} />
      ) : (
        <EnderGrid items={p.ender_chest} />
      )}
    </div>
  );
}

/** Group action buttons by category for a drawer / bulk bar. */
export function ActionButtons({ onPick, disabled, compact }: { onPick: (a: ActionId) => void; disabled?: boolean; compact?: boolean }) {
  const groups = useMemo(() => [...new Set(ACTIONS.map((a) => a.group))], []);
  return (
    <div className={compact ? "row wrap" : "stack"}>
      {groups.map((g) => (
        <div key={g} className="row wrap">
          {!compact ? <span className="label" style={{ width: 86 }}>{g}</span> : null}
          {ACTIONS.filter((a) => a.group === g).map((a) => (
            <Button key={a.id} size="sm" variant={a.danger ? "danger" : undefined} disabled={disabled} onClick={() => onPick(a.id)}>
              {a.label}
            </Button>
          ))}
        </div>
      ))}
    </div>
  );
}
