import { createContext, useContext, useEffect, useState } from "react";
import { fmtAgo, fmtDuration, get, live, post } from "../api";
import { useSession } from "../App";
import { Button, Confirm, KindBadge, Notice, StatusPill, Tabs, navigate, useAction, useLoad } from "../components/ui";
import { Overview } from "./instance/Overview";
import { ConsoleTab } from "./instance/Console";
import { PlayersTab } from "./instance/Players";
import { SkinsTab } from "./instance/Skins";
import { WorldsTab } from "./instance/Worlds";
import { BackupsTab } from "./instance/Backups";
import { SettingsTab } from "./instance/Settings";
import { FilesTab } from "./instance/Files";
import { SchedulesTab } from "./instance/Schedules";
import { LogsTab } from "./instance/Logs";
import { AnalyticsTab } from "./instance/Analytics";
import { PregenTab } from "./instance/Pregen";
import { PerformanceTab } from "./instance/Performance";

export type Detail = any;
const order = ["viewer", "operator", "admin", "owner"];
type Ctx = { d: Detail; reload: () => void; can: (min: "viewer" | "operator" | "admin") => boolean; id: string };
const InstCtx = createContext<Ctx | null>(null);
export const useInst = () => useContext(InstCtx)!;

const TABS = [
  { id: "overview", label: "Overview" },
  { id: "console", label: "Console" },
  { id: "players", label: "Players" },
  { id: "skins", label: "Skins" },
  { id: "worlds", label: "Worlds" },
  { id: "pregen", label: "Pre-generation" },
  { id: "backups", label: "Backups" },
  { id: "settings", label: "Settings" },
  { id: "files", label: "Files" },
  { id: "schedules", label: "Schedules" },
  { id: "logs", label: "Logs & diagnostics" },
  { id: "analytics", label: "Analytics" },
  { id: "performance", label: "Performance" },
] as const;

export function InstancePage({ id, tab }: { id: string; tab: string }) {
  const s = useSession();
  const [d, reload, err] = useLoad<Detail>(() => get(`/instances/${id}`), [id]);
  const [live_, setLive] = useState<any>(null);
  const { busy, run } = useAction();
  const [confirm, setConfirm] = useState<null | "kill" | "stop" | "restart">(null);

  useEffect(() => {
    live.subscribe([id]);
    const off = live.on((e) => {
      if (e.instance !== id) return;
      if (e.kind === "status") setLive((x: any) => ({ ...x, ...e.data }));
      if (e.kind === "metrics") setLive((x: any) => ({ ...x, sample: e.data }));
    });
    return () => {
      off();
      live.subscribe(["*"]);
    };
  }, [id]);
  useEffect(() => setLive(null), [d]);

  if (err && !d) return <div className="page"><Notice kind="bad">{err}</Notice></div>;
  if (!d) return <div className="page muted">Loading…</div>;
  const merged = { ...d, ...(live_ ?? {}) };
  const role = merged.role ?? "viewer";
  const can = (min: string) => order.indexOf(role) >= order.indexOf(min);
  const status: string = merged.status;
  const alive = ["running", "starting", "stopping"].includes(status);

  const act = async (what: string) => {
    await run(() => post(`/instances/${id}/${what}`), `${what[0].toUpperCase() + what.slice(1)} requested`);
    reload();
    s.reloadInstances();
  };

  return (
    <InstCtx.Provider value={{ d: merged, reload, can: can as Ctx["can"], id }}>
      <div className="page">
        <div className="page-head">
          <div className="grow">
            <div className="row">
              <KindBadge kind={merged.kind} />
              <h1>{merged.name}</h1>
              <StatusPill status={status} />
            </div>
            <div className="sub">
              <span className="mono">{merged.id}</span> · {merged.dir} · management: {merged.rpc}
              {merged.pid ? ` · pid ${merged.pid}` : ""}
              {alive && merged.started_at ? ` · up ${fmtDuration(Date.now() / 1000 - merged.started_at)}` : ""}
              {merged.wrapped_in_scope ? " · cgroup scope" : ""}
            </div>
          </div>
          {can("operator") ? (
            <div className="row">
              {!alive ? (
                <Button variant="primary" busy={busy} onClick={() => act("start")} disabled={status === "starting"}>
                  Start
                </Button>
              ) : (
                <>
                  <Button busy={busy} onClick={() => setConfirm("restart")}>
                    Restart
                  </Button>
                  <Button variant="danger" busy={busy} onClick={() => setConfirm("stop")}>
                    Stop
                  </Button>
                </>
              )}
              {status === "backoff" ? (
                <Button busy={busy} onClick={() => act("stop")}>
                  Cancel restart
                </Button>
              ) : null}
              {alive ? (
                <Button variant="ghost" busy={busy} onClick={() => setConfirm("kill")} title="SIGKILL immediately (no save)">
                  Kill
                </Button>
              ) : null}
            </div>
          ) : null}
        </div>

        {!merged.eula_accepted ? <EulaNotice id={id} canAccept={can("admin")} onDone={reload} /> : null}
        {merged.last_error ? (
          <div style={{ marginBottom: 12 }}>
            <Notice kind="bad">{merged.last_error}</Notice>
          </div>
        ) : null}
        {status === "backoff" && merged.next_restart_at ? (
          <div style={{ marginBottom: 12 }}>
            <Notice kind="warn">
              Crashed {merged.consecutive_crashes}× in a row — automatic restart {fmtAgo(merged.next_restart_at)}.
            </Notice>
          </div>
        ) : null}
        {status === "crashed" ? (
          <div style={{ marginBottom: 12 }}>
            <Notice kind="bad">
              The server crashed{merged.last_exit?.signal ? ` (signal ${merged.last_exit.signal})` : merged.last_exit?.code != null ? ` (exit code ${merged.last_exit.code})` : ""}. See{" "}
              <a href="#" onClick={(e) => (e.preventDefault(), navigate(`/instances/${id}/logs`))}>
                logs &amp; diagnostics
              </a>
              .
            </Notice>
          </div>
        ) : null}

        <Tabs value={tab} tabs={TABS.map((t) => ({ ...t, hidden: (t.id === "files" || t.id === "settings" || t.id === "schedules") && !can("admin") && t.id === "files" }))} onChange={(t) => navigate(`/instances/${id}${t === "overview" ? "" : "/" + t}`)} />
        {tab === "overview" && <Overview />}
        {tab === "console" && <ConsoleTab />}
        {tab === "players" && <PlayersTab />}
        {tab === "skins" && <SkinsTab />}
        {tab === "worlds" && <WorldsTab />}
        {tab === "pregen" && <PregenTab />}
        {tab === "backups" && <BackupsTab />}
        {tab === "settings" && <SettingsTab />}
        {tab === "files" && <FilesTab />}
        {tab === "schedules" && <SchedulesTab />}
        {tab === "logs" && <LogsTab />}
        {tab === "analytics" && <AnalyticsTab />}
        {tab === "performance" && <PerformanceTab />}
      </div>
      {confirm ? (
        <Confirm
          title={confirm === "kill" ? "Kill the server process?" : confirm === "stop" ? "Stop the server?" : "Restart the server?"}
          body={
            confirm === "kill"
              ? "Sends SIGKILL immediately. Unsaved world changes since the last autosave are lost."
              : confirm === "stop"
                ? "Stops gracefully via the management protocol (or the console `stop` command), then SIGTERM/SIGKILL after the configured timeouts. Players are disconnected."
                : "Stops gracefully, then starts again. Players are disconnected."
          }
          danger={confirm !== "restart"}
          confirmLabel={confirm === "kill" ? "Kill" : confirm === "stop" ? "Stop" : "Restart"}
          onConfirm={() => act(confirm)}
          onClose={() => setConfirm(null)}
        />
      ) : null}
    </InstCtx.Provider>
  );
}

function EulaNotice({ id, canAccept, onDone }: { id: string; canAccept: boolean; onDone: () => void }) {
  const { busy, run } = useAction();
  return (
    <div style={{ marginBottom: 12 }}>
      <Notice kind="warn">
        <div className="row">
          <span>
            The <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noreferrer noopener">Minecraft EULA</a> has not been accepted for this instance; the server will refuse to start.
          </span>
          {canAccept ? (
            <Button size="sm" busy={busy} onClick={async () => (await run(() => post(`/instances/${id}/eula`, { accept: true }), "EULA accepted")) && onDone()}>
              I agree to the EULA
            </Button>
          ) : null}
        </div>
      </Notice>
    </div>
  );
}
