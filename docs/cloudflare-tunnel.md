# Running HomeBracket on a Cloudflare Tunnel

A friendly, copy-paste guide for Local Game Shops and kitchen-table organizers who want a
stable HTTPS link for players' phones and the shop TV **without port forwarding, without router
config, and without exposing a public IP**.

`cloudflared` makes an **outbound-only** connection from the machine running HomeBracket to
Cloudflare's edge. Cloudflare gives you an HTTPS address on the public internet; requests are
tunnelled back to HomeBracket listening on loopback (`127.0.0.1:8080`). Nothing on your router
has to change and no inbound firewall port has to be opened.

> HomeBracket itself never terminates TLS and never makes outbound network calls. It simply
> serves HTTP on `127.0.0.1:8080`; `cloudflared` is the only piece that talks to the internet.

---

## LAN Mode vs Cloudflare Tunnel Mode

HomeBracket has two deployment modes, and the only switch is `PUBLIC_URL` (or its alias
`HB_PUBLIC_URL`):

| | **LAN Mode** | **Cloudflare Tunnel Mode** |
|---|---|---|
| `PUBLIC_URL` | unset | `https://<your-hostname>` (e.g. `https://bracket.example.com`) |
| Bind address | default `0.0.0.0:8080` (`--addr` / `HB_BIND_ADDR`) | `--addr 127.0.0.1:8080` (loopback only) |
| QR base URL | best non-loopback LAN IPv4 + bind port, e.g. `http://192.168.1.42:8080` (RFC1918 ranges preferred over link-local/other; falls back to `http://127.0.0.1:<port>` if no LAN address exists) | the `PUBLIC_URL` origin, e.g. `https://bracket.example.com` |
| Who can join | devices on the same Wi-Fi/LAN | anyone with the link, from anywhere |
| Session cookie | `Secure` **off** (plain HTTP, trusted venue LAN) | `Secure` **on** automatically (HTTPS origin) |
| Router / firewall | LAN must reach the machine on the bind port | no port forwarding, no router config, no public IP, no inbound firewall rule |
| Best for | game night on one venue Wi-Fi | permanent counter QR, multi-room shops, remote players, phones on cellular |

### How the QR base is chosen (exact)

QR codes (join, per-event join, TV) are generated locally as SVG and encode:

1. `--public-url` if given (absolute origin, no trailing slash);
2. otherwise `HB_PUBLIC_URL` if set, else `PUBLIC_URL` if set;
3. otherwise the best non-loopback LAN IPv4 address discovered from local interfaces, with the
   port from the bind address;
4. otherwise `http://127.0.0.1:<bind-port>`.

So in Tunnel Mode the printed QR points at `https://bracket.example.com/join`; in LAN Mode it
points at `http://192.168.x.x:8080/join`. The per-event and counter QR endpoints
(`/api/join-qr.svg`, `/api/t/{tid}/join-qr.svg`) also accept `?base=lan` to force a LAN-origin
QR while `PUBLIC_URL` is set (handy for a shop that wants both an internet QR and an on-site QR).

### How the cookie `Secure` flag is decided (exact precedence)

1. `HB_COOKIE_SECURE` if set (`true` or `false`; it **always** wins);
2. otherwise a trusted `X-Forwarded-Proto: https` header, read **only** when
   `HB_TRUST_FORWARDED_PROTO=true`;
3. otherwise `PUBLIC_URL` / `HB_PUBLIC_URL` starting with `https://`;
4. otherwise `false` (plain LAN HTTP).

The cookie itself (one per tournament, `hb_p_<tournament-id>`; plus `hb_admin` for the organizer)
is always `HttpOnly; SameSite=Lax; Path=/; Max-Age=43200` (12 h), host-only (no `Domain`
attribute), and carries `; Secure` when the rule above says so. The binary never terminates TLS
itself — that is what the tunnel or a reverse proxy is for.

---

## Before you start

1. **Build / install HomeBracket** (from the repo root):

   ```bash
   npm --prefix web ci
   npm --prefix web run build
   cargo build --release --bin homebracket
   ```

   The binary is `target/release/homebracket` (`target\release\homebracket.exe` on Windows).
   Build the web shell **before** `cargo build`: the release binary embeds `web/dist` at
   compile time and then runs standalone — no `web/dist` folder needed next to it. To serve a
   different shell, pass `--web-dist <dir>` or set `HB_WEB_DIST` (the runtime override wins).

2. **Install `cloudflared`** (once):

   - **Windows:** `winget install --id Cloudflare.cloudflared`
   - **macOS:** `brew install cloudflared`
   - **Linux (Debian/Ubuntu):** follow Cloudflare's package instructions, or grab the binary from
     <https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/>.

3. **Pick a passcode** of 8–128 printable characters (at least 16 recommended; not a personal
   password). It can be supplied through `HB_ADMIN_PASSCODE` at startup or generated on first
   run. See [Passcode reset / bootstrap](#passcode-reset--bootstrap).

4. **Bind address must be `ip:port`** — hostnames are rejected, so use `127.0.0.1:8080`, not
   `localhost:8080`.

5. **Know where your data lives.** One SQLite file: `./data/homebracket.db` by default (the
   `data/` directory is created automatically), or `--db <path>` / `HB_DB_PATH`, or
   `<dir>/homebracket.db` via `HB_DATA_DIR`. Only that file plus its `-wal`/`-shm` sidecars
   are state (the Docker image uses `/data/homebracket.db` on the `/data` volume). Back it up
   after a completed event, and never place it inside the static web root (the server refuses
   to start with a database there).

---

> **Prefer Docker Compose?** [`compose.yaml`](../compose.yaml) at the repo root runs HomeBracket
> with a read-only root filesystem and ships a commented, opt-in `cloudflared` service
> (`profiles: ["tunnel"]`). Uncomment that service, set `CLOUDFLARE_TUNNEL_TOKEN`,
> `HB_PUBLIC_URL` and `HB_TRUST_FORWARDED_PROTO=true` in a local `.env`, publish the port on
> loopback only (`127.0.0.1:${PORT:-8080}:${PORT:-8080}`), then run
> `docker compose --profile tunnel up -d`. The manual steps below remain valid if you run
> `cloudflared` and HomeBracket yourself.

## Path A — 60-second Quick Tunnel (try it now)

Quick Tunnels need no Cloudflare account and hand you a temporary
`https://<random-words>.trycloudflare.com` URL. Use this to demo, then move to Path B for the
shop's permanent counter QR. **The Quick Tunnel URL changes every time `cloudflared` starts.**

**Terminal 1 — start the tunnel**, copy the `https://…trycloudflare.com` URL it prints:

```bash
cloudflared tunnel --url http://127.0.0.1:8080
```

**Terminal 2 — start HomeBracket on loopback with that URL as `PUBLIC_URL`** (bash / macOS / Linux):

```bash
PUBLIC_URL="https://random-words-1234.trycloudflare.com" \
HB_COOKIE_SECURE=true \
HB_ADMIN_PASSCODE='correct-horse-battery-staple' \
homebracket --addr 127.0.0.1:8080
```

Windows PowerShell (same thing):

```powershell
$env:PUBLIC_URL = "https://random-words-1234.trycloudflare.com"
$env:HB_COOKIE_SECURE = "true"
$env:HB_ADMIN_PASSCODE = "correct-horse-battery-staple"
.\target\release\homebracket.exe --addr 127.0.0.1:8080
```

Docker instead of the binary:

```bash
docker run -d --name homebracket -p 127.0.0.1:8080:8080 \
  -v homebracket-data:/data \
  -e PUBLIC_URL="https://random-words-1234.trycloudflare.com" \
  -e HB_COOKIE_SECURE=true \
  -e HB_ADMIN_PASSCODE='correct-horse-battery-staple' \
  homebracket:local
```

Then check the health endpoint through the tunnel:

```bash
curl -fsS https://random-words-1234.trycloudflare.com/api/health
# {"status":"OK","version":"0.1.0","schema_version":1}
```

Open `https://random-words-1234.trycloudflare.com/` on the shop laptop, tap **Unlock
Organizer** and sign in with the passcode. Create the event, watch check-ins land live on the
Lobby QR wall, and cast with **Present** or pop out the **TV Tab**
(`https://random-words-1234.trycloudflare.com/t/<id>/display`) onto the shop TV. Players scan
the on-screen **Join QR** and play from their phones.

> **Gotcha:** if `cloudflared` restarts and the trycloudflare hostname changes, update
> `PUBLIC_URL` and restart HomeBracket too. QRs, `/api/config`, and the `Secure` decision are
> computed from the startup configuration, so a stale `PUBLIC_URL` produces QRs that point at
> the old hostname.

---

## Path B — Permanent Custom Domain Tunnel (recommended for the shop)

Example hostname: `https://bracket.example.com` (replace it with your own domain
everywhere below). Prerequisite: the domain is a zone on Cloudflare (Cloudflare is its DNS
provider).

### 1. Log in to Cloudflare from `cloudflared` once

```bash
cloudflared tunnel login
```

A browser window opens; authorize the zone for your domain.

### 2. Create the tunnel

```bash
cloudflared tunnel create homebracket
```

Note the **tunnel UUID** it prints. Credentials are written to
`~/.cloudflared/<UUID>.json` (`%USERPROFILE%\.cloudflared\<UUID>.json` on Windows).

### 3. Write the tunnel config

Create `~/.cloudflared/config.yml` (Windows: `%USERPROFILE%\.cloudflared\config.yml`):

```yaml
tunnel: <TUNNEL-UUID>
credentials-file: C:/Users/<you>/.cloudflared/<TUNNEL-UUID>.json

ingress:
  - hostname: bracket.example.com
    service: http://127.0.0.1:8080
  - service: http_status:404
```

On macOS/Linux the credentials line is typically
`credentials-file: /home/<you>/.cloudflared/<TUNNEL-UUID>.json`. The final
`- service: http_status:404` catch-all is required, and the ingress `service` must be the plain
loopback HTTP origin — **not** an `https://` URL, because HomeBracket does not terminate TLS.

### 4. Route DNS for the hostname

```bash
cloudflared tunnel route dns homebracket bracket.example.com
```

This creates a proxied `CNAME` record `bracket.example.com` →
`<TUNNEL-UUID>.cfargotunnel.com`. (If your DNS is not on Cloudflare, add that same CNAME at
your DNS provider, or move the zone to Cloudflare.)

### 5. Run the tunnel

```bash
cloudflared tunnel run homebracket
```

Verify it points at your origin while HomeBracket is running (step 6):

```bash
curl -fsS https://bracket.example.com/api/health
```

For an always-on tunnel, run `cloudflared tunnel run homebracket` under your OS service
manager (systemd on Linux, Task Scheduler or `cloudflared service install` on Windows, launchd
on macOS) and confirm the service reads the `config.yml` above.

### 6. Start HomeBracket bound to loopback with the custom domain

bash / macOS / Linux:

```bash
PUBLIC_URL="https://bracket.example.com" \
HB_COOKIE_SECURE=true \
HB_TRUST_FORWARDED_PROTO=true \
HB_ADMIN_PASSCODE='correct-horse-battery-staple' \
homebracket --addr 127.0.0.1:8080
```

Windows PowerShell:

```powershell
$env:PUBLIC_URL = "https://bracket.example.com"
$env:HB_COOKIE_SECURE = "true"
$env:HB_TRUST_FORWARDED_PROTO = "true"
$env:HB_ADMIN_PASSCODE = "correct-horse-battery-staple"
.\target\release\homebracket.exe --addr 127.0.0.1:8080
```

Docker:

```bash
docker run -d --name homebracket -p 127.0.0.1:8080:8080 \
  -v homebracket-data:/data \
  -e PUBLIC_URL="https://bracket.example.com" \
  -e HB_COOKIE_SECURE=true \
  -e HB_TRUST_FORWARDED_PROTO=true \
  -e HB_ADMIN_PASSCODE='correct-horse-battery-staple' \
  homebracket:local
```

Why each variable matters:

| Variable | Why it is set in Tunnel Mode |
|---|---|
| `PUBLIC_URL=https://…` | QR codes, `/api/config` URLs, and the default `Secure` cookie decision all use this origin. It is an origin only: `http(s)://host[:port]`, no path. A trailing slash is trimmed; a path fails startup. |
| `HB_COOKIE_SECURE=true` | Forces the `Secure` attribute on `hb_p_<tid>` and `hb_admin` cookies regardless of anything else. (It would already turn on from the https `PUBLIC_URL`, but being explicit makes the intent unambiguous.) |
| `HB_TRUST_FORWARDED_PROTO=true` | Lets HomeBracket treat a request as HTTPS when the proxy sends `X-Forwarded-Proto: https`; Cloudflare's edge sends exactly that. |
| `HB_ADMIN_PASSCODE` | The organizer passcode. On every start the binary checks this value against the stored Argon2id hash: unchanged → existing admin sessions stay intact; changed (or first run) → the new value is hashed and stored and existing admin sessions are revoked. See below. |
| `--addr 127.0.0.1:8080` | Origin listens only on loopback, so nothing on the LAN or internet can reach port 8080 directly — only the local `cloudflared` process can. |

> **Note on `PUBLIC_URL` vs `--public-url`:** CLI beats environment for the public URL,
> exactly as for every other knob: `--public-url` wins over `HB_PUBLIC_URL`, which wins over
> `PUBLIC_URL` (`crates/hb-server/src/config.rs`). The examples above use the env
> vars; pass `--public-url <url>` and it overrides both of them.

### Verify

```bash
curl -fsS https://bracket.example.com/api/health
curl -fsS https://bracket.example.com/api/config
# public_url should be https://bracket.example.com
```

Scan a freshly printed Join QR from the workspace: it should decode to
`https://bracket.example.com/join` or `https://bracket.example.com/t/<id>/join`. Check
the browser's cookie for the site: `hb_p_<tid>` / `hb_admin` with `HttpOnly`, `SameSite=Lax`,
`Secure`, `Path=/`, and no `Domain`.

---

## SSE keepalive compatibility

HomeBracket's live views — the bracket stage, the TV displays (`/t/:id/display` and the
pinned `/tv` page), player passes, and the organizer workspace — use Server-Sent Events:

- `GET /api/t/{tid}/events` (bracket stage / player pass)
- `GET /api/tv/events` (permanent TV)
- `GET /api/admin/events` (organizer workspace)

The server sends a `ping` event **every 15 seconds** (`SSE_PING_INTERVAL_MS = 15_000` in
`crates/hb-server/src/config.rs`), with `Cache-Control: no-store` on the API responses. That is
well inside Cloudflare's proxy idle timeout (100 s for proxied origins), so a TV or phone sitting
on a quiet screen never gets its connection cut by the edge as idle. No special Cloudflare
setting is needed for SSE.

If a connection does drop (venue Wi-Fi blip, phone sleeping, tunnel restart), the browser's
`EventSource` reconnects automatically and resyncs from the stream; no refresh is needed.

Guardrails to keep in mind:

- Do **not** add Cloudflare Transform Rules / Workers / cache rules that buffer or compress
  `/api/*/events` responses in a way that holds SSE frames.
- Don't put a second proxy between `cloudflared` and HomeBracket that has a short idle timeout.
- SSE connection caps: 256 global by default — override with `HB_MAX_SSE` (clamped to
  1..=4096); 128 per tournament and 2 per session are compile-time constants. Excess
  connections get `503` with `Retry-After`. See `crates/hb-server/src/config.rs`
  `SSE_GLOBAL_MAX`, `SSE_PER_TOURNAMENT_MAX`, `SSE_PER_SESSION_MAX`.

---

## Troubleshooting checklist

### Passcode reset / bootstrap

- **First run with no stored passcode and no `HB_ADMIN_PASSCODE`:** HomeBracket generates a
  random 16-character passcode, stores only its Argon2id hash, and prints it **once** to stdout:
  `HomeBracket first run - organizer passcode: XXXXXXXXXXXXXXXX`. With Docker, read it with
  `docker logs homebracket`. It is not written to the database in plain text and is not shown
  again.
- **You set `HB_ADMIN_PASSCODE`:** the value must be 8–128 printable ASCII characters (letters,
  digits, punctuation, spaces); anything else stops startup with a clear error. On **every**
  start the passcode is checked against the stored Argon2id hash: if it is unchanged, the
  stored hash and all existing admin sessions are left intact; if it changed (or nothing is
  stored yet, i.e. first run), the new value is hashed and written to the store and existing
  admin sessions are revoked — so setting a new value overrides a forgotten passcode. Once a
  passcode is stored you can omit the variable and the stored one keeps working.
- **Forgot the passcode:** restart once with a new `HB_ADMIN_PASSCODE='new-long-passcode'`.
  (Or change it from the organizer workspace while still signed in.)
- **Don't leave the passcode in shell history** if the machine is shared: set it in the service
  environment, or run `Remove-Item Env:HB_ADMIN_PASSCODE` (PowerShell) after the server starts.
- The passcode is for the organizer workspace only; players never create accounts or passwords.

### Cookie blocked (private/incognito mode, strict browser settings)

- A participant's pass is the single first-party cookie `hb_p_<tournament-id>`. There is **no
  fallback identifier** and no server-side identity: if the browser blocks the cookie, the join
  page explains the problem and joining cannot complete.
- **Fix:** allow cookies for the site (in Safari/Firefox/Brave strict modes, disable "block all
  cookies" / add an exception for the hostname), then reload and join again.
- **Closing a private window discards the cookie.** Ask the organizer for a **Recovery QR**
  (organizer workspace → participant → Issue recovery): it is single-use, valid for **5 minutes**, and
  replaces the old pass. Re-scanning the counter QR simply starts a fresh join.
- **Switching origins loses the pass** — `http://192.168.x.x:8080` (LAN) and
  `https://bracket.example.com` (tunnel) are different sites with different cookies. Scan
  the QR for the mode you want to play in.
- `Secure` cookies are only sent over HTTPS. If you opened the tunnel hostname as `http://…`,
  the browser will not send a `Secure` cookie; use the `https://` URL (and consider a Cloudflare
  "Always Use HTTPS" redirect rule for the hostname).
- Cookies are scoped per event and purged when the organizer taps **End tournament**.

### QR URL mismatch (QR shows the wrong address)

- Check what the server thinks its origin is: `curl -fsS http://127.0.0.1:8080/api/config`
  returns `public_url`, `lan_url`, `join_url`, `tv_url`, `admin_url`.
- **Quick Tunnel:** the trycloudflare URL changes every launch. Copy the new URL into
  `PUBLIC_URL` and restart HomeBracket; old printed QRs are stale.
- **Typo / path in `PUBLIC_URL`:** the value must start with `http://` or `https://` and must be
  an origin with no path (a trailing `/` is trimmed; `https://host/path` fails startup with
  "public URL must be an origin without a path").
- **`PUBLIC_URL` vs `--public-url`:** the CLI flag wins over the env vars. If an unexpected
  URL appears in QR codes, check both the CLI `--public-url` and any exported `HB_PUBLIC_URL` /
  `PUBLIC_URL` in the shell or service.
- **LAN auto-detection picked the wrong card:** with `PUBLIC_URL` unset, the QR base is the best
  non-loopback IPv4 (RFC1918 preferred). A VPN adapter, Hyper-V/Docker/VirtualBox adapter, or
  Wi-Fi-vs-Ethernet ordering can pick the wrong one. Either keep phones on that network and use
  the printed LAN URL, or set an explicit origin: `PUBLIC_URL=http://192.168.1.42:8080`.
- **Port mismatch:** the QR uses the bind port. `PORT=8787` binds `0.0.0.0:8787`;
  `docker run -p 8787:8080` leaves HomeBracket listening on 8080 inside the container while the
  host port is 8787 — publish `-p 8080:8080` (or set `PUBLIC_URL=http://<host>:8787`).
- **Need a LAN-only QR while `PUBLIC_URL` is set:** use the `?base=lan` variant of the QR
  endpoints, or temporarily unset `PUBLIC_URL`.

### Firewall (Windows / macOS / Linux)

Tunnel Mode needs **no inbound firewall rule at all**: `cloudflared` dials **outbound** to
Cloudflare (TCP 7844 for HTTP/2, or UDP 7844 for QUIC; if QUIC is blocked it falls back to TCP).
Make sure outbound 7844 is allowed on restrictive networks. Firewall rules below are only for
LAN Mode, which listens on `0.0.0.0:8080`.

- **Windows:** the first launch prompts Windows Defender Firewall — allow it on **Private**
  networks. Or create a rule in an elevated PowerShell:

  ```powershell
  New-NetFirewallRule -DisplayName "HomeBracket LAN 8080" -Direction Inbound -Protocol TCP -LocalPort 8080 -Action Allow -Profile Private
  ```

  If phones still cannot connect, confirm the network profile is Private, not Public, and that
  the rule applies to the right adapter.
- **macOS:** System Settings → Network → Firewall → allow incoming connections for
  `homebracket` (or your terminal). If you are in Tunnel Mode you can keep the firewall on.
- **Linux:** `sudo ufw allow 8080/tcp` (UFW) or
  `sudo firewall-cmd --permanent --add-port=8080/tcp && sudo firewall-cmd --reload` (firewalld),
  for LAN Mode only.
- **Router/AP isolation:** guest Wi-Fi or "client isolation" on a venue router blocks phone →
  laptop traffic even with the firewall open. Tunnel Mode sidesteps this entirely.
- **Cloudflare error pages:** `1033` / `530` usually means the tunnel is not running or has no
  route for the hostname; `502` / `504` means `cloudflared` is up but nothing answers at
  `http://127.0.0.1:8080` (HomeBracket not started, wrong port, or exited on a config error —
  check its terminal output and `HB_ADMIN_PASSCODE` length).
- **Local sanity check:** `curl -fsS http://127.0.0.1:8080/api/health` should always succeed on
  the machine itself, tunnel or no tunnel.

---

## Privacy notes for Tunnel Mode

- HomeBracket stores **zero accounts, emails, phones, or passwords** for players and never logs
  request IP addresses, `User-Agent`, or other client identity. No telemetry, no third-party
  requests, no CDNs/fonts from the internet; CSP is `default-src 'self'`.
- In Tunnel Mode the TLS handshake and connection metadata (such as the edge-visible client IP)
  exist at **Cloudflare's edge**, outside the application, even though HomeBracket never reads
  or stores it. If a game night must avoid even that, run in LAN Mode.
- The single session cookie per tournament (plus the organizer cookie) is strictly necessary;
  join pages show the plain-English disclosure before submit. `HttpOnly` keeps it away from
  page scripts; `Secure` over the HTTPS tunnel prevents it from travelling in clear text.
- Tapping **End tournament** purges session and recovery credentials atomically and clears the
  cookies; Local Regulars aliases can be forgotten in one click at any time.
