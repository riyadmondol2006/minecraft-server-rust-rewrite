# UI click-through (browser) — 2026-11-02

Every page and control was clicked in a real browser (Playwright/Chromium) against a live panel (`--tls off`, 127.0.0.1) supervising
one **mcrs** instance (`ra`, binary from the gameplay build, user's `server.jar` as vanilla data) and one **official Java 26.3** instance (`ja`),
two protocol bots (`mcrs-bench bots`) on each. Widths 1280 px and 390 px, light and dark (`prefers-color-scheme`, theme = auto).
Legend: ✅ works · 🔧 bug found and fixed here · ⚠️ works with a caveat / backend issue · — not applicable.

## Page × control × result

| Page | Control | Result |
|---|---|---|
| Setup / Login | owner setup with token, login, wrong password, logout, login as `viewer1` | ✅ (wrong password: inline error; session survives a panel restart) |
| Overview (host) | CPU/memory/disk/network tiles, range 1h/6h/24h/7d, instance cards, recent alerts | ✅; 🔧 at 390 px the page was 507 px wide (cards did not shrink) |
| New instance | Java + mcrs forms, EULA gate (button disabled until ticked), online-mode switch, create | ✅ both kinds created; 🔧 at 390 px the "Create instance" button no longer touches the edge (cards were wider than the viewport) |
| Instance header | Start, Restart (confirm), Stop, Kill (confirm) | ✅; 🔧 **Restart was lost if the browser navigated away mid-restart** (server stayed stopped), see Fixed #9 |
| Overview (instance) | live TPS/MSPT/CPU/RSS/chunks/net, broadcast message | ✅ ("Message sent"); 🔧 stat captions truncated at 390 px |
| Console | live WebSocket stream, send command, ↑ history, filter, timestamps, TPS-probe toggle, follow | ✅ (`say …` echoed `[Server] …`; `whitelist reload` on Java) |
| Players | online table (heads, health bars), search, sort Name/Health/Session, row select + select-all, bulk bar | ✅ |
| Players | drawer: Overview / Inventory / Ender chest, Give item (mcrs), bulk Heal, bulk Game mode (Creative → rows updated) | ✅; 🔧 Give-item field looked pre-filled (placeholder `minecraft:diamond` in value colour) |
| Players | access lists Allowlist / Operators / Bans / IP bans, add, remove | ✅ mcrs; ⚠️ Java offline-mode allowlist adds a Mojang UUID (bot still refused) — backend, see below |
| Players | Java: online table + drawer | ✅ (ping "not available" is honest) |
| Skins | Auto / On / Off with confirm; effective-state text | ✅ Off → "Inactive (forced off)", On → "Active (forced on)", Auto → "Active because online-mode is off (players would otherwise appear as Steve/Alex)"; Java instance shows the "mcrs only" notice |
| Worlds | create with seed `Hello World` | ✅ seed `-862545276` (= Java `String.hashCode`), world shown as active |
| Worlds | export (download `uiworld.zip`), import (validate report, rename to `imported`), rows | ✅; 🔧 size column wrapped ("1.4 / KiB") |
| Worlds | border/spawn form on mcrs | ✅ honest "not implemented" text, button disabled |
| Pre-generation | start (r=30 → done 3 721 chunks), start r=120, pause, resume, cancel, live progress | ✅; 🔧 **phantom empty task row + React key warning** on every start (see Fixed #3) |
| Backups | back up now (note), verify ("Checksum OK, 5 entries"), restore dialog (type `restore`), retention save | ✅ (restore not executed, download link present) |
| Settings | server.properties edit → "Review changes" diff → Save ("Saved, 1 applied live"); Game rules live toggle; mcrs.toml / Instance & resources / Import-export tabs open | ✅ (mcrs.toml editor and profile import not exercised) |
| Files | list, open `server.properties` in the editor modal | ✅ (upload/rename/delete not clicked) |
| Schedules | new job (command, 6-field cron), invalid cron (toast "invalid cron expression…"), run now ("Job started", `last: ok`), delete (confirm) | ✅ |
| Logs & diagnostics | diagnostic bundle download (`mcrs-diagnostics-ra-….zip`), level filter, pause, filter, file select | ✅ |
| Analytics | ranges 1h/6h/24h/7d/30d/1y, charts incl. mcrs-only metrics | ✅ |
| Performance | disk/memory/tick advisor, report download links | ✅ (read; reports not downloaded) |
| Alerts | list, acknowledge, "unacknowledged only" toggle, sidebar badge | ✅ |
| Users & access | add user (short password rejected, then created), per-instance access grant, role cards | ✅; `viewer1` sees only `ra`, no Start/Stop/Files, `/users` → "Admins only" |
| Account | 2FA setup screen (QR 200 px + secret), wrong code → "code does not match…", API token create (shown once) | ✅; 🔧 the code field had no accessible name (label not linked) |
| Audit log | list with the actions above, "Older" paging button | ✅ |
| Panel settings | require-2FA switch (refused without own 2FA, correct message), webhooks add / test (error shown) / delete | ✅ |
| Benchmarks | result list, result detail (conditions, metrics table) | ✅; 🔧 detail grid did not collapse at 390 px (page 890 px wide) |
| Chrome | theme toggle, mobile hamburger nav, tabs | ✅; 🔧 icons rendered as tiny font glyphs; "Performance" tab was clipped at 1280 px |

Overflow scan: after the fixes `documentElement.scrollWidth == clientWidth` on all 21 routes at 390 px, light and dark.

## Fixed (all in `web/src` unless noted)

1. **Sidebar footer glyphs** (`◐ ☾ ☀ ⏻`) fell back to tiny, mismatched fonts → inline SVG icons (`App.tsx`).
2. **Item picker placeholder** looked like a chosen value → hint text "Search, e.g. diamond", global muted `::placeholder`.
3. **Pregen phantom row**: mcrs sends `pregen/progress` with positional params; the page pushed an id-less task. `pregenTask()` rebuilds the object and ignores non-tasks (`Pregen.tsx`). Proper fix is server-side (request in STATUS.md).
4. **Labels not linked to inputs** (`Field`): auto-wires `id`/`htmlFor` for native `input/select/textarea` children (`components/ui.tsx`) — fixes accessible names (2FA code, token name) and click-to-focus app-wide.
5. **Tabs**: ≥ 721 px they wrap instead of clipping the last tab(s); below, they scroll.
6. **Mobile overflow** (`styles.css`): `.card/.stack/.grid` children `min-width: 0`, card heads wrap, mobile grids use `minmax(0, 1fr)`, `.seg` controls scroll instead of overflowing (and "Auto (recommended)" no longer wraps), Benchmarks split grid collapses (`.bench-split`) and long condition values wrap.
7. **Numeric table cells** no longer wrap ("1.4 KiB").
8. **Stat captions** wrap on narrow screens instead of truncating.
9. **Backend (`crates/mc-panel/src/api/instances.rs`)**: `POST …/restart` and `…/stop` run in a spawned task. Before, closing the tab/navigating right after clicking Restart dropped the request future between *stop* and *start*; the server stayed down with no error (reproduced; after the fix the same click+navigate restarted `ja` with a new pid).

## Backend/other issues found (not fixed here)

- **mc-server `mgmt.rs`**: `mcrs:notification/*` params are positional (see Fixed #3) — request in `docs/STATUS.md`.
- **Java allowlist in offline mode** (live RPC) resolves the name at Mojang → real UUID, offline players still refused — request in `docs/STATUS.md` (`players::offline_uuid` exists).
- Panel log shows two `rpc minecraft:server/status failed: Invalid Request` warnings per Java start (server not ready yet) — noise only.
- Wide tables (Worlds, Players) scroll horizontally at 390 px, so row actions need a swipe; players open their drawer by tapping the name. Not changed.
- Create-world "Create & activate" on a *running* server marks the new world "active" immediately although the server only switches `level-name` on restart. Wording only.
- Kill is a borderless ghost button next to Stop; works, but easy to miss.

## Not clicked

Files upload/rename/delete, backup download and an actual restore, mcrs.toml editing and profile import, 2FA *enable* + 2FA login (covered by REST in `A-server-control.md`), pregen on Java (feature hidden), Discord-format webhook delivery.

## Screenshots

`docs/screenshots/ui-*.png`: `ui-overview-1280`, `ui-players-bulk`, `ui-skins-3way`, `ui-gamerules`, `ui-analytics`, `ui-2fa-setup`, `ui-create-390` (light), `ui-players-dark-390`.
