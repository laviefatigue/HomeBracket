//! hb-server - the HomeBracket transport crate.
//!
//! Contract (spec-homebracket.md, "Relayed Contracts - Rust crates"): this
//! crate holds the HTTP + SSE transport ONLY. No SQL strings (hb-store owns
//! every query), no domain rules (hb-core owns every engine and wire shape).
//! What lives here:
//!
//! - config - CLI flags + canonical env vars (ruling C14)
//! - auth   - per-tournament + organizer cookies, CSRF guard, security
//!            headers, identity-free rate limits and login backoff
//! - sse    - broadcast hub, connection caps and the three live streams
//! - qr     - server-side monochrome SVG QR generation (zero external URLs)
//! - routes - every route web/src/api.ts calls + static SPA serving
//!
//! Privacy invariants carried by the transport: zero IP logging, zero
//! User-Agent fingerprints, one HttpOnly SameSite=Lax session cookie per
//! tournament, independent organizer cookie, `Cache-Control: no-store` on
//! every /api/* and /r/* response, and credentials purged from every
//! conclude/delete path the store performs.

#![forbid(unsafe_code)]

pub mod auth;
pub mod config;
pub mod demo;
pub mod embedded;
pub mod qr;
pub mod routes;
pub mod sse;

use std::sync::Arc;

use hb_store::Store;

use crate::auth::{LoginBackoff, TokenBucket};
use crate::config::Config;
use crate::sse::{SseCaps, SseHub};

/// Shared request context handed to every handler, stream and middleware.
pub struct AppState {
    pub store: Arc<Store>,
    pub config: Config,
    pub sse: Arc<SseHub>,
    /// Identity-free organizer login backoff (5 failures -> 30 s .. 300 s).
    pub login_backoff: LoginBackoff,
    /// Identity-free in-memory rate limits (join per tournament, redeem global).
    pub limits: RateLimits,
    /// Serializes Demo Mode resets so concurrent reseeds cannot interleave.
    pub demo_reset_lock: tokio::sync::Mutex<()>,
}

pub struct RateLimits {
    /// Per-tournament join limiter: burst 20, refill 1/s.
    pub join: TokenBucket,
    /// Identity-free GLOBAL join limiter (B16): 60 per minute across every
    /// tournament, one shared in-memory slot - never keyed by address.
    pub join_global: TokenBucket,
    /// Global redeem limiter: burst 10, refill 10/min.
    pub redeem: TokenBucket,
}

/// The fixed key of the global join slot (no identity, no address).
pub const GLOBAL_JOIN_SLOT: &str = "global";

impl RateLimits {
    /// Spec 06 section 4.1: join burst 20 + refill 1/s per tournament, 60/min
    /// globally, redeem burst 10/min.
    fn production() -> Self {
        RateLimits {
            join: TokenBucket::new(20, 1.0),
            join_global: TokenBucket::new(60, 1.0),
            redeem: TokenBucket::new(10, 10.0 / 60.0),
        }
    }
}

impl AppState {
    /// Build the shared state for the given store + config.
    pub fn new(store: Arc<Store>, config: Config) -> Arc<Self> {
        let sse = SseHub::new_shared(SseCaps {
            global: config.sse_global_max,
            per_tournament: config.sse_per_tournament_max,
            per_session: config.sse_per_session_max,
        });
        let login_backoff =
            LoginBackoff::new(config.login_backoff_base_ms, config.login_backoff_max_ms);
        let limits = RateLimits::production();
        Arc::new(Self {
            store,
            config,
            sse,
            login_backoff,
            limits,
            demo_reset_lock: tokio::sync::Mutex::new(()),
        })
    }
}

/// Open the store selected by `config`.
///
/// Demo Mode ALWAYS runs on an ephemeral in-memory SQLite database: it never
/// opens, creates or modifies `config.db_path`, regardless of `--db`,
/// `HB_DB_PATH` or `HB_DATA_DIR`, so existing production data on disk is
/// never touched even when demo mode is switched on against a real volume.
/// Production opens (or creates) the configured file exactly as before.
pub fn open_store_for_config(config: &Config) -> Result<Store, String> {
    if config.demo_mode {
        if config.db_explicit {
            tracing::warn!(
                "Demo Mode ignores the configured database path ({}) and runs strictly in memory, so existing on-disk data is never touched",
                config.db_path.display()
            );
        }
        Store::open_in_memory().map_err(|err| format!("failed to open demo database: {err}"))
    } else {
        Store::open(&config.db_path).map_err(|err| {
            format!(
                "failed to open the database at {}: {err}",
                config.db_path.display()
            )
        })
    }
}

/// The complete application router (API + SSE + static SPA serving).
pub use routes::build_router;
