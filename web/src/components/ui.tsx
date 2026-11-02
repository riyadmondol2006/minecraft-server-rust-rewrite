import { cloneElement, createContext, isValidElement, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode } from "react";

// ---------------------------------------------------------------------------------------------
// Router (history API; the backend serves index.html for unknown paths)

const routeListeners = new Set<() => void>();
export function navigate(to: string, replace = false) {
  if (to === location.pathname + location.search) return;
  if (replace) history.replaceState(null, "", to);
  else history.pushState(null, "", to);
  routeListeners.forEach((l) => l());
  window.scrollTo(0, 0);
}
window.addEventListener("popstate", () => routeListeners.forEach((l) => l()));

export function useRoute(): { path: string; query: URLSearchParams } {
  const [, force] = useState(0);
  useEffect(() => {
    const l = () => force((x) => x + 1);
    routeListeners.add(l);
    return () => {
      routeListeners.delete(l);
    };
  }, []);
  return { path: location.pathname, query: new URLSearchParams(location.search) };
}

export function Link({ to, children, className, title }: { to: string; children: ReactNode; className?: string; title?: string }) {
  return (
    <a
      href={to}
      className={className}
      title={title}
      onClick={(e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
        e.preventDefault();
        navigate(to);
      }}
    >
      {children}
    </a>
  );
}

// ---------------------------------------------------------------------------------------------
// Toasts

type Toast = { id: number; kind: "ok" | "bad" | "warn" | "info"; text: string };
const ToastCtx = createContext<(kind: Toast["kind"], text: string) => void>(() => {});
export const useToast = () => useContext(ToastCtx);

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const push = useCallback((kind: Toast["kind"], text: string) => {
    const id = Math.random();
    setToasts((t) => [...t.slice(-4), { id, kind, text }]);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), kind === "bad" ? 9000 : 4500);
  }, []);
  return (
    <ToastCtx.Provider value={push}>
      {children}
      <div className="toasts" role="status" aria-live="polite">
        {toasts.map((t) => (
          <div key={t.id} className={`toast ${t.kind}`}>
            {t.text}
          </div>
        ))}
      </div>
    </ToastCtx.Provider>
  );
}

/** Run an async action with busy state and error toasts. */
export function useAction() {
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const run = useCallback(
    async <T,>(fn: () => Promise<T>, okText?: string): Promise<T | undefined> => {
      setBusy(true);
      try {
        const r = await fn();
        if (okText) toast("ok", okText);
        return r;
      } catch (e: any) {
        toast("bad", e?.message ?? String(e));
        return undefined;
      } finally {
        setBusy(false);
      }
    },
    [toast],
  );
  return { busy, run };
}

// ---------------------------------------------------------------------------------------------
// Primitives

export function Button(p: React.ButtonHTMLAttributes<HTMLButtonElement> & { variant?: string; size?: "sm"; busy?: boolean }) {
  const { variant, size, busy, className, children, disabled, ...rest } = p;
  return (
    <button className={["btn", variant, size, className].filter(Boolean).join(" ")} disabled={disabled || busy} aria-busy={busy} {...rest}>
      {busy ? <span className="dot pulse" /> : null}
      {children}
    </button>
  );
}

export function Card({ title, actions, children, pad = true, className }: { title?: ReactNode; actions?: ReactNode; children: ReactNode; pad?: boolean; className?: string }) {
  return (
    <section className={`card ${className ?? ""}`}>
      {title || actions ? (
        <div className="card-head">
          {typeof title === "string" ? <h2>{title}</h2> : title}
          <div className="spacer" />
          {actions}
        </div>
      ) : null}
      {pad ? <div className="card-body">{children}</div> : children}
    </section>
  );
}

export function Field({ label, hint, error, children, htmlFor }: { label: ReactNode; hint?: ReactNode; error?: string | null; children: ReactNode; htmlFor?: string }) {
  // Associate the label with a native control child (accessible name + click-to-focus) unless the caller did.
  const auto = useId();
  let control = children;
  let target = htmlFor;
  if (!target && isValidElement<{ id?: string }>(children) && typeof children.type === "string" && ["input", "select", "textarea"].includes(children.type)) {
    target = children.props.id ?? auto;
    if (!children.props.id) control = cloneElement(children, { id: target });
  }
  return (
    <div className="field">
      <label htmlFor={target}>{label}</label>
      {control}
      {error ? <div className="err">{error}</div> : hint ? <div className="hint">{hint}</div> : null}
    </div>
  );
}

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label?: string; disabled?: boolean }) {
  return (
    <span className="switch">
      <input type="checkbox" role="switch" aria-label={label} checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span />
    </span>
  );
}

export function Seg<T extends string>({ value, options, onChange, label }: { value: T; options: { value: T; label: string }[]; onChange: (v: T) => void; label?: string }) {
  return (
    <div className="seg" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.value} className={o.value === value ? "on" : ""} aria-pressed={o.value === value} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function Badge({ kind, children, title }: { kind?: string; children: ReactNode; title?: string }) {
  return (
    <span className={`badge ${kind ?? ""}`} title={title}>
      {children}
    </span>
  );
}

export function Notice({ kind = "info", children }: { kind?: "info" | "warn" | "bad" | "ok"; children: ReactNode }) {
  const ico = { info: "i", warn: "!", bad: "×", ok: "✓" }[kind];
  return (
    <div className={`notice ${kind}`} role={kind === "bad" ? "alert" : undefined}>
      <span className="ico" aria-hidden>
        {ico}
      </span>
      <div>{children}</div>
    </div>
  );
}

/** Honest label for features an instance type does not support. */
export function Unsupported({ title, reason }: { title: string; reason?: string | null }) {
  return (
    <div className="unsupported">
      <strong>{title}</strong>
      {reason ?? "Not available for this instance."}
    </div>
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <strong>{title}</strong>
      {children}
    </div>
  );
}

export function Tabs<T extends string>({ value, tabs, onChange }: { value: T; tabs: { id: T; label: string; hidden?: boolean }[]; onChange: (t: T) => void }) {
  return (
    <div className="tabs" role="tablist">
      {tabs
        .filter((t) => !t.hidden)
        .map((t) => (
          <button key={t.id} role="tab" aria-selected={t.id === value} className={`tab ${t.id === value ? "on" : ""}`} onClick={() => onChange(t.id)}>
            {t.label}
          </button>
        ))}
    </div>
  );
}

export function Modal({ title, children, onClose, footer, wide }: { title: ReactNode; children: ReactNode; onClose: () => void; footer?: ReactNode; wide?: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const prev = document.activeElement as HTMLElement | null;
    const first = ref.current?.querySelector<HTMLElement>("input, select, textarea, button");
    first?.focus();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      prev?.focus?.();
    };
  }, [onClose]);
  return (
    <div className="modal-scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`modal ${wide ? "wide" : ""}`} role="dialog" aria-modal="true" ref={ref}>
        <div className="modal-head">
          <h2>{title}</h2>
        </div>
        <div className="modal-body">{children}</div>
        {footer ? <div className="modal-foot">{footer}</div> : null}
      </div>
    </div>
  );
}

/** Confirmation dialog; `typeToConfirm` requires typing a word for destructive actions. */
export function Confirm({
  title,
  body,
  confirmLabel = "Confirm",
  danger,
  typeToConfirm,
  onConfirm,
  onClose,
  children,
}: {
  title: string;
  body?: ReactNode;
  confirmLabel?: string;
  danger?: boolean;
  typeToConfirm?: string;
  onConfirm: () => Promise<unknown> | void;
  onClose: () => void;
  children?: ReactNode;
}) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const ok = !typeToConfirm || typed === typeToConfirm;
  return (
    <Modal
      title={title}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant={danger ? "danger" : "primary"}
            disabled={!ok}
            busy={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await onConfirm();
                onClose();
              } finally {
                setBusy(false);
              }
            }}
          >
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div className="stack">
        {body ? <div>{body}</div> : null}
        {children}
        {typeToConfirm ? (
          <Field label={<>Type <code>{typeToConfirm}</code> to confirm</>}>
            <input className="input mono" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} />
          </Field>
        ) : null}
      </div>
    </Modal>
  );
}

export function Stat({ label, value, unit, foot, tone, children, title }: { label: ReactNode; value: ReactNode; unit?: string; foot?: ReactNode; tone?: "good" | "warn" | "bad"; children?: ReactNode; title?: string }) {
  return (
    <div className={`card stat ${tone ?? ""}`} title={title}>
      <div className="stat-label">{label}</div>
      <div className="stat-value">
        {value}
        {unit ? <span className="unit">{unit}</span> : null}
      </div>
      {children}
      {foot ? <div className="stat-foot">{foot}</div> : null}
    </div>
  );
}

export function Meter({ value, tone }: { value: number; tone?: string }) {
  const pct = Math.max(0, Math.min(100, value * 100));
  return (
    <div className={`meter ${tone ?? ""}`} role="meter" aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100}>
      <i style={{ width: `${pct}%` }} />
    </div>
  );
}

export function StatusPill({ status }: { status: string }) {
  const map: Record<string, [string, string]> = {
    running: ["ok", "Running"],
    starting: ["warn", "Starting"],
    stopping: ["warn", "Stopping"],
    stopped: ["", "Stopped"],
    crashed: ["bad", "Crashed"],
    backoff: ["bad", "Restarting"],
  };
  const [tone, label] = map[status] ?? ["", status];
  return (
    <Badge kind={tone}>
      <span className={`dot ${tone} ${status === "starting" || status === "stopping" || status === "backoff" ? "pulse" : ""}`} />
      {label}
    </Badge>
  );
}

export function KindBadge({ kind }: { kind: string }) {
  return <Badge kind={`kind ${kind === "rust" ? "accent" : "info"}`}>{kind === "rust" ? "MCRS" : "JAVA"}</Badge>;
}

export function Diff({ lines }: { lines: { op: string; text: string }[] }) {
  if (!lines?.length) return <div className="muted small">No changes.</div>;
  return (
    <div className="diff">
      {lines.map((l, i) => (
        <div key={i} className={l.op === "+" ? "add" : l.op === "-" ? "del" : "ctx"}>
          {l.op === " " ? "  " : l.op + " "}
          {l.text}
        </div>
      ))}
    </div>
  );
}

/** Poll a loader while mounted; returns [data, reload, error]. */
export function useLoad<T>(loader: () => Promise<T>, deps: unknown[], intervalMs?: number): [T | undefined, () => void, string | null] {
  const [data, setData] = useState<T>();
  const [err, setErr] = useState<string | null>(null);
  const [n, setN] = useState(0);
  const reload = useCallback(() => setN((x) => x + 1), []);
  useEffect(() => {
    let alive = true;
    const run = () =>
      loader()
        .then((d) => {
          if (alive) {
            setData(d);
            setErr(null);
          }
        })
        .catch((e) => alive && setErr(e?.message ?? String(e)));
    run();
    const t = intervalMs ? window.setInterval(run, intervalMs) : undefined;
    return () => {
      alive = false;
      if (t) window.clearInterval(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, n]);
  return [data, reload, err];
}

export function Sparkline({ values, color = "var(--accent)", max }: { values: (number | null)[]; color?: string; max?: number }) {
  const v = values.filter((x): x is number => x != null);
  if (v.length < 2) return <svg className="spark" aria-hidden />;
  const hi = max ?? Math.max(...v, 1e-9);
  const lo = Math.min(0, ...v);
  const w = 100;
  const h = 30;
  const pts = values
    .map((x, i) => (x == null ? null : `${((i / (values.length - 1)) * w).toFixed(2)},${(h - ((x - lo) / (hi - lo || 1)) * (h - 2) - 1).toFixed(2)}`))
    .filter(Boolean)
    .join(" ");
  return (
    <svg className="spark" viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" aria-hidden>
      <polyline points={pts} fill="none" stroke={color} strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}
