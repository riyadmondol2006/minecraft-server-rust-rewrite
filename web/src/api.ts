// REST + WebSocket client for /api/v1 (see docs/panel-api.md).

export class ApiError extends Error {
  status: number;
  code: string;
  /** `[{field, message}]` for validation errors. */
  fields?: { field: string; message: string }[];
  constructor(status: number, code: string, message: string, fields?: { field: string; message: string }[]) {
    super(message);
    this.status = status;
    this.code = code;
    this.fields = fields;
  }
}

let csrf: string | null = null;
export function setCsrf(t: string | null) {
  csrf = t;
}

type Listener = (e: ApiError) => void;
const authListeners = new Set<Listener>();
/** Notified on 401s so the app can return to the login screen. */
export function onAuthError(l: Listener) {
  authListeners.add(l);
  return () => {
    authListeners.delete(l);
  };
}

export async function api<T = any>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers["content-type"] = "application/json";
  if (method !== "GET" && csrf) headers["x-csrf-token"] = csrf;
  const res = await fetch(`/api/v1${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: "same-origin",
  });
  const text = await res.text();
  let data: any = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { message: text };
    }
  }
  if (!res.ok) {
    const err = new ApiError(res.status, data?.error ?? "error", data?.message ?? res.statusText, Array.isArray(data?.fields) ? data.fields : undefined);
    if (res.status === 401 && err.code !== "invalid_credentials" && err.code !== "invalid_code") {
      authListeners.forEach((l) => l(err));
    }
    throw err;
  }
  return data as T;
}

export const get = <T = any>(p: string) => api<T>("GET", p);
export const post = <T = any>(p: string, b: unknown = {}) => api<T>("POST", p, b);
export const put = <T = any>(p: string, b: unknown = {}) => api<T>("PUT", p, b);
export const patch = <T = any>(p: string, b: unknown = {}) => api<T>("PATCH", p, b);
export const del = <T = any>(p: string) => api<T>("DELETE", p);

/** Raw-body upload with progress (fetch has no upload progress events). */
export function upload(path: string, file: Blob, onProgress?: (fraction: number) => void): Promise<any> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", `/api/v1${path}`);
    xhr.setRequestHeader("content-type", "application/octet-stream");
    if (csrf) xhr.setRequestHeader("x-csrf-token", csrf);
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress?.(e.loaded / e.total);
    xhr.onload = () => {
      let data: any = null;
      try {
        data = JSON.parse(xhr.responseText);
      } catch {
        data = { message: xhr.responseText };
      }
      if (xhr.status >= 200 && xhr.status < 300) resolve(data);
      else reject(new ApiError(xhr.status, data?.error ?? "error", data?.message ?? xhr.statusText));
    };
    xhr.onerror = () => reject(new ApiError(0, "network", "network error during upload"));
    xhr.send(file);
  });
}

export const enc = encodeURIComponent;

// ---------------------------------------------------------------------------------------------
// Live events

export type LiveEvent = { instance?: string | null; kind: string; ts?: number; data: any; status?: any };
type Handler = (e: LiveEvent) => void;

class Live {
  private ws: WebSocket | null = null;
  private handlers = new Set<Handler>();
  private subs: string[] = ["*"];
  private retry = 0;
  private closed = true;
  private timer: number | undefined;
  connected = false;
  private stateListeners = new Set<(c: boolean) => void>();

  start() {
    if (!this.closed) return;
    this.closed = false;
    this.open();
  }

  stop() {
    this.closed = true;
    window.clearTimeout(this.timer);
    this.ws?.close();
    this.ws = null;
  }

  private open() {
    const proto = location.protocol === "https:" ? "wss" : "ws";
    const ws = new WebSocket(`${proto}://${location.host}/api/v1/ws`);
    this.ws = ws;
    ws.onopen = () => {
      this.retry = 0;
      this.setConnected(true);
      ws.send(JSON.stringify({ subscribe: this.subs }));
    };
    ws.onmessage = (m) => {
      try {
        const e = JSON.parse(m.data) as LiveEvent;
        this.handlers.forEach((h) => h(e));
      } catch {
        /* ignore malformed */
      }
    };
    ws.onclose = () => {
      this.setConnected(false);
      if (this.closed) return;
      const delay = Math.min(15000, 500 * 2 ** this.retry++);
      this.timer = window.setTimeout(() => this.open(), delay);
    };
  }

  private setConnected(c: boolean) {
    this.connected = c;
    this.stateListeners.forEach((l) => l(c));
  }

  onState(l: (c: boolean) => void) {
    this.stateListeners.add(l);
    return () => {
      this.stateListeners.delete(l);
    };
  }

  /** Subscribe to instance ids ("*" = all visible; console lines need an explicit id). */
  subscribe(ids: string[]) {
    this.subs = ids;
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify({ subscribe: ids }));
  }

  on(h: Handler) {
    this.handlers.add(h);
    return () => {
      this.handlers.delete(h);
    };
  }
}

export const live = new Live();

// ---------------------------------------------------------------------------------------------
// Formatting

export function fmtBytes(n?: number | null, digits = 1): string {
  if (n == null || !isFinite(n)) return "—";
  const u = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (Math.abs(n) >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i === 0 ? 0 : digits)} ${u[i]}`;
}

export function fmtNum(n?: number | null, digits = 1): string {
  if (n == null || !isFinite(n)) return "—";
  return n.toLocaleString(undefined, { maximumFractionDigits: digits });
}

export function fmtDuration(secs?: number | null): string {
  if (secs == null || !isFinite(secs)) return "—";
  secs = Math.max(0, Math.round(secs));
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m ${s}s`;
  return `${s}s`;
}

export function fmtTime(unix?: number | null): string {
  if (!unix) return "—";
  return new Date(unix * 1000).toLocaleString();
}

export function fmtAgo(unix?: number | null): string {
  if (!unix) return "never";
  const d = Date.now() / 1000 - unix;
  if (d < 0) return `in ${fmtDuration(-d)}`;
  if (d < 45) return "just now";
  return `${fmtDuration(d)} ago`;
}
