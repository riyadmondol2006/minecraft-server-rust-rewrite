import { useState } from "react";
import { del, fmtAgo, get, patch, post, put } from "../api";
import { useSession } from "../App";
import { Badge, Button, Card, Confirm, Empty, Field, Modal, Notice, useAction, useLoad } from "../components/ui";

const ROLES = ["owner", "admin", "operator", "viewer"] as const;
const ROLE_HELP: Record<string, string> = {
  owner: "Everything, including managing other owners and admins.",
  admin: "All instances; create/delete instances, settings, files, users (except owners/admins).",
  operator: "Granted instances only: console, start/stop, players, backups, pre-generation.",
  viewer: "Granted instances only: read-only status, console output, logs and metrics.",
};

export function UsersPage() {
  const s = useSession();
  const [users, reload, err] = useLoad<any[]>(() => get("/users"), []);
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<any>(null);
  const [access, setAccess] = useState<any>(null);
  const [remove, setRemove] = useState<any>(null);
  const { busy, run } = useAction();
  if (!s.isAdmin) return <div className="page"><Notice kind="warn">Admins only.</Notice></div>;
  const canManage = (role: string) => s.me.user.role === "owner" || (role !== "owner" && role !== "admin");
  return (
    <div className="page">
      <div className="page-head">
        <div className="grow">
          <h1>Users &amp; access</h1>
          <div className="sub">Roles: owner › admin › operator › viewer. Operators and viewers only see the instances they are granted.</div>
        </div>
        <Button variant="primary" onClick={() => setCreating(true)}>
          Add user
        </Button>
      </div>
      {err ? <Notice kind="bad">{err}</Notice> : null}
      <Card pad={false}>
        {users?.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>User</th>
                  <th>Role</th>
                  <th>2FA</th>
                  <th>Instance access</th>
                  <th>Last seen</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {users.map((u) => (
                  <tr key={u.id}>
                    <td>
                      <strong>{u.username}</strong> {u.id === s.me.user.id ? <Badge>you</Badge> : null} {u.disabled ? <Badge kind="bad">disabled</Badge> : null}
                      {u.locked_until ? <Badge kind="warn">locked</Badge> : null}
                    </td>
                    <td>
                      <Badge kind={u.role === "owner" ? "accent" : u.role === "admin" ? "info" : ""}>{u.role}</Badge>
                    </td>
                    <td>{u.totp_enabled ? <Badge kind="ok">on</Badge> : <Badge kind="warn">off</Badge>}</td>
                    <td className="small">
                      {u.role === "owner" || u.role === "admin" ? <span className="muted">all instances</span> : u.access.length ? u.access.map((a: any) => `${a.instance_id} (${a.role})`).join(", ") : <span className="muted">none</span>}
                    </td>
                    <td className="small">{fmtAgo(u.last_seen)}</td>
                    <td className="actions">
                      {canManage(u.role) || u.id === s.me.user.id ? (
                        <div className="row end" style={{ gap: 4 }}>
                          {u.role === "operator" || u.role === "viewer" ? (
                            <Button size="sm" variant="ghost" onClick={() => setAccess(u)}>
                              Access
                            </Button>
                          ) : null}
                          <Button size="sm" variant="ghost" onClick={() => setEditing(u)}>
                            Edit
                          </Button>
                          {u.id !== s.me.user.id ? (
                            <Button size="sm" variant="ghost" onClick={() => setRemove(u)}>
                              Delete
                            </Button>
                          ) : null}
                        </div>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <Empty title="Loading users…" />
        )}
      </Card>
      <div className="grid cols-4" style={{ marginTop: 14 }}>
        {ROLES.map((r) => (
          <Card key={r} title={r}>
            <div className="small muted">{ROLE_HELP[r]}</div>
          </Card>
        ))}
      </div>
      {creating ? <UserModal onClose={() => setCreating(false)} onDone={reload} /> : null}
      {editing ? <UserModal user={editing} onClose={() => setEditing(null)} onDone={reload} /> : null}
      {access ? <AccessModal user={access} onClose={() => setAccess(null)} onDone={reload} /> : null}
      {remove ? (
        <Confirm
          title={`Delete ${remove.username}?`}
          danger
          typeToConfirm={remove.username}
          confirmLabel="Delete user"
          onClose={() => setRemove(null)}
          onConfirm={async () => (await run(() => del(`/users/${remove.id}`), "User deleted")) && reload()}
        />
      ) : null}
      {busy ? null : null}
    </div>
  );
}

function UserModal({ user, onClose, onDone }: { user?: any; onClose: () => void; onDone: () => void }) {
  const s = useSession();
  const [username, setUsername] = useState(user?.username ?? "");
  const [password, setPassword] = useState("");
  const [role, setRole] = useState(user?.role ?? "viewer");
  const [disabled, setDisabled] = useState(!!user?.disabled);
  const { busy, run } = useAction();
  const roles = ROLES.filter((r) => s.me.user.role === "owner" || (r !== "owner" && r !== "admin"));
  const self = user?.id === s.me.user.id;
  return (
    <Modal
      title={user ? `Edit ${user.username}` : "Add user"}
      onClose={onClose}
      footer={
        <>
          {user && !self ? (
            <>
              <Button variant="ghost" busy={busy} onClick={() => run(() => post(`/users/${user.id}/reset-2fa`), "2FA reset; sessions revoked")}>
                Reset 2FA
              </Button>
              <Button variant="ghost" busy={busy} onClick={() => run(() => del(`/users/${user.id}/sessions`), "Sessions revoked")}>
                Revoke sessions
              </Button>
            </>
          ) : null}
          <span className="spacer" />
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={busy}
            onClick={async () => {
              const r = await run(
                () =>
                  user
                    ? patch(`/users/${user.id}`, { role: self ? undefined : role, disabled: self ? undefined : disabled, password: password || undefined, unlock: user.locked_until ? true : undefined })
                    : post("/users", { username, password, role }),
                "Saved",
              );
              if (r) {
                onDone();
                onClose();
              }
            }}
          >
            Save
          </Button>
        </>
      }
    >
      <div className="stack">
        {!user ? (
          <Field label="Username" hint="2-32 characters: letters, digits, _ - .">
            <input className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="off" />
          </Field>
        ) : null}
        <Field label={user ? "New password (optional)" : "Initial password"} hint="At least 10 characters. Resetting revokes the user's sessions.">
          <input className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" />
        </Field>
        {!self ? (
          <>
            <Field label="Role" hint={ROLE_HELP[role]}>
              <select className="input" value={role} onChange={(e) => setRole(e.target.value)}>
                {roles.map((r) => (
                  <option key={r}>{r}</option>
                ))}
              </select>
            </Field>
            {user ? (
              <label className="check">
                <input type="checkbox" checked={disabled} onChange={(e) => setDisabled(e.target.checked)} /> Disabled (cannot log in; sessions revoked)
              </label>
            ) : null}
          </>
        ) : (
          <div className="muted small">You cannot change your own role or disable yourself.</div>
        )}
      </div>
    </Modal>
  );
}

function AccessModal({ user, onClose, onDone }: { user: any; onClose: () => void; onDone: () => void }) {
  const s = useSession();
  const initial: Record<string, string> = Object.fromEntries(user.access.map((a: any) => [a.instance_id, a.role]));
  const [grants, setGrants] = useState<Record<string, string>>(initial);
  const { busy, run } = useAction();
  return (
    <Modal
      title={`Instance access for ${user.username} (${user.role})`}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            busy={busy}
            onClick={async () => {
              const body: Record<string, string | null> = {};
              for (const i of s.instances) body[i.id] = grants[i.id] || null;
              if (await run(() => put(`/users/${user.id}/access`, body), "Access updated")) {
                onDone();
                onClose();
              }
            }}
          >
            Save
          </Button>
        </>
      }
    >
      <div className="stack">
        <div className="muted small">The effective role is the lower of the user's global role ({user.role}) and the grant.</div>
        {s.instances.map((i) => (
          <div key={i.id} className="row">
            <span style={{ flex: 1 }}>{i.name}</span>
            <select className="input" style={{ width: 160 }} value={grants[i.id] ?? ""} onChange={(e) => setGrants({ ...grants, [i.id]: e.target.value })} aria-label={`Access to ${i.name}`}>
              <option value="">No access</option>
              <option value="viewer">Viewer</option>
              <option value="operator">Operator</option>
            </select>
          </div>
        ))}
      </div>
    </Modal>
  );
}
