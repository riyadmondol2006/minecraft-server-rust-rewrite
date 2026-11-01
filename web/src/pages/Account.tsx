import { useState } from "react";
import { del, fmtAgo, fmtTime, get, post } from "../api";
import { useSession } from "../App";
import { Badge, Button, Card, Empty, Field, Modal, Notice, Switch, useAction, useLoad } from "../components/ui";

export function AccountPage() {
  const s = useSession();
  return (
    <div className="page" style={{ maxWidth: 1100 }}>
      <div className="page-head">
        <div className="grow">
          <h1>Account</h1>
          <div className="sub">
            Signed in as <strong>{s.me.user.username}</strong> ({s.me.user.role}).
          </div>
        </div>
      </div>
      {s.me.must_setup_2fa ? (
        <div style={{ marginBottom: 14 }}>
          <Notice kind="warn">Two-factor authentication is required by this panel. Enable it below to continue.</Notice>
        </div>
      ) : null}
      <div className="grid cols-2" style={{ alignItems: "start" }}>
        <TwoFactor />
        <Password />
      </div>
      <div className="stack" style={{ marginTop: 14 }}>
        <Sessions />
        <Tokens />
      </div>
    </div>
  );
}

function CodesBox({ codes }: { codes: string[] }) {
  return (
    <div className="stack">
      <Notice kind="warn">Save these recovery codes now. Each works once if you lose your authenticator. They will not be shown again.</Notice>
      <div className="codes">
        {codes.map((c) => (
          <span key={c}>{c}</span>
        ))}
      </div>
      <Button size="sm" onClick={() => navigator.clipboard?.writeText(codes.join("\n"))}>
        Copy to clipboard
      </Button>
    </div>
  );
}

function TwoFactor() {
  const s = useSession();
  const [setup, setSetup] = useState<any>(null);
  const [pw, setPw] = useState("");
  const [code, setCode] = useState("");
  const [codes, setCodes] = useState<string[] | null>(null);
  const [disabling, setDisabling] = useState(false);
  const { busy, run } = useAction();
  const enabled = s.me.user.totp_enabled;
  return (
    <Card title="Two-factor authentication" actions={enabled ? <Badge kind="ok">enabled</Badge> : <Badge kind="warn">off</Badge>}>
      {codes ? (
        <CodesBox codes={codes} />
      ) : enabled ? (
        <div className="stack">
          <div className="muted small">TOTP (RFC 6238, 6 digits, 30 s). {s.me.recovery_codes_left} recovery codes left.</div>
          <div className="row">
            <RegenCodes onCodes={setCodes} />
            {!s.me.require_2fa ? (
              <Button variant="danger" onClick={() => setDisabling(true)}>
                Disable 2FA
              </Button>
            ) : null}
          </div>
          {disabling ? <Disable2fa onClose={() => setDisabling(false)} /> : null}
        </div>
      ) : !setup ? (
        <form
          className="stack"
          onSubmit={async (e) => {
            e.preventDefault();
            const r = await run(() => post("/account/2fa/setup", { password: pw }));
            if (r) setSetup(r);
          }}
        >
          <div className="muted small">Use an authenticator app (Aegis, 1Password, Google Authenticator, …). Confirm your password to begin.</div>
          <Field label="Current password">
            <input className="input" type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="current-password" required />
          </Field>
          <Button type="submit" variant="primary" busy={busy}>
            Set up 2FA
          </Button>
        </form>
      ) : (
        <form
          className="stack"
          onSubmit={async (e) => {
            e.preventDefault();
            const r = await run(() => post("/account/2fa/enable", { code }), "Two-factor authentication enabled");
            if (r) {
              setCodes(r.recovery_codes);
              await s.reloadMe();
            }
          }}
        >
          <div className="row" style={{ alignItems: "flex-start", gap: 18 }}>
            <div className="qr">
              <img alt="QR code for your authenticator app" src={`data:image/svg+xml;base64,${btoa(setup.qr_svg)}`} />
            </div>
            <div className="stack" style={{ flex: 1, minWidth: 200 }}>
              <div className="small">Scan the QR code, or enter this secret manually:</div>
              <code style={{ wordBreak: "break-all" }}>{setup.secret}</code>
              <Field label="Code from the app">
                <input className="input mono" value={code} onChange={(e) => setCode(e.target.value)} inputMode="numeric" autoComplete="one-time-code" maxLength={7} required />
              </Field>
              <Button type="submit" variant="primary" busy={busy}>
                Verify &amp; enable
              </Button>
            </div>
          </div>
        </form>
      )}
    </Card>
  );
}

function RegenCodes({ onCodes }: { onCodes: (c: string[]) => void }) {
  const [open, setOpen] = useState(false);
  const [pw, setPw] = useState("");
  const { busy, run } = useAction();
  return (
    <>
      <Button onClick={() => setOpen(true)}>New recovery codes</Button>
      {open ? (
        <Modal
          title="Generate new recovery codes"
          onClose={() => setOpen(false)}
          footer={
            <Button
              variant="primary"
              busy={busy}
              onClick={async () => {
                const r = await run(() => post("/account/2fa/recovery-codes", { password: pw }));
                if (r) {
                  onCodes(r.recovery_codes);
                  setOpen(false);
                }
              }}
            >
              Generate
            </Button>
          }
        >
          <Field label="Current password" hint="Old codes stop working.">
            <input className="input" type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="current-password" />
          </Field>
        </Modal>
      ) : null}
    </>
  );
}

function Disable2fa({ onClose }: { onClose: () => void }) {
  const s = useSession();
  const [pw, setPw] = useState("");
  const [code, setCode] = useState("");
  const { busy, run } = useAction();
  return (
    <Modal
      title="Disable two-factor authentication"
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
              if (await run(() => post("/account/2fa/disable", { password: pw, code }), "2FA disabled")) {
                await s.reloadMe();
                onClose();
              }
            }}
          >
            Disable
          </Button>
        </>
      }
    >
      <div className="stack">
        <Field label="Current password">
          <input className="input" type="password" value={pw} onChange={(e) => setPw(e.target.value)} />
        </Field>
        <Field label="Authenticator or recovery code">
          <input className="input mono" value={code} onChange={(e) => setCode(e.target.value)} />
        </Field>
      </div>
    </Modal>
  );
}

function Password() {
  const [cur, setCur] = useState("");
  const [n1, setN1] = useState("");
  const [n2, setN2] = useState("");
  const { busy, run } = useAction();
  return (
    <Card title="Change password">
      <form
        className="stack"
        onSubmit={async (e) => {
          e.preventDefault();
          if (await run(() => post("/account/password", { current: cur, new: n1 }), "Password changed; other sessions were signed out")) {
            setCur("");
            setN1("");
            setN2("");
          }
        }}
      >
        <Field label="Current password">
          <input className="input" type="password" value={cur} onChange={(e) => setCur(e.target.value)} autoComplete="current-password" required />
        </Field>
        <Field label="New password" hint="At least 10 characters.">
          <input className="input" type="password" value={n1} onChange={(e) => setN1(e.target.value)} autoComplete="new-password" minLength={10} required />
        </Field>
        <Field label="Repeat new password" error={n2 && n1 !== n2 ? "Passwords do not match" : null}>
          <input className="input" type="password" value={n2} onChange={(e) => setN2(e.target.value)} autoComplete="new-password" required />
        </Field>
        <Button type="submit" busy={busy} disabled={!cur || n1.length < 10 || n1 !== n2}>
          Change password
        </Button>
      </form>
    </Card>
  );
}

function Sessions() {
  const [rows, reload] = useLoad<any[]>(() => get("/account/sessions"), []);
  const { busy, run } = useAction();
  return (
    <Card title="Active sessions" pad={false}>
      {rows?.length ? (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Device</th>
                <th>IP</th>
                <th>Signed in</th>
                <th>Last active</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.id}>
                  <td className="small ellipsis" style={{ maxWidth: 380 }} title={r.user_agent}>
                    {r.user_agent || "unknown"} {r.current ? <Badge kind="ok">this session</Badge> : null}
                  </td>
                  <td className="mono small">{r.ip}</td>
                  <td className="small">{fmtTime(r.created_at)}</td>
                  <td className="small">{fmtAgo(r.last_seen)}</td>
                  <td className="actions">
                    {!r.current ? (
                      <Button size="sm" variant="ghost" busy={busy} onClick={async () => (await run(() => del(`/account/sessions/${r.id}`), "Session revoked")) && reload()}>
                        Revoke
                      </Button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <Empty title="No sessions" />
      )}
    </Card>
  );
}

function Tokens() {
  const [rows, reload] = useLoad<any[]>(() => get("/account/tokens"), []);
  const [name, setName] = useState("");
  const [ro, setRo] = useState(true);
  const [days, setDays] = useState("");
  const [created, setCreated] = useState<string | null>(null);
  const { busy, run } = useAction();
  return (
    <Card title="API tokens" pad={false}>
      <div className="card-body stack">
        <div className="muted small">
          For automation: send <code>Authorization: Bearer mcp_…</code>. A token acts with your role; read-only tokens can only make GET requests. Tokens cannot change account settings.
        </div>
        <form
          className="row"
          onSubmit={async (e) => {
            e.preventDefault();
            const r = await run(() => post("/account/tokens", { name, read_only: ro, expires_days: days ? +days : null }));
            if (r) {
              setCreated(r.token);
              setName("");
              reload();
            }
          }}
        >
          <input className="input" style={{ maxWidth: 240 }} placeholder="Token name" value={name} onChange={(e) => setName(e.target.value)} required aria-label="Token name" />
          <input className="input num" style={{ width: 150 }} type="number" min={1} placeholder="Expires (days)" value={days} onChange={(e) => setDays(e.target.value)} aria-label="Expiry in days" />
          <label className="check">
            <Switch checked={ro} onChange={setRo} label="Read-only" /> Read-only
          </label>
          <Button type="submit" variant="primary" busy={busy}>
            Create token
          </Button>
        </form>
        {created ? (
          <Notice kind="ok">
            New token (shown once): <code style={{ wordBreak: "break-all" }}>{created}</code>
          </Notice>
        ) : null}
      </div>
      {rows?.length ? (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Name</th>
                <th>Prefix</th>
                <th>Access</th>
                <th>Created</th>
                <th>Last used</th>
                <th>Expires</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {rows.map((t) => (
                <tr key={t.id}>
                  <td>{t.name}</td>
                  <td className="mono small">{t.prefix}…</td>
                  <td>{t.read_only ? <Badge>read-only</Badge> : <Badge kind="warn">read-write</Badge>}</td>
                  <td className="small">{fmtTime(t.created_at)}</td>
                  <td className="small">{fmtAgo(t.last_used)}</td>
                  <td className="small">{t.expires_at ? fmtTime(t.expires_at) : "never"}</td>
                  <td className="actions">
                    <Button size="sm" variant="ghost" busy={busy} onClick={async () => (await run(() => del(`/account/tokens/${t.id}`), "Token deleted")) && reload()}>
                      Delete
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
    </Card>
  );
}
