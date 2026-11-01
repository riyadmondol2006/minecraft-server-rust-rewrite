import { useState } from "react";
import { post, setCsrf } from "../api";
import { Button, Field, Notice } from "../components/ui";

function Brand({ sub }: { sub: string }) {
  return (
    <div className="auth-title">
      <div className="brand-mark">mc</div>
      <div>
        <h1>mcrs panel</h1>
        <div className="muted small">{sub}</div>
      </div>
    </div>
  );
}

export function SetupPage({ onDone }: { onDone: () => void }) {
  const [token, setToken] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [password2, setPassword2] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const mismatch = password2.length > 0 && password !== password2;
  return (
    <div className="auth-wrap">
      <form
        className="card auth-card"
        onSubmit={async (e) => {
          e.preventDefault();
          if (password !== password2) return;
          setBusy(true);
          setErr(null);
          try {
            const r = await post<{ csrf: string }>("/setup", { setup_token: token.trim(), username, password });
            setCsrf(r.csrf);
            onDone();
          } catch (e: any) {
            setErr(e.message);
          } finally {
            setBusy(false);
          }
        }}
      >
        <div className="card-body stack">
          <Brand sub="First-run setup" />
          <p className="muted">
            Create the <strong>owner</strong> account. There are no default passwords: the one-time setup token is printed in the panel log and stored in{" "}
            <code>&lt;data-dir&gt;/setup-token</code>.
          </p>
          {err ? <Notice kind="bad">{err}</Notice> : null}
          <Field label="Setup token" htmlFor="tok">
            <input id="tok" className="input mono" value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" spellCheck={false} required />
          </Field>
          <Field label="Owner username" hint="2-32 characters: letters, digits, _ - ." htmlFor="u">
            <input id="u" className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" required minLength={2} maxLength={32} />
          </Field>
          <Field label="Password" hint="At least 10 characters." htmlFor="p">
            <input id="p" className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" required minLength={10} />
          </Field>
          <Field label="Repeat password" error={mismatch ? "Passwords do not match" : null} htmlFor="p2">
            <input id="p2" className={`input ${mismatch ? "invalid" : ""}`} type="password" value={password2} onChange={(e) => setPassword2(e.target.value)} autoComplete="new-password" required />
          </Field>
          <Button variant="primary" type="submit" busy={busy} disabled={mismatch}>
            Create owner account
          </Button>
        </div>
      </form>
    </div>
  );
}

export function LoginPage({ mfa, onDone }: { mfa: boolean; onDone: () => void }) {
  const [step, setStep] = useState<"password" | "mfa">(mfa ? "mfa" : "password");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [useRecovery, setUseRecovery] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    try {
      if (step === "password") {
        const r = await post<{ mfa_required: boolean; csrf: string | null }>("/auth/login", { username, password });
        if (r.mfa_required) {
          setStep("mfa");
          setPassword("");
        } else {
          setCsrf(r.csrf);
          onDone();
        }
      } else {
        const r = await post<{ csrf: string }>("/auth/2fa", useRecovery ? { recovery_code: code } : { code });
        setCsrf(r.csrf);
        onDone();
      }
    } catch (e: any) {
      setErr(e.message);
      if (e.status === 401 && step === "mfa" && e.code === "unauthorized") setStep("password");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="auth-wrap">
      <form className="card auth-card" onSubmit={submit}>
        <div className="card-body stack">
          <Brand sub={step === "password" ? "Sign in to manage your servers" : "Two-factor authentication"} />
          {err ? <Notice kind="bad">{err}</Notice> : null}
          {step === "password" ? (
            <>
              <Field label="Username" htmlFor="u">
                <input id="u" className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" required autoFocus />
              </Field>
              <Field label="Password" htmlFor="p">
                <input id="p" className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="current-password" required />
              </Field>
            </>
          ) : (
            <>
              <Field label={useRecovery ? "Recovery code" : "6-digit code from your authenticator app"} htmlFor="c">
                <input
                  id="c"
                  className="input mono"
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                  inputMode={useRecovery ? "text" : "numeric"}
                  autoComplete="one-time-code"
                  required
                  autoFocus
                  maxLength={useRecovery ? 20 : 7}
                />
              </Field>
              <button type="button" className="btn ghost sm" onClick={() => setUseRecovery(!useRecovery)}>
                {useRecovery ? "Use an authenticator code instead" : "Use a recovery code instead"}
              </button>
            </>
          )}
          <Button variant="primary" type="submit" busy={busy}>
            {step === "password" ? "Sign in" : "Verify"}
          </Button>
        </div>
      </form>
    </div>
  );
}
