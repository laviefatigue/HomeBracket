# HomeBracket

**HomeBracket is an accountless, privacy-first local tournament runner for holiday board game nights, kitchen tables, and local cardshops** — pair, report and crown a winner from one laptop, one TV and everyone's phones. It compiles into a single Rust + SQLite + 2.5D Comic-Pop binary with zero sign-ups, zero tracking and zero outbound calls.

> **Origin:** we were hosting a holiday board game tournament and lost the whiteboard — so instead of scrambling for dry-erase markers, we built a self-contained single-binary bracket app you cast to the living-room (or shop) TV while everyone joins and reports scores from their phones.

## Visual Showcase

![HomeBracket Live Demo Walkthrough](docs/images/demo-walkthrough.webp)

*Lobby Check-In → Walk-In → Live Phone Preview → Shuffle & Start → Live SSE Match Notification → Dual-Confirm → Dispute Override → Champion.*

![Holiday Knockout — 8-Player Symmetrical Arena Bracket](docs/images/holiday-knockout-arena.png)

*Holiday Knockout — LIVE 8-player Single Elimination in the symmetrical Arena bracket.*

| | |
|---|---|
| ![Lobby Check-In QR Wall](docs/images/lobby-checkin.png) | ![Live Bracket + Match Inspector](docs/images/live-bracket-inspector.png) |
| **Lobby Check-In QR Wall** | **Live Bracket + Match Inspector** |
| ![Dark Tavern TV Display](docs/images/dark-tavern-tv.png) | ![Mobile Pass Match Notification](docs/images/mobile-pass-notification.png) |
| **Dark Tavern TV Display** | **Mobile Pass Match Notification** |

## How Game Night Flows

One laptop behind the counter, one TV on the wall, phones in players' hands:

1. **Open HomeBracket on the shop laptop (`/`)** — a full-viewport app (slim left Event Rail, one-row Top Workspace Bar, full-bleed Main Stage). Create the event and watch players check in live on the Lobby's giant scannable **Join QR** wall, then hit **Shuffle & Start Round 1** and the comic-pop deal scatters players across Round 1 tables.
2. **Resolve disputes from the bracket itself.** Click any match card to open the **Match Inspector** — pairings, results and organizer overrides live where the match lives. No separate admin CRUD table, no "Pin to TV" button.
3. **Cast it in one click.** **Present** collapses the sidebar and organizer chrome on the current tab for a clean cast (**Esc** to exit). **TV Tab** pops out `/t/:id/display`, a chrome-free live-synced window for a second monitor or a separate cast tab — organizer controls stay private on the laptop.
4. **Players just scan.** Join QR → enter a display name → their pass stays player-only (**My Match** + live **Standings**, zero organizer clutter) and lights up with live **Match Notifications** showing their Table # and opponent → play → tap **dual-confirm**.
5. **After the event.** Past tournaments are organizer-only, with clean CSV export and 1-click **Run Again** (fresh id, empty roster, fresh credentials, zero carry-over).

### The details that make game night work

- **One binary, full stop.** The web shell is embedded at compile time, so `homebracket` serves the API, SQLite (WAL) and the whole UI by itself — no database server, no cloud account, no external CDN, no separate static folder to deploy. (`--web-dist` / `HB_WEB_DIST` can still override the embedded shell at runtime.)
- **Built for the counter.** A Lobby QR wall that fills in live, one-tap **Present** casting, a **TV Tab** pop-out for the wall screen, mobile passes with dual-confirm results, and a 5-minute single-use Recovery QR for dead-phone rescues.
- **Local by default.** LAN Mode works on venue Wi-Fi with zero internet; Tunnel Mode gives a permanent HTTPS address with zero port forwarding.
- **Dual-confirm results** — both players confirm independently; a mismatch becomes **Disputed** and only an organizer override can resolve it (audited, from the Match Inspector).
- **Live Match Notifications** — the moment pairings land, every checked-in player's pass lights up with their Table # and opponent over SSE. No refresh, ever.
- **5-minute single-use Recovery QR** — GET is non-consuming (safe against link previewers); redeeming revokes the participant's old sessions and issues a fresh pass.
- **Live Player Ops** — assign/swap BYE, swap unplayed seats, drop/re-enter, late join, rename, dispute override, issue Recovery QR, counter check-in — each applied in one SQLite transaction, pushed over SSE and recorded in the immutable audit log.
- **Local Regulars** — organizer-curated display-alias attendance tally, merge, export and **1-click Forget / Anonymize**. No cookie, token, IP, device or browser signal is ever attached to it. Default 90 days of inactivity then automatic anonymization (organizer-configurable).
- **Saved presets + 1-click Run Again** — next week's event from this week's setup.
- **Leave / Clear Pass** and **End tournament** — the first destroys that pass; End tournament atomically purges all participant sessions and recovery tokens for the event.

## 60-Second Local Demo

Try the whole product loop without touching any database file on disk or creating an account.

**Option A — Prebuilt binary (no Rust/Node required).** Download the latest release for your OS from
[GitHub Releases](https://github.com/laviefatigue/HomeBracket/releases) and run:

```bash
# macOS / Linux
./homebracket --demo
```

Windows PowerShell: `.\homebracket.exe --demo`.

**Option B — Docker (from a fresh clone):**

```bash
git clone https://github.com/laviefatigue/HomeBracket.git
cd HomeBracket
docker build -t homebracket:local .
docker run --rm -p 8080:8080 -e HB_DEMO_MODE=true homebracket:local
```

**Option C — From source:** after building below, run `./target/release/homebracket --demo`
(`.\target\release\homebracket.exe --demo` on Windows).

Open **http://localhost:8080/**. Demo Mode is strictly opt-in and **OFF by default in production**.

Demo Mode **ALWAYS** runs on an ephemeral in-memory SQLite database and ignores any configured
database path — `--db`, `HB_DB_PATH` and `HB_DATA_DIR` (including the Docker image's default
`HB_DB_PATH=/data/homebracket.db`) are never opened, created or modified. Switching demo mode on
against an existing production volume therefore cannot read, wipe or otherwise touch existing
data on disk; a warning is logged when an explicit path is ignored.

- **Pre-seeded** on a throwaway, in-memory SQLite database: **Friday Night Swiss** (LOBBY with 5 checked-in players), **Holiday Knockout** (LIVE 8-player Single Elimination in the symmetrical Arena bracket), **Store Championship** (LIVE Round 2 with all 5 match states — OPEN, PENDING_CONFIRM, DISPUTED, CONFIRMED, BYE), and **Summer Showdown** (a finished PAST event with a champion).
- **`+ Simulate Walk-In`** mints a real participant (Kofi) that pops in live on the Lobby Check-In wall.
- **`Simulate Player Reports`** drives real dual-confirm submissions and a live dispute for you.
- **`Live Phone Preview`** docks a real `390×844` player-pass iframe beside the bracket, live over SSE — pick a player or show the Fresh Join Screen.
- **`Reset Data`** atomically rebuilds a fresh seeded in-memory database and swaps it in on one click (a failed reseed leaves the current demo untouched); concurrent resets are serialized, and the in-memory database is discarded when the process exits.

## Quick Start (Production Self-Host)

### Single binary (from source)

Prerequisites: Rust (edition 2024; the current lockfile needs **rustc ≥ 1.89** because of
`image`/`uuid` pins — the reference toolchain is 1.99.1), Node 22 + npm, and a C compiler
(`rusqlite` compiles bundled SQLite from C):

- **macOS:** `xcode-select --install`
- **Linux (Debian/Ubuntu):** `sudo apt install build-essential`
- **Windows:** Visual Studio Build Tools with **"Desktop development with C++"**

```bash
git clone https://github.com/laviefatigue/HomeBracket.git
cd HomeBracket
npm --prefix web ci
npm --prefix web run build
cargo build --release --bin homebracket
```

Build the web shell **before** `cargo build`: the release binary embeds `web/dist` at compile
time (`crates/hb-server/build.rs`) and then runs standalone — copy the one file
`target/release/homebracket` (`target\release\homebracket.exe` on Windows) anywhere and it
just works. `homebracket --help` prints every flag and env var.

- Open **http://localhost:8080/** and tap **Unlock Organizer** to sign in with the passcode
  (`/admin` opens the same prompt).
- First run with no stored passcode and no `HB_ADMIN_PASSCODE`: HomeBracket generates a random
  16-character passcode, stores only its Argon2id hash, and prints it **once** to stdout
  (`HomeBracket first run - organizer passcode: …`). Write it down; it is never shown again.
- Create the event, put the Lobby QR wall on the laptop, cast with **Present** or the
  **TV Tab**, and let players scan the **Join QR**.
- Data lives in `./data/homebracket.db` (plus `-wal`/`-shm` files; the `data/` directory is
  created automatically) unless you pass `--db` or set `HB_DB_PATH` / `HB_DATA_DIR`. A
  database inside the static web root is refused.
- With `PUBLIC_URL` unset, QRs encode the best non-loopback LAN IPv4 of this machine and the
  bind port — phones on the same Wi-Fi scan and play.
- To serve a different shell than the embedded one, pass `--web-dist <dir>` or set
  `HB_WEB_DIST` (the runtime override wins).

### Dev mode

```bash
# Terminal 1 - API + embedded shell on 127.0.0.1:8787
cargo run --bin homebracket -- --addr 127.0.0.1:8787 --db ./dev-data/dev-homebracket.db

# Terminal 2 - Vite dev server, proxies /api to http://127.0.0.1:8787 (web/vite.config.ts)
npm --prefix web run dev
```

Open **http://localhost:5173**. The CSRF origin guard accepts the Vite proxy because the `Host`
header matches the request origin, so cookies and mutations work in dev exactly as in
production.

### Docker

```bash
docker build -t homebracket:local .
docker run -d --name homebracket \
  -p 8080:8080 \
  -v homebracket-data:/data \
  -e HB_ADMIN_PASSCODE='use-a-long-unique-passcode' \
  homebracket:local
```

Or with Docker Compose — the same service, built from [compose.yaml](compose.yaml):

```bash
PORT=8787 HB_ADMIN_PASSCODE='use-a-long-unique-passcode' docker compose up -d --build
docker compose logs -f homebracket   # first-run passcode if HB_ADMIN_PASSCODE is unset
```

`compose.yaml` publishes `${PORT:-8080}` on both sides, keeps state on the named volume
`homebracket-data` (`/data`), runs read-only with a `/tmp` tmpfs, and forwards `PORT`,
`HB_ADMIN_PASSCODE`, `HB_PUBLIC_URL` (optional) and `HB_TRUST_FORWARDED_PROTO` (put secrets in a
local `.env` rather than shell history). It also carries a commented, opt-in `cloudflared`
service under `profiles: ["tunnel"]` — see [docs/cloudflare-tunnel.md](docs/cloudflare-tunnel.md).
`docker compose down` stops the stack without deleting the volume.

- The image's web shell is **embedded in the binary**: the Docker build compiles `web/dist`
  into `homebracket` before packaging, so the runtime image carries no `web/dist` and sets no
  `HB_WEB_DIST`.
- Image defaults: `HB_BIND_ADDR=0.0.0.0:8080`, `HB_DB_PATH=/data/homebracket.db`; port
  `8080`; volume `/data`.
- **Any port, one variable:** `docker run -e PORT=8787 -p 8787:8787 homebracket:local` works
  with no other changes — `PORT` overrides the port of the bind address (the `HB_BIND_ADDR`
  host part is kept), and the built-in `HEALTHCHECK` follows `$PORT` automatically.
- Runs as non-root **`homebracket` (uid/gid 10001)**; the only writable path it needs is
  `/data`. A named volume gets the right ownership automatically; a host bind mount needs
  `chown 10001:10001` (or `icacls` on Windows).
- `HEALTHCHECK` polls `/api/health` with `curl` every 30 s.
- First-run passcode: `docker logs homebracket` (or pass `HB_ADMIN_PASSCODE` as above).
- Hardening: the root filesystem can be read-only since state lives in `/data` — add
  `--read-only --tmpfs /tmp`.
- For Tunnel Mode publish to loopback only (`-p 127.0.0.1:8080:8080`) and run `cloudflared` on
  the host; if you override `HB_BIND_ADDR`'s port directly (instead of `PORT`), also override
  the container's `HEALTHCHECK` (`--health-cmd`).
- Want the hosted demo instead of a persistent event? Run the image with
  `-e HB_DEMO_MODE=true` and drop the volume — Demo Mode ignores the image's
  `HB_DB_PATH=/data/homebracket.db`, runs strictly in memory, and never touches the volume — see
  [60-Second Local Demo](#60-second-local-demo).

### Backup, Restore & Upgrades

SQLite runs in **WAL mode**, so state is the database plus its sidecars: `homebracket.db`,
`homebracket.db-wal` and `homebracket.db-shm` (in `./data/`, or on the `/data` volume in
Docker). Copy only the `.db` file and recent commits can be missing — back up consistently:

```bash
# Option A — stop HomeBracket, then copy the whole data directory (or the Docker volume files)
docker compose down    # or: docker stop homebracket / stop the binary
cp -r data "homebracket-backup-$(date +%F)"   # PowerShell: Copy-Item data .\homebracket-backup

# Option B — hot, consistent backup while HomeBracket keeps running (sqlite3 CLI)
sqlite3 ./data/homebracket.db ".backup './homebracket-backup.db'"
```

For Docker, the data lives on the `homebracket-data` named volume; stop the container and copy
the volume's `homebracket.db` (plus sidecars), or use Option B against `/data/homebracket.db`.
Restore by stopping HomeBracket, putting the backup files back (or replacing `./data/`), and
starting again. If you restore a lone `.db` file, delete any stale `-wal`/`-shm` beside it first.

**Upgrades** are in place: stop the old process, replace the binary (or rebuild the image with
`docker build -t homebracket:local .` / `docker compose up -d --build`) and start normally.
Embedded SQLite migrations run automatically on boot — take a backup before upgrading.

### Put it on HTTPS with zero port forwarding

A Cloudflare Tunnel gives a permanent custom-domain HTTPS address while HomeBracket keeps
listening on `127.0.0.1:8080` — no router changes, no public IP exposure, no inbound firewall
rule. Step-by-step paths for a 60-second Quick Tunnel and a permanent custom domain, plus SSE
and troubleshooting notes: **[docs/cloudflare-tunnel.md](docs/cloudflare-tunnel.md)**.

### Game-Night Network & TV Casting

**Casting to the TV (two easy ways):**

- **HDMI / Extended Display:** click **TV Tab** (`/t/:id/display`), drag that window to the TV
  screen, and hit `F11`. Organizer controls stay private on the laptop.
- **Wireless Cast (Chromecast / AirPlay / Edge or Chrome "Cast tab"):** click **Present** to
  collapse all sidebar and organizer chrome on the current tab (`Esc` to exit).

**Phones on venue Wi-Fi — firewall & guest Wi-Fi gotchas:**

- Allow inbound TCP `8080` (or your `PORT`) so phones can reach the laptop:
  **Windows Defender Firewall** (allow on Private networks), **macOS Firewall** (allow incoming
  connections for `homebracket`), or `ufw allow 8080/tcp` on Linux.
- Avoid **Guest Wi-Fi** with AP / client isolation — phones cannot reach the laptop on isolated
  guest SSIDs. Use the same private LAN Wi-Fi, or use
  [Cloudflare Tunnel](docs/cloudflare-tunnel.md) when venue Wi-Fi blocks local traffic.

## Surfaces

| Route | Surface | Who |
|---|---|---|
| `/` | HomeBracket workspace — organizer desk and public live bracket in one full-viewport app | Everyone (organizer actions unlock with the passcode) |
| `/t/:id` | The workspace focused on one event — Lobby QR wall, live bracket, Match Inspector | Everyone in the shop |
| `/t/:id/display` | **TV Tab** pop-out — chrome-free full-bleed cast view of one event | Shop TV / second monitor |
| `/join` | Permanent front-counter QR target — lists live joinable events | Players |
| `/t/:id/join` | Mobile Participant Pass — cookie disclosure, live Match Notifications (Table # + opponent), dual-confirm | Players |
| `/admin` | The same workspace, opening on the **Unlock Organizer** prompt (not a separate CRUD table) | Organizer (passcode) |
| `/tv` | Optional API-pinned TV stage (for day-to-day casting, use **Present** or **TV Tab** `/t/:id/display`) | Shop TV (optional) |
| `/r/:code` | Recovery QR confirmation — GET renders a button and never burns the code | One player, once |
| `/privacy` | Same-origin Art. 13 privacy notice, controller name from settings | Everyone |
| `/api/health` | Unauthenticated health check: `{"status":"OK","version":"0.1.0","schema_version":1}` | Ops / Docker |

## Configuration

Precedence is **CLI flag > environment variable > default** — CLI flags win over environment
variables everywhere, including `--public-url` over `HB_PUBLIC_URL` / `PUBLIC_URL`
(`crates/hb-server/src/config.rs`). One special composition rule:

- `PORT` is honored whenever `--addr`/`--bind` is **not** given — it overrides only the port
  of the `HB_BIND_ADDR`-or-default host, so it composes with `HB_BIND_ADDR` instead of losing
  to it.

Unknown CLI flags are refused; an invalid bind address, public URL, boolean or passcode fails
startup with an error on stderr.

### CLI flags

| Flag | Value | Notes |
|---|---|---|
| `--addr <ip:port>` | Socket address, e.g. `127.0.0.1:8080` | Alias: `--bind`. Must parse as `ip:port` — hostnames like `localhost` are rejected. When absent: `HB_BIND_ADDR` (default `0.0.0.0:8080`) supplies the host and `PORT` overrides only the port. |
| `--db <path>` | SQLite database file | Env: `HB_DB_PATH`, then `HB_DATA_DIR` (`<dir>/homebracket.db`). Default `./data/homebracket.db`; the parent directory is created automatically. Never allowed inside the static web root. |
| `--web-dist <dir>` | Static web shell directory | Env: `HB_WEB_DIST`. Default: the shell embedded at compile time — the binary runs standalone. |
| `--public-url <url>` | Absolute origin for QRs, e.g. `https://bracket.example.com` | Overrides `HB_PUBLIC_URL`, then `PUBLIC_URL`, when given. Must start with `http://` or `https://` and carry no path (a trailing `/` is trimmed). |
| `--demo` | — | Opt into disposable **Demo Mode**: seeds the four demo events on an ephemeral in-memory SQLite DB. Always served strictly in memory and ignores `--db` / `HB_DB_PATH` / `HB_DATA_DIR` (a warning is logged when one is set), so existing data on disk is never opened or modified. Off by default and strictly opt-in; overrides `HB_DEMO_MODE`. |
| `--help`, `-h` | — | Prints usage text to stdout and exits 0. |

### Environment variables

| Variable | Meaning | Default / unset behaviour |
|---|---|---|
| `HB_BIND_ADDR` | Bind address `ip:port` | `0.0.0.0:8080` |
| `PORT` | Overrides **only the port** of the bind address (`HB_BIND_ADDR` or the default) | Ignored when `--addr`/`--bind` is given |
| `HB_DB_PATH` | SQLite database file path (ignored in Demo Mode) | — |
| `HB_DATA_DIR` | Directory containing `homebracket.db` (ignored in Demo Mode) | Used only when `HB_DB_PATH` is unset; else `./data/homebracket.db` (auto-created) |
| `HB_WEB_DIST` | Static web shell directory (runtime override) | The shell embedded at compile time |
| `HB_PUBLIC_URL`, `PUBLIC_URL` | Public origin for QR codes and the default `Secure` decision (origin only, no path) | **Unset → LAN Mode**: best non-loopback IPv4 + bind port, else `http://127.0.0.1:<bind-port>` |
| `HB_ADMIN_PASSCODE` | Organizer passcode, 8–128 printable characters (incl. space); validated at startup. When set, it is checked against the stored Argon2id hash **on every start**: unchanged → stored hash and existing admin sessions stay intact; changed (or first run) → the new value is hashed and stored and existing admin sessions are revoked (overrides a forgotten passcode) | Unset → existing stored passcode is kept; if none exists, a random 16-char CSPRNG passcode is generated and printed to stdout once |
| `HB_DEMO_MODE` | `true/false` (also `1/0`, `yes/no`, case-insensitive) — opt into disposable Demo Mode | Unset / `false` → production. Demo Mode is strictly opt-in and OFF by default; `--demo` turns it on regardless of this variable. In Demo Mode the server ALWAYS runs on an ephemeral in-memory DB and ignores `HB_DB_PATH` / `HB_DATA_DIR` / `--db`, so existing disk data is never touched |
| `HB_COOKIE_SECURE` | `true/false` (also `1/0`, `yes/no`, case-insensitive) — forces the cookie `Secure` flag | Unset → automatic decision (see below) |
| `HB_TRUST_FORWARDED_PROTO` | `true/false` (`1/0`, `yes/no`) — trust `X-Forwarded-Proto: https` from a proxy | `false` |
| `HB_MAX_SSE` | Global SSE connection cap, clamped to `1..=4096` | `256` |
| `RUST_LOG` | `tracing` filter (e.g. `info`, `debug`) | `info` |

Notes on what is **not** configurable: the SSE ping cadence and the per-event/per-session SSE
caps are compile-time constants (`SSE_PING_INTERVAL_MS = 15_000`,
`SSE_PER_TOURNAMENT_MAX = 128`, `SSE_PER_SESSION_MAX = 2`); only the global cap is tunable
(`HB_MAX_SSE`, above). There is no `HB_LOG` variable — use `RUST_LOG`.
`HB_PUBLIC_URL` wins over `PUBLIC_URL`; a `HB_ADMIN_PASSCODE` that is too short or contains
non-printable characters aborts startup.

### Cookie `Secure` precedence (verified in `crates/hb-server/src/config.rs`)

1. `HB_COOKIE_SECURE` if set — always wins;
2. else `X-Forwarded-Proto: https` when `HB_TRUST_FORWARDED_PROTO=true`;
3. else `PUBLIC_URL` / `HB_PUBLIC_URL` starting with `https://`;
4. else `false` (plain LAN HTTP).

HomeBracket never terminates TLS itself. Cookies are one-per-tournament
(`hb_p_<tournament-id>`) plus the organizer's `hb_admin`: `HttpOnly; SameSite=Lax; Path=/;
Max-Age=43200` (12 h absolute), host-only, with `Secure` per the rule above. No cookie is ever
set on a GET; raw tokens never appear in JSON, SSE, logs, exports or audits.

### Runtime constants worth knowing

| Constant | Value |
|---|---|
| Session TTL (participant + admin cookies) | 12 h (43,200 s) |
| Recovery QR / counter-pass TTL | 5 min (300 s), single-use |
| SSE keepalive ping | every 15 s |
| SSE connection caps | 256 global (`HB_MAX_SSE`, clamped 1..=4096) · 128 per event · 2 per session |
| JSON body limit | 16 KB |
| Admin login backoff | 30 s doubling to a 5 min cap (identity-free, in-memory) |
| Passcode hashing | Argon2id (PHC string stored; constant-time verification) |

## Privacy & Security by design

- **Zero accounts, zero PII.** No emails, phone numbers, passwords or legal identities are ever
  requested or stored for players. A display name is a chosen handle — pseudonymous by design.
- **Zero third-party requests.** Fonts ship inside the bundle (`@fontsource`); no CDN, no
  analytics, no trackers, no external images. CSP is `default-src 'self'; script-src 'self'`,
  with `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
  `X-Frame-Options: DENY`. No CORS.
- **Zero browser-storage identity.** Runtime code uses no `localStorage`, `sessionStorage`,
  `indexedDB`, Service Worker or `document.cookie`. The single first-party session cookie is
  disclosed in plain English on the join screen **before** you submit — and a browser that
  blocks cookies gets a plain explanation, never a fallback identifier.
- **Zero IP / fingerprint collection.** The server never reads or logs `X-Forwarded-For`,
  `User-Agent` or request IPs; rate limits are identity-free in-memory buckets; there is no
  access log, no telemetry and no outbound HTTP client.
- **Credentials are purged at the end.** **End tournament** deletes every participant session
  and recovery token in the same transaction that completes the event (and clears cookies with
  `Max-Age=0`); old passes stop working immediately. **Leave / Clear Pass** and recovery
  rotation revoke credentials earlier. SQLite runs `secure_delete=ON`, with a WAL checkpoint on
  shutdown.
- **Local Regulars stay local.** Attendance is an organizer-curated alias tally in the shop's
  own SQLite — no cookie, device or browser link, no fields beyond the alias and counts. It is
  never used to identify anyone, is **anonymized after 90 days of inactivity by default**
  (7/30/90/180/365 configurable), and **1-click Forget / Anonymize** replaces the alias with
  `Anonymous Player #N` across Regulars and linked rosters. Completed event records default to
  365 days (organizer-configurable), or immediate delete.
- **Your data stays on your machine.** The SQLite file lives on the shop PC. LAN Mode never
  needs the internet; in an optional Cloudflare Tunnel, Cloudflare's edge carries the TLS
  connection and edge metadata outside the app, which HomeBracket never sees, reads or stores.
- **Verify it yourself.** The privacy and security guarantees are enforced by the Rust
  `privacy` / `security` test suites and the web scans in
  `web/src/__tests__/no-browser-storage.test.ts` and
  `web/src/__tests__/no-external-urls.test.ts`.

## Architecture at a glance

```
crates/
  hb-core/                 Pure domain: DTOs, validation, pairing engines, standings (no I/O, clock, RNG, SQL)
  hb-store/                SQLite (bundled, WAL, secure_delete) + migrations + security/regulars ops
  hb-server/               axum routes, cookie auth, CSRF origin guard, SSE, local SVG QR, embedded-shell SPA serving
web/                       React 19 + Vite + TypeScript 2.5D Comic-Pop shell -> web/dist
contracts/                 JSON contract fixtures shared by the Rust API and the web client
e2e/                       Full-stack + Demo Mode Playwright runners (homebracket-e2e.mjs, demo-e2e.mjs)
docs/                      images/ + cloudflare-tunnel.md (zero-port-forwarding HTTPS guide)
Dockerfile                 multi-stage build -> non-root runtime image with the shell embedded
compose.yaml               Docker Compose: read-only service + optional `cloudflared` tunnel profile
.github/workflows/         GitHub Actions CI
README.md, LICENSE
```

Dependency direction is strictly `hb-server → hb-store → hb-core`; the server binary is
`hb-server`'s `homebracket` target. SQLite is compiled in (`rusqlite` feature `bundled`) and
the built web shell is embedded by `crates/hb-server/build.rs`, so there is no system library
to install and no static folder to deploy.

## Checks

```bash
cargo test --workspace                 # domain, store, API, security, privacy suites
npm --prefix web test                  # Vitest unit/privacy/storage/URL scans
npx --prefix web playwright install chromium   # one-time browser download for fresh clones
node e2e/homebracket-e2e.mjs           # full-stack Playwright run against the release binary
node e2e/demo-e2e.mjs                  # Demo Mode E2E (add --capture to regenerate docs/images)
```

Optionally `cargo build --locked` and `npm --prefix web ci` for reproducible dependency checks.
Both E2E runners spawn `target/release/homebracket`, so build the release binary first.

## License

Released under the [MIT License](LICENSE).
