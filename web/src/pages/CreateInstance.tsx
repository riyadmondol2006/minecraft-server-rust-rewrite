import { useState } from "react";
import { post } from "../api";
import { useSession } from "../App";
import { Button, Card, Field, Notice, Seg, Switch, navigate, useAction } from "../components/ui";

export function CreateInstance() {
  const s = useSession();
  const { busy, run } = useAction();
  const [kind, setKind] = useState<"java" | "rust">("java");
  const [name, setName] = useState("");
  const [id, setId] = useState("");
  const [dir, setDir] = useState("");
  const [adopt, setAdopt] = useState(false);
  const [jar, setJar] = useState("");
  const [javaPath, setJavaPath] = useState("java");
  const [xms, setXms] = useState(1024);
  const [xmx, setXmx] = useState(2048);
  const [binary, setBinary] = useState("mcrs");
  const [vanillaJar, setVanillaJar] = useState("");
  const [port, setPort] = useState(25565);
  const [online, setOnline] = useState(true);
  const [motd, setMotd] = useState("");
  const [eula, setEula] = useState(false);

  if (!s.isAdmin) return <div className="page"><Notice kind="warn">Only admins can create instances.</Notice></div>;
  const autoId = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 40);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const body: any = { name, kind, accept_eula: eula, server_port: port, online_mode: online, adopt_existing: adopt };
    if (id) body.id = id;
    if (dir) body.dir = dir;
    if (motd) body.motd = motd;
    if (kind === "java") Object.assign(body, { server_jar: jar, java_path: javaPath, xms_mb: xms, xmx_mb: xmx });
    else Object.assign(body, { binary, vanilla_jar: vanillaJar || undefined });
    const r = await run(() => post("/instances", body), "Instance created");
    if (r) {
      s.reloadInstances();
      navigate(`/instances/${r.id}`);
    }
  }

  return (
    <div className="page" style={{ maxWidth: 860 }}>
      <div className="page-head">
        <div className="grow">
          <h1>New instance</h1>
          <div className="sub">An instance is one server directory supervised by the panel.</div>
        </div>
      </div>
      <form onSubmit={submit} className="stack">
        <Card title="Server software">
          <div className="stack">
            <Seg
              value={kind}
              onChange={setKind}
              label="Server type"
              options={[
                { value: "java", label: "Official Java server" },
                { value: "rust", label: "mcrs (Rust)" },
              ]}
            />
            {kind === "java" ? (
              <div className="muted small">Runs your own <code>server.jar</code> with <code>java -Xms… -Xmx… -jar server.jar nogui</code>. The jar is copied into the instance directory. Minecraft 26.x needs Java 25+.</div>
            ) : (
              <div className="muted small">Runs the <code>mcrs</code> binary. mcrs adds extended metrics and chunk pre-generation through <code>mcrs:*</code> management methods.</div>
            )}
          </div>
        </Card>
        <Card title="Basics">
          <div className="grid cols-2">
            <Field label="Name" htmlFor="name">
              <input id="name" className="input" value={name} onChange={(e) => setName(e.target.value)} required maxLength={64} />
            </Field>
            <Field label="ID" hint={`Used in URLs and folder names. Default: ${autoId || "derived from the name"}`} htmlFor="id">
              <input id="id" className="input mono" value={id} onChange={(e) => setId(e.target.value.toLowerCase())} pattern="[a-z0-9-]{1,48}" placeholder={autoId} />
            </Field>
            <Field label="Directory" hint="Absolute path. Default: <panel instances dir>/<id>" htmlFor="dir">
              <input id="dir" className="input mono" value={dir} onChange={(e) => setDir(e.target.value)} placeholder="/srv/minecraft/survival" />
            </Field>
            <Field label="Existing server directory" hint="Manage a directory that already contains a server (worlds, configs).">
              <label className="check">
                <Switch checked={adopt} onChange={setAdopt} label="Adopt existing directory" /> Adopt existing files
              </label>
            </Field>
          </div>
        </Card>
        {kind === "java" ? (
          <Card title="Java">
            <div className="grid cols-2">
              <Field label="Path to server.jar" hint="Your official server jar (it is copied into the instance)." htmlFor="jar">
                <input id="jar" className="input mono" value={jar} onChange={(e) => setJar(e.target.value)} required placeholder="/home/me/server.jar" />
              </Field>
              <Field label="Java executable" htmlFor="java">
                <input id="java" className="input mono" value={javaPath} onChange={(e) => setJavaPath(e.target.value)} />
              </Field>
              <Field label="Initial heap (-Xms, MB)" htmlFor="xms">
                <input id="xms" className="input num" type="number" min={64} value={xms} onChange={(e) => setXms(+e.target.value)} />
              </Field>
              <Field label="Maximum heap (-Xmx, MB)" error={xms > xmx ? "-Xms cannot exceed -Xmx" : null} htmlFor="xmx">
                <input id="xmx" className="input num" type="number" min={128} value={xmx} onChange={(e) => setXmx(+e.target.value)} />
              </Field>
            </div>
          </Card>
        ) : (
          <Card title="mcrs">
            <div className="grid cols-2">
              <Field label="Vanilla data (server.jar)" hint="mcrs reads blocks, items and worldgen data from your official 26.3 server.jar (passed as --vanilla; copied into the instance). Leave empty only when adopting a directory that already has server.jar." htmlFor="vjar">
                <input id="vjar" className="input mono" value={vanillaJar} onChange={(e) => setVanillaJar(e.target.value)} required={!adopt} placeholder="/home/me/server.jar" />
              </Field>
              <Field label="mcrs binary" hint={<>Default <code>mcrs</code>: the binary next to mcrs-panel, else in the instance directory, else on PATH. Or an absolute path. The resolved path is shown on the instance overview.</>} htmlFor="bin">
                <input id="bin" className="input mono" value={binary} onChange={(e) => setBinary(e.target.value)} required />
              </Field>
            </div>
          </Card>
        )}
        <Card title="Network">
          <div className="grid cols-3">
            <Field label="Game port" htmlFor="port">
              <input id="port" className="input num" type="number" min={1} max={65535} value={port} onChange={(e) => setPort(+e.target.value)} />
            </Field>
            <Field label="Online mode" hint="Authenticate players with Mojang. Turn off only for private/LAN testing.">
              <label className="check">
                <Switch checked={online} onChange={setOnline} label="Online mode" /> {online ? "On" : "Off (insecure)"}
              </label>
            </Field>
            <Field label="MOTD" htmlFor="motd">
              <input id="motd" className="input" value={motd} onChange={(e) => setMotd(e.target.value)} placeholder="A Minecraft Server" maxLength={236} />
            </Field>
          </div>
          <div className="muted small" style={{ marginTop: 10 }}>
            The panel enables the Minecraft Server Management Protocol on <code>127.0.0.1</code> with a random 40-character secret and a free port from the configured range.
          </div>
        </Card>
        <Card>
          <label className="check">
            <input type="checkbox" checked={eula} onChange={(e) => setEula(e.target.checked)} />
            <span>
              I agree to the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noreferrer noopener">Minecraft EULA</a> (writes <code>eula=true</code>; the server will not start without it).
            </span>
          </label>
        </Card>
        <div className="row end">
          <Button type="button" variant="ghost" onClick={() => navigate("/")}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" busy={busy} disabled={!name || (kind === "java" && (!jar || xms > xmx)) || (kind === "rust" && !adopt && !vanillaJar)}>
            Create instance
          </Button>
        </div>
      </form>
    </div>
  );
}
