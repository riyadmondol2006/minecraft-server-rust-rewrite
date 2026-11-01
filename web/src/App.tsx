import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { ApiError, get, live, onAuthError, post, setCsrf } from "./api";
import { Link, Notice, useRoute, useToast, navigate } from "./components/ui";
import { LoginPage, SetupPage } from "./pages/Auth";
import { Dashboard } from "./pages/Dashboard";
import { CreateInstance } from "./pages/CreateInstance";
import { InstancePage } from "./pages/Instance";
import { AlertsPage } from "./pages/Alerts";
import { BenchPage } from "./pages/Bench";
import { UsersPage } from "./pages/Users";
import { AuditPage } from "./pages/Audit";
import { PanelSettingsPage } from "./pages/PanelSettings";
import { AccountPage } from "./pages/Account";

export type Me = {
  user: { id: number; username: string; role: "owner" | "admin" | "operator" | "viewer"; totp_enabled: boolean };
  csrf: string | null;
  require_2fa: boolean;
  must_setup_2fa: boolean;
  recovery_codes_left: number;
  tls: boolean;
  capabilities: { systemd_scope: boolean; memory_controller: boolean; cpu_controller: boolean; notes: string[] };
};

export type InstanceSummary = {
  id: string;
  name: string;
  kind: "java" | "rust";
  status: string;
  pid: number | null;
  rpc: string;
  extensions: boolean | null;
  role?: string;
  started_at: number | null;
  ready_at: number | null;
  last_error: string | null;
  last_exit: any;
  next_restart_at: number | null;
  game: any;
  sample: any;
};

type Session = {
  me: Me;
  reloadMe: () => Promise<void>;
  instances: InstanceSummary[];
  reloadInstances: () => void;
  unacked: number;
  setUnacked: (f: (n: number) => number) => void;
  theme: string;
  setTheme: (t: string) => void;
  logout: () => Promise<void>;
  isAdmin: boolean;
  wsConnected: boolean;
};

const Ctx = createContext<Session | null>(null);
export function useSession(): Session {
  const s = useContext(Ctx);
  if (!s) throw new Error("no session");
  return s;
}

function useTheme(): [string, (t: string) => void] {
  const [theme, setThemeState] = useState(() => localStorage.getItem("theme") ?? "auto");
  useEffect(() => {
    const apply = () => {
      const dark = theme === "dark" || (theme === "auto" && !matchMedia("(prefers-color-scheme: light)").matches);
      document.documentElement.dataset.theme = dark ? "dark" : "light";
    };
    apply();
    const mq = matchMedia("(prefers-color-scheme: light)");
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme]);
  return [
    theme,
    (t: string) => {
      localStorage.setItem("theme", t);
      setThemeState(t);
    },
  ];
}

export function App() {
  const [phase, setPhase] = useState<"loading" | "setup" | "login" | "mfa" | "ready" | "error">("loading");
  const [me, setMe] = useState<Me | null>(null);
  const [error, setError] = useState<string>("");
  const [theme, setTheme] = useTheme();

  const loadMe = useCallback(async () => {
    try {
      const m = await get<Me>("/auth/me");
      setCsrf(m.csrf);
      setMe(m);
      setPhase("ready");
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) {
        setPhase(e.code === "mfa_required" ? "mfa" : "login");
      } else {
        setError((e as Error).message);
        setPhase("error");
      }
    }
  }, []);

  useEffect(() => {
    get<{ needed: boolean }>("/setup")
      .then((s) => (s.needed ? setPhase("setup") : loadMe()))
      .catch((e) => {
        setError(e.message);
        setPhase("error");
      });
  }, [loadMe]);

  useEffect(
    () =>
      onAuthError((e) => {
        live.stop();
        setMe(null);
        setPhase(e.code === "mfa_required" ? "mfa" : "login");
      }),
    [],
  );

  if (phase === "loading") return <div className="auth-wrap muted">Loading…</div>;
  if (phase === "error")
    return (
      <div className="auth-wrap">
        <Notice kind="bad">Cannot reach the panel API: {error}</Notice>
      </div>
    );
  if (phase === "setup") return <SetupPage onDone={loadMe} />;
  if (phase === "login" || phase === "mfa") return <LoginPage mfa={phase === "mfa"} onDone={loadMe} />;
  return <Shell me={me!} reloadMe={loadMe} theme={theme} setTheme={setTheme} onLogout={() => setPhase("login")} />;
}

function Shell({ me, reloadMe, theme, setTheme, onLogout }: { me: Me; reloadMe: () => Promise<void>; theme: string; setTheme: (t: string) => void; onLogout: () => void }) {
  const [instances, setInstances] = useState<InstanceSummary[]>([]);
  const [unacked, setUnacked] = useState(0);
  const [navOpen, setNavOpen] = useState(false);
  const [wsConnected, setWs] = useState(false);
  const toast = useToast();
  const { path } = useRoute();

  const reloadInstances = useCallback(() => {
    get<InstanceSummary[]>("/instances").then(setInstances).catch(() => {});
  }, []);

  useEffect(() => {
    reloadInstances();
    get<any[]>("/alerts?unacked=true&limit=500").then((a) => setUnacked(a.length)).catch(() => {});
    live.start();
    const offState = live.onState(setWs);
    const off = live.on((e) => {
      if (e.kind === "status" && e.instance) {
        setInstances((list) => {
          const i = list.findIndex((x) => x.id === e.instance);
          if (i < 0) return list;
          const copy = list.slice();
          copy[i] = { ...copy[i], ...e.data };
          return copy;
        });
      } else if (e.kind === "metrics" && e.instance) {
        setInstances((list) => list.map((x) => (x.id === e.instance ? { ...x, sample: e.data } : x)));
      } else if (e.kind === "alert") {
        setUnacked((n) => n + 1);
        const sev = e.data?.severity;
        toast(sev === "critical" ? "bad" : sev === "warning" ? "warn" : "info", e.data?.message ?? "alert");
      }
    });
    return () => {
      off();
      offState();
    };
  }, [reloadInstances, toast]);

  useEffect(() => setNavOpen(false), [path]);

  const logout = useCallback(async () => {
    try {
      await post("/auth/logout");
    } catch {
      /* ignore */
    }
    live.stop();
    setCsrf(null);
    onLogout();
  }, [onLogout]);

  const isAdmin = me.user.role === "owner" || me.user.role === "admin";
  const session = useMemo<Session>(
    () => ({ me, reloadMe, instances, reloadInstances, unacked, setUnacked, theme, setTheme, logout, isAdmin, wsConnected }),
    [me, reloadMe, instances, reloadInstances, unacked, theme, setTheme, logout, isAdmin, wsConnected],
  );

  let page: ReactNode;
  const m = path.match(/^\/instances\/([a-z0-9-]+)(?:\/([a-z-]+))?\/?$/);
  if (me.must_setup_2fa && path !== "/account") {
    page = (
      <div className="page">
        <Notice kind="warn">
          This panel requires two-factor authentication. <Link to="/account">Set it up on your account page</Link> to continue.
        </Notice>
      </div>
    );
  } else if (path === "/" || path === "") page = <Dashboard />;
  else if (path === "/instances/new") page = <CreateInstance />;
  else if (m) page = <InstancePage key={m[1]} id={m[1]} tab={m[2] ?? "overview"} />;
  else if (path === "/alerts") page = <AlertsPage />;
  else if (path === "/bench") page = <BenchPage />;
  else if (path === "/users") page = <UsersPage />;
  else if (path === "/audit") page = <AuditPage />;
  else if (path === "/settings") page = <PanelSettingsPage />;
  else if (path === "/account") page = <AccountPage />;
  else
    page = (
      <div className="page">
        <Notice kind="warn">
          Page not found. <Link to="/">Go to the overview</Link>.
        </Notice>
      </div>
    );

  return (
    <Ctx.Provider value={session}>
      <a href="#main" className="skip">
        Skip to content
      </a>
      <div className={`shell ${navOpen ? "nav-open" : ""}`}>
        {navOpen ? <div className="scrim" onClick={() => setNavOpen(false)} /> : null}
        <Sidebar />
        <div className="main">
          <div className="topbar">
            <button className="btn icon ghost" aria-label="Open navigation" onClick={() => setNavOpen(true)}>
              ☰
            </button>
            <strong>mcrs panel</strong>
          </div>
          <main id="main">{page}</main>
        </div>
      </div>
    </Ctx.Provider>
  );
}

function NavLink({ to, children, exact }: { to: string; children: ReactNode; exact?: boolean }) {
  const { path } = useRoute();
  const active = exact ? path === to : path === to || path.startsWith(to + "/");
  return (
    <Link to={to} className={`nav-item ${active ? "active" : ""}`}>
      {children}
    </Link>
  );
}

function Sidebar() {
  const s = useSession();
  return (
    <nav className="sidebar" aria-label="Main">
      <div className="brand">
        <div className="brand-mark">mc</div>
        <div>
          <div className="brand-name">mcrs panel</div>
          <div className="brand-sub">MC 26.3 · protocol 777</div>
        </div>
      </div>
      <NavLink to="/" exact>
        Overview
      </NavLink>
      <NavLink to="/alerts">
        Alerts {s.unacked > 0 ? <span className="count">{s.unacked > 99 ? "99+" : s.unacked}</span> : null}
      </NavLink>
      <NavLink to="/bench">Benchmarks</NavLink>
      <div className="nav-group">Instances</div>
      {s.instances.map((i) => (
        <NavLink key={i.id} to={`/instances/${i.id}`}>
          <span className={`dot ${i.status === "running" ? "ok" : i.status === "crashed" || i.status === "backoff" ? "bad" : i.status === "stopped" ? "" : "warn"}`} />
          <span className="ellipsis">{i.name}</span>
          <span className="kind">{i.kind === "rust" ? "MCRS" : "JAVA"}</span>
        </NavLink>
      ))}
      {s.isAdmin ? (
        <button className="nav-item" onClick={() => navigate("/instances/new")}>
          <span className="muted">+</span> New instance
        </button>
      ) : null}
      {s.isAdmin ? (
        <>
          <div className="nav-group">Administration</div>
          <NavLink to="/users">Users &amp; access</NavLink>
          <NavLink to="/audit">Audit log</NavLink>
          <NavLink to="/settings">Panel settings</NavLink>
        </>
      ) : (
        <>
          <div className="nav-group">Activity</div>
          <NavLink to="/audit">My activity</NavLink>
        </>
      )}
      <div className="sidebar-foot">
        <span className={`dot ${s.wsConnected ? "ok" : "warn"}`} title={s.wsConnected ? "Live updates connected" : "Live updates reconnecting"} />
        <Link to="/account" className="ellipsis">
          {s.me.user.username}
        </Link>
        <span className="badge">{s.me.user.role}</span>
        <span className="spacer" />
        <button
          className="btn icon ghost sm"
          title={`Theme: ${s.theme}`}
          aria-label="Toggle theme"
          onClick={() => s.setTheme(s.theme === "auto" ? "dark" : s.theme === "dark" ? "light" : "auto")}
        >
          {s.theme === "light" ? "☀" : s.theme === "dark" ? "☾" : "◐"}
        </button>
        <button className="btn icon ghost sm" title="Log out" aria-label="Log out" onClick={s.logout}>
          ⏻
        </button>
      </div>
    </nav>
  );
}
