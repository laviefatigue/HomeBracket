//! CLI + environment configuration (ruling C14).
//!
//! Precedence for every knob: CLI flag > canonical env var > default. The
//! canonical env set is `HB_BIND_ADDR` / `PORT`, `HB_DB_PATH` / `HB_DATA_DIR`,
//! `HB_WEB_DIST`, `HB_PUBLIC_URL` / `PUBLIC_URL`, `HB_ADMIN_PASSCODE`,
//! `HB_COOKIE_SECURE`, `HB_TRUST_FORWARDED_PROTO` and `HB_MAX_SSE`. Nothing here ever reads
//! `X-Forwarded-For`, `Forwarded` or `User-Agent`, and nothing is logged or
//! persisted beyond what the operator typed.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Default bind address (C14): every interface on port 8080.
pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0:8080";

/// Default database file (B16 / C14): `./data/homebracket.db`; the parent
/// directory is created on open.
pub const DEFAULT_DB_PATH: &str = "./data/homebracket.db";

/// Database file name inside `HB_DATA_DIR`.
pub const DB_FILE_NAME: &str = "homebracket.db";

/// Participant/admin session TTL in seconds (12 h) - mirrors
/// hb-store::security::SESSION_TTL_MS and the cookie Max-Age.
pub const SESSION_TTL_SECONDS: i64 = 43_200;

/// Single-use recovery/counter-pass TTL in seconds (C13).
pub const RECOVERY_TTL_SECONDS: i64 = 300;

/// Request body limit for JSON API endpoints (spec 06 section 4.1).
pub const BODY_LIMIT_BYTES: usize = 16 * 1024;

/// Organizer passcode length bounds (brief + C14: 8..=128 printable characters).
pub const PASSCODE_MIN_CHARS: usize = 8;
pub const PASSCODE_MAX_CHARS: usize = 128;

/// Production identity-free login backoff: 30 s doubling to a 5-minute cap.
pub const LOGIN_BACKOFF_BASE_MS: u64 = 30_000;
pub const LOGIN_BACKOFF_MAX_MS: u64 = 300_000;

/// SSE keepalive/ping cadence and connection caps (spec 02 section 5.8). The
/// global cap is configurable through `HB_MAX_SSE` (B16), clamped to 1..=4096.
pub const SSE_PING_INTERVAL_MS: u64 = 15_000;
pub const SSE_GLOBAL_MAX: usize = 256;
pub const SSE_GLOBAL_MAX_LIMIT: usize = 4096;
pub const SSE_PER_TOURNAMENT_MAX: usize = 128;
pub const SSE_PER_SESSION_MAX: usize = 2;

/// Hand-parsed CLI flags (`--addr`/`--bind`, `--db`, `--web-dist`,
/// `--public-url`, plus `--help`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CliArgs {
    pub addr: Option<String>,
    pub db: Option<PathBuf>,
    pub web_dist: Option<PathBuf>,
    pub public_url: Option<String>,
    /// `--help` /`-h`: the binary prints the usage text to STDOUT and exits 0.
    pub show_help: bool,
    /// Opt into the disposable product demo experience.
    pub demo: bool,
}

/// Parse CLI arguments without pulling in a CLI framework. Unknown flags are
/// refused so typos never silently change behavior.
pub fn parse_cli<I: IntoIterator<Item = String>>(args: I) -> Result<CliArgs, String> {
    let mut cli = CliArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let mut value_for = |flag: &str, slot: &mut Option<String>| -> Result<(), String> {
            if slot.is_some() {
                return Err(format!("{flag} given more than once"));
            }
            let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
            if value.starts_with("--") {
                return Err(format!("{flag} needs a value (found flag {value})"));
            }
            *slot = Some(value);
            Ok(())
        };
        match arg.as_str() {
            "--addr" | "--bind" => value_for("--addr", &mut cli.addr)?,
            "--db" => {
                if cli.db.is_some() {
                    return Err("--db given more than once".into());
                }
                let value = iter
                    .next()
                    .ok_or_else(|| "--db needs a value".to_string())?;
                cli.db = Some(PathBuf::from(value));
            }
            "--web-dist" => {
                if cli.web_dist.is_some() {
                    return Err("--web-dist given more than once".into());
                }
                let value = iter
                    .next()
                    .ok_or_else(|| "--web-dist needs a value".to_string())?;
                cli.web_dist = Some(PathBuf::from(value));
            }
            "--public-url" => value_for("--public-url", &mut cli.public_url)?,
            "--demo" => cli.demo = true,
            "--help" | "-h" => {
                cli.show_help = true;
                return Ok(cli);
            }
            other => return Err(format!("unknown argument {other:?}; try --help")),
        }
    }
    Ok(cli)
}

impl CliArgs {
    /// The usage text printed by `--help` (to stdout, exit code 0).
    pub fn usage_text() -> String {
        "homebracket - self-contained tournament server

         OPTIONS
   --addr, --bind <ip:port>   bind address (env HB_BIND_ADDR / PORT, default 0.0.0.0:8080)
   --db <path>                SQLite database path (env HB_DB_PATH / HB_DATA_DIR, default ./data/homebracket.db; IGNORED in demo mode)
   --web-dist <dir>           static web shell directory (env HB_WEB_DIST, default: the embedded web/dist)
   --public-url <url>         public origin for QR codes (env HB_PUBLIC_URL / PUBLIC_URL)
   --demo                     disposable Demo Mode: ALWAYS runs on an ephemeral in-memory SQLite DB and
                              ignores --db / HB_DB_PATH / HB_DATA_DIR, so existing disk data is never touched
   --help                     show this help

         ENVIRONMENT
   PORT                       overrides only the port of the bind address (unless --addr is given)
   HB_MAX_SSE                 global SSE connection cap (default 256, clamped 1..=4096)
   HB_ADMIN_PASSCODE          organizer passcode, 8..=128 printable characters
   HB_DEMO_MODE               opt into disposable Demo Mode (true | false; default false); always in-memory and
                              ignores HB_DB_PATH / HB_DATA_DIR, so existing disk data is never touched
   HB_COOKIE_SECURE           force the Secure cookie flag (true | false)
   HB_TRUST_FORWARDED_PROTO   honor X-Forwarded-Proto: https (1)
"
            .to_string()
    }
}

/// Fully resolved runtime configuration.
#[derive(Clone, Debug)]
pub struct Config {
    pub bind_addr: SocketAddr,
    pub db_path: PathBuf,
    /// Product demo mode; false by default and strictly opt-in. When true the
    /// server ALWAYS opens an ephemeral in-memory database and never touches
    /// `db_path`, so configured disk data is never read, created or modified.
    pub demo_mode: bool,
    /// Whether a database location was explicitly supplied by CLI or environment;
    /// only used to emit a warning that Demo Mode ignores the configured path.
    pub db_explicit: bool,
    /// Disk web root: an explicit `--web-dist` / `HB_WEB_DIST`, or `./web/dist`
    /// for a binary compiled WITHOUT an embedded shell. `None` means the
    /// compile-time embedded `web/dist` is served (B17).
    pub web_dist: Option<PathBuf>,
    /// Absolute origin (scheme://host[:port], no trailing slash) for QR URLs.
    pub public_url: Option<String>,
    pub admin_passcode: Option<String>,
    /// Explicit `HB_COOKIE_SECURE` override (highest cookie precedence).
    pub cookie_secure_override: Option<bool>,
    pub trust_forwarded_proto: bool,
    /// Test seams for the identity-free login backoff and SSE cadence.
    pub login_backoff_base_ms: u64,
    pub login_backoff_max_ms: u64,
    pub sse_ping_interval_ms: u64,
    pub sse_global_max: usize,
    pub sse_per_tournament_max: usize,
    pub sse_per_session_max: usize,
}

impl Config {
    /// Resolve the configuration from CLI flags and the environment (C14).
    ///
    /// Precedence per knob: CLI flag > canonical env var > default.
    /// - Bind: `--addr`/`--bind` wins outright; otherwise `HB_BIND_ADDR` (or the
    ///   default) supplies the host and `PORT` overrides ONLY the port (B17), so
    ///   `docker run -e PORT=8787` always binds :8787 even when `HB_BIND_ADDR` is set.
    /// - Database: `--db` > `HB_DB_PATH` > `<HB_DATA_DIR>/homebracket.db` >
    ///   `./data/homebracket.db` (B16). A database inside the static web root is
    ///   refused (it would be downloadable) in production. In Demo Mode the path
    ///   is still resolved from these knobs but never opened: demo always runs on
    ///   an ephemeral in-memory database and ignores it.
    /// - Frontend: `--web-dist` > `HB_WEB_DIST` > the embedded shell > `./web/dist`
    ///   on disk for a binary compiled without one.
    /// - Public origin: `--public-url` > `HB_PUBLIC_URL` / `PUBLIC_URL`.
    /// - SSE cap: `HB_MAX_SSE` (default 256, clamped 1..=4096).
    pub fn load(cli: CliArgs) -> Result<Config, String> {
        let bind_addr = match cli.addr {
            Some(raw) => parse_socket_addr(&raw)?,
            None => {
                let base = match env_non_empty("HB_BIND_ADDR") {
                    Some(raw) => parse_socket_addr(&raw)?,
                    None => DEFAULT_BIND_ADDR
                        .parse()
                        .expect("DEFAULT_BIND_ADDR is a valid socket address"),
                };
                match env_non_empty("PORT") {
                    Some(raw) => {
                        let port: u16 = raw
                            .parse()
                            .map_err(|_| format!("PORT must be a port number, got {raw:?}"))?;
                        SocketAddr::new(base.ip(), port)
                    }
                    None => base,
                }
            }
        };

        let db_explicit = cli.db.is_some()
            || env_non_empty("HB_DB_PATH").is_some()
            || env_non_empty("HB_DATA_DIR").is_some();
        let demo_mode = cli.demo
            || env_non_empty("HB_DEMO_MODE")
                .map(|raw| parse_bool(&raw, "HB_DEMO_MODE"))
                .transpose()?
                .unwrap_or(false);
        let db_path = if let Some(path) = cli.db {
            path
        } else if let Some(path) = env_non_empty("HB_DB_PATH") {
            PathBuf::from(path)
        } else if let Some(dir) = env_non_empty("HB_DATA_DIR") {
            Path::new(&dir).join(DB_FILE_NAME)
        } else {
            PathBuf::from(DEFAULT_DB_PATH)
        };

        let web_dist = if let Some(dir) = cli.web_dist {
            Some(dir)
        } else if let Some(dir) = env_non_empty("HB_WEB_DIST") {
            Some(PathBuf::from(dir))
        } else if crate::embedded::is_available() {
            None // the compiled binary carries web/dist (B17)
        } else if Path::new("./web/dist").is_dir() {
            // Dev binary built before the shell existed: serve the disk copy.
            Some(PathBuf::from("./web/dist"))
        } else {
            None
        };

        // In Demo Mode the file database is never opened, so an otherwise
        // irrelevant production path inside the web root must not block demo
        // startup (the path is ignored entirely).
        if !demo_mode {
            if let Some(dist) = &web_dist {
                if path_inside(&db_path, dist) {
                    return Err(format!(
                        "the database file ({}) must not live inside the static web root ({}); \
                         it would be served as a downloadable asset",
                        db_path.display(),
                        dist.display()
                    ));
                }
            }
        }

        // CLI beats environment (B16): --public-url wins over HB_PUBLIC_URL / PUBLIC_URL.
        let public_url = match cli.public_url {
            Some(raw) => Some(normalize_origin(&raw)?),
            None => env_non_empty("HB_PUBLIC_URL")
                .or_else(|| env_non_empty("PUBLIC_URL"))
                .map(|raw| normalize_origin(&raw))
                .transpose()?,
        };

        let admin_passcode = match env_non_empty("HB_ADMIN_PASSCODE") {
            Some(raw) => {
                validate_passcode(&raw)?;
                Some(raw)
            }
            None => None,
        };

        let sse_global_max = match env_non_empty("HB_MAX_SSE") {
            Some(raw) => {
                let parsed: usize = raw
                    .trim()
                    .parse()
                    .map_err(|_| format!("HB_MAX_SSE must be a whole number, got {raw:?}"))?;
                parsed.clamp(1, SSE_GLOBAL_MAX_LIMIT)
            }
            None => SSE_GLOBAL_MAX,
        };

        Ok(Config {
            bind_addr,
            db_path,
            demo_mode,
            db_explicit,
            web_dist,
            public_url,
            admin_passcode,
            cookie_secure_override: env_non_empty("HB_COOKIE_SECURE")
                .map(|raw| parse_bool(&raw, "HB_COOKIE_SECURE"))
                .transpose()?,
            trust_forwarded_proto: env_non_empty("HB_TRUST_FORWARDED_PROTO")
                .map(|raw| parse_bool(&raw, "HB_TRUST_FORWARDED_PROTO"))
                .transpose()?
                .unwrap_or(false),
            login_backoff_base_ms: LOGIN_BACKOFF_BASE_MS,
            login_backoff_max_ms: LOGIN_BACKOFF_MAX_MS,
            sse_ping_interval_ms: SSE_PING_INTERVAL_MS,
            sse_global_max,
            sse_per_tournament_max: SSE_PER_TOURNAMENT_MAX,
            sse_per_session_max: SSE_PER_SESSION_MAX,
        })
    }

    /// Best non-loopback LAN IPv4 for the QR base URL (public URL unset case).
    /// RFC1918 ranges are preferred over link-local/other addresses.
    pub fn lan_origin(&self) -> Option<String> {
        let port = self.bind_addr.port();
        let interfaces = if_addrs::get_if_addrs().ok()?;
        let mut best: Option<(u8, std::net::Ipv4Addr)> = None;
        for interface in interfaces {
            let ip = interface.ip();
            let std::net::IpAddr::V4(v4) = ip else {
                continue;
            };
            if v4.is_loopback() || v4.is_unspecified() {
                continue;
            }
            let rank: u8 = if is_rfc1918(&v4) { 2 } else { 1 };
            if best.map(|(r, _)| rank > r).unwrap_or(true) {
                best = Some((rank, v4));
            }
        }
        best.map(|(_, v4)| format!("http://{v4}:{port}"))
    }

    /// The base origin QR codes point at: PUBLIC_URL, else the LAN IPv4, else
    /// the loopback bind address.
    pub fn qr_base_url(&self) -> String {
        if let Some(url) = &self.public_url {
            return url.clone();
        }
        if let Some(lan) = self.lan_origin() {
            return lan;
        }
        format!("http://127.0.0.1:{}", self.bind_addr.port())
    }

    /// The LAN origin for `?base=lan` QR variants; falls back to the QR base.
    pub fn lan_or_base(&self) -> String {
        self.lan_origin().unwrap_or_else(|| self.qr_base_url())
    }

    /// Cookie `Secure` precedence (brief): HB_COOKIE_SECURE > trusted
    /// `X-Forwarded-Proto: https` > PUBLIC_URL https > false (plain LAN HTTP).
    pub fn cookie_secure(&self, request_is_https: bool) -> bool {
        if let Some(forced) = self.cookie_secure_override {
            return forced;
        }
        if request_is_https {
            return true;
        }
        self.public_url
            .as_deref()
            .map(|u| u.starts_with("https://"))
            .unwrap_or(false)
    }
}

/// Is `child` strictly inside directory `dir`? Both are made absolute
/// (lexically) first; on Windows components compare case-insensitively.
fn path_inside(child: &Path, dir: &Path) -> bool {
    let (Ok(child), Ok(dir)) = (std::path::absolute(child), std::path::absolute(dir)) else {
        return false;
    };
    fn key(component: std::path::Component<'_>) -> String {
        let text = component.as_os_str().to_string_lossy().into_owned();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    }
    let dir: Vec<String> = dir.components().map(key).collect();
    let child: Vec<String> = child.components().map(key).collect();
    child.len() > dir.len() && child.starts_with(&dir)
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn parse_bool(raw: &str, key: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        other => Err(format!("{key} must be true or false, got {other:?}")),
    }
}

fn parse_socket_addr(raw: &str) -> Result<SocketAddr, String> {
    raw.parse()
        .map_err(|_| format!("bind address must be ip:port, got {raw:?}"))
}

/// Accept hostnames too (the shop may serve through a tunnel domain); the
/// origin is stored scheme://authority with no trailing slash and no path.
fn normalize_origin(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("public URL must not be empty".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!(
            "public URL must start with http:// or https://, got {trimmed:?}"
        ));
    }
    if trimmed[trimmed.find("://").expect("scheme checked") + 3..].contains('/') {
        return Err(format!(
            "public URL must be an origin without a path, got {trimmed:?}"
        ));
    }
    Ok(trimmed.to_string())
}

/// Brief requirement: 8..=128 printable characters.
pub fn validate_passcode(raw: &str) -> Result<(), String> {
    let len = raw.chars().count();
    if !(PASSCODE_MIN_CHARS..=PASSCODE_MAX_CHARS).contains(&len) {
        return Err(format!(
            "admin passcode must be {PASSCODE_MIN_CHARS}..={PASSCODE_MAX_CHARS} characters, got {len}"
        ));
    }
    if !raw.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
        return Err("admin passcode must contain only printable characters".into());
    }
    Ok(())
}

fn is_rfc1918(ip: &std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    matches!(
        (octets[0], octets[1]),
        (10, _) | (172, 16..=31) | (192, 168)
    )
}
