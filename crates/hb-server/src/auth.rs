//! Cookie auth, CSRF guard, security headers and identity-free rate limits.
//!
//! Privacy invariants enforced here (spec 07):
//! - one strictly necessary `HttpOnly; SameSite=Lax; Path=/` cookie per
//!   tournament (`hb_p_<tid>`) plus the independent organizer cookie
//!   (`hb_admin`); `Secure` over HTTPS; never a `Domain` attribute;
//! - zero IP addresses, zero User-Agent fingerprints and zero third-party
//!   identifiers anywhere: rate limits are keyed by tournament id or a global
//!   slot only, in-memory, and never persisted.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hb_core::dto::ApiErrorResponse;
use hb_core::validation::ValidationError;
use hb_store::StoreError;
use serde::de::DeserializeOwned;

use crate::AppState;
use crate::config::BODY_LIMIT_BYTES;

// ---------------------------------------------------------------------------
// ApiError - the canonical { "error": { code, message, details? } } envelope
// ---------------------------------------------------------------------------

/// Canonical transport error; maps StoreError::code() onto HTTP statuses.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub body: ApiErrorResponse,
    /// Optional `Retry-After` seconds (rate limits and SSE capacity).
    pub retry_after: Option<Duration>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &str, message: impl Into<String>) -> Self {
        ApiError {
            status,
            body: ApiErrorResponse {
                error: hb_core::dto::ApiErrorBody {
                    code: code.to_string(),
                    message: message.into(),
                    details: None,
                },
            },
            retry_after: None,
        }
    }

    pub fn with_details(
        status: StatusCode,
        code: &str,
        message: impl Into<String>,
        details: serde_json::Value,
    ) -> Self {
        ApiError {
            status,
            body: ApiErrorResponse {
                error: hb_core::dto::ApiErrorBody {
                    code: code.to_string(),
                    message: message.into(),
                    details: Some(details),
                },
            },
            retry_after: None,
        }
    }

    /// Attach a `Retry-After` hint (seconds) for 429 / 503 responses.
    pub fn with_retry_after(mut self, wait: Duration) -> Self {
        self.retry_after = Some(wait);
        self
    }

    /// Unauthenticated or expired participant session (T1).
    pub fn unauthorized() -> Self {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "No valid session for this event.",
        )
    }

    /// Unauthenticated or invalid organizer session.
    pub fn admin_unauthorized() -> Self {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "ADMIN_UNAUTHORIZED",
            "Organizer sign-in required.",
        )
    }

    /// Cross-site mutation: the Origin does not match this deployment (T13).
    pub fn origin_mismatch() -> Self {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "ORIGIN_MISMATCH",
            "Cross-site request refused.",
        )
    }

    /// Fixed anti-enumeration body for every refused recovery redeem (C9).
    pub fn recovery_unavailable() -> Self {
        ApiError::new(
            StatusCode::GONE,
            "RECOVERY_UNAVAILABLE",
            "This QR has expired or was already used - ask the organizer for a fresh one.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.body)).into_response();
        if let Some(wait) = self.retry_after {
            if let Ok(value) = HeaderValue::from_str(&wait.as_secs().max(1).to_string()) {
                response.headers_mut().insert("retry-after", value);
            }
        }
        response
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        map_store_error(&err)
    }
}

/// StoreError -> HTTP status + canonical code (spec 02 error catalogue).
pub fn map_store_error(err: &StoreError) -> ApiError {
    use StoreError as E;
    match err {
        E::NotFound { what } => {
            let (status, code) = match *what {
                "tournament" => (StatusCode::NOT_FOUND, "TOURNAMENT_NOT_FOUND"),
                "participant" => (StatusCode::NOT_FOUND, "PARTICIPANT_NOT_FOUND"),
                "match" => (StatusCode::NOT_FOUND, "MATCH_NOT_FOUND"),
                "preset" => (StatusCode::NOT_FOUND, "PRESET_NOT_FOUND"),
                "regular" => (StatusCode::NOT_FOUND, "REGULAR_NOT_FOUND"),
                _ => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            };
            ApiError::new(status, code, format!("{what} not found"))
        }
        E::Validation { message, .. } => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            message.clone(),
        ),
        E::DomainValidation(inner) => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            inner.to_string(),
        ),
        E::NameTaken => ApiError::new(
            StatusCode::CONFLICT,
            "NAME_TAKEN",
            "That display name is already in use for this event.",
        ),
        E::SessionInvalid => ApiError::unauthorized(),
        E::Unauthorized => ApiError::admin_unauthorized(),
        E::InvalidPasscode => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "INVALID_PASSCODE",
            "The passcode does not meet the rules.",
        ),
        E::JoinClosed => ApiError::new(
            StatusCode::CONFLICT,
            "JOIN_CLOSED",
            "Joining is closed for this event.",
        ),
        E::TournamentFull => ApiError::new(
            StatusCode::CONFLICT,
            "TOURNAMENT_FULL",
            "This event is already full.",
        ),
        E::InvalidState(reason) => {
            ApiError::new(StatusCode::CONFLICT, "INVALID_STATE", (*reason).to_string())
        }
        E::MatchNotReportable => ApiError::new(
            StatusCode::CONFLICT,
            "MATCH_NOT_REPORTABLE",
            "The match is not reportable in its current state.",
        ),
        E::DuplicateSubmission => ApiError::new(
            StatusCode::CONFLICT,
            "DUPLICATE_SUBMISSION",
            "You already submitted a result for this match.",
        ),
        E::NotSeated => ApiError::new(
            StatusCode::FORBIDDEN,
            "NOT_SEATED",
            "You are not seated in this match.",
        ),
        E::WinnerNotSeated => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "The chosen winner is not seated in this match.",
        ),
        E::MatchNotSwappable => ApiError::new(
            StatusCode::CONFLICT,
            "MATCH_NOT_SWAPPABLE",
            "These seats are not swappable in their current state.",
        ),
        E::RoundHasNoBye => ApiError::new(
            StatusCode::CONFLICT,
            "ROUND_HAS_NO_BYE",
            "The round has no BYE seat to assign.",
        ),
        E::RoundNotComplete => ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE",
            "The round still has unresolved matches.",
        ),
        E::RecoveryUnavailable => ApiError::recovery_unavailable(),
        E::InsufficientParticipants { minimum, actual } => ApiError::with_details(
            StatusCode::CONFLICT,
            "INSUFFICIENT_PARTICIPANTS",
            "Not enough active participants to run this event.",
            serde_json::json!({ "minimum": minimum, "actual": actual }),
        ),
        E::StaleRevision { revision } => ApiError::with_details(
            StatusCode::CONFLICT,
            "STALE_REVISION",
            "Someone else moved first; refresh and try again.",
            serde_json::json!({ "revision": revision }),
        ),
        E::ReentryNotAllowed => ApiError::new(
            StatusCode::CONFLICT,
            "REENTRY_NOT_ALLOWED",
            "Re-entry is only possible during Swiss rounds.",
        ),
        E::Engine(_) => ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE",
            "The pairing engine refused this change.",
        ),
        // Internal family: never leak SQL or internals; busy surfaces STORE_BUSY.
        E::Sql(_) if err.is_store_busy() => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "STORE_BUSY",
            "The store is busy; retry shortly.",
        ),
        E::Sql(_)
        | E::PragmaFailed { .. }
        | E::Hashing(_)
        | E::CorruptData(_)
        | E::Io(_)
        | E::MigrationTamper { .. } => ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "Something went wrong on our side.",
        ),
    }
}

// ---------------------------------------------------------------------------
// JSON body extractor: Content-Type + 16 KB limit + strict JSON
// ---------------------------------------------------------------------------

/// Strict JSON body: rejects a wrong media type (415), bodies over 16 KB (413)
/// and unknown/malformed fields (400). Request types are deny_unknown_fields.
pub struct JsonBody<T>(pub T);

impl<S, T> FromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false);
        if !is_json {
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_MEDIA_TYPE",
                "Mutations must send application/json.",
            ));
        }
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|_| ApiError::payload_too_large())?;
        if bytes.len() > BODY_LIMIT_BYTES {
            return Err(ApiError::payload_too_large());
        }
        serde_json::from_slice(&bytes).map(JsonBody).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "The request body is not valid JSON for this endpoint.",
            )
        })
    }
}

impl ApiError {
    pub fn payload_too_large() -> Self {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            "The request body exceeds the 16 KB limit.",
        )
    }
}

// ---------------------------------------------------------------------------
// Cookies (one per tournament + organizer; never a Domain attribute)
// ---------------------------------------------------------------------------

pub const PARTICIPANT_COOKIE_PREFIX: &str = "hb_p_";
pub const ADMIN_COOKIE: &str = "hb_admin";
pub const COOKIE_MAX_AGE_SECONDS: i64 = crate::config::SESSION_TTL_SECONDS;

pub fn participant_cookie_name(tournament_id: &str) -> String {
    format!("{PARTICIPANT_COOKIE_PREFIX}{tournament_id}")
}

/// Set-Cookie value for a fresh session cookie. HttpOnly; SameSite=Lax;
/// Path=/; Max-Age=43200; Secure only over HTTPS; never Domain.
pub fn session_cookie_value(name: &str, token: &str, secure: bool) -> String {
    let mut value =
        format!("{name}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={COOKIE_MAX_AGE_SECONDS}");
    if secure {
        value.push_str("; Secure");
    }
    value
}

/// Set-Cookie value that hard-clears a cookie (Max-Age=0).
pub fn clear_cookie_value(name: &str, secure: bool) -> String {
    let mut value = format!(
        "{name}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT"
    );
    if secure {
        value.push_str("; Secure");
    }
    value
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for pair in raw.split(';') {
        let pair = pair.trim();
        if let Some(rest) = pair.strip_prefix(name) {
            if let Some(value) = rest.strip_prefix('=') {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

pub fn participant_cookie_token(headers: &HeaderMap, tournament_id: &str) -> Option<String> {
    cookie_value(headers, &participant_cookie_name(tournament_id))
}

pub fn admin_cookie_token(headers: &HeaderMap) -> Option<String> {
    cookie_value(headers, ADMIN_COOKIE)
}

/// Resolve the caller's participant session for one tournament (hash lookup,
/// tournament scope, non-expired, tournament not COMPLETED) with its absolute
/// expiry. 401 UNAUTHORIZED on any miss (T1, cross-tournament isolation).
pub fn require_participant(
    state: &AppState,
    tournament_id: &str,
    headers: &HeaderMap,
) -> Result<(hb_core::domain::ParticipantId, i64), ApiError> {
    let token =
        participant_cookie_token(headers, tournament_id).ok_or_else(ApiError::unauthorized)?;
    state
        .store
        .resolve_participant_session_detailed(tournament_id, &token)
        .map_err(|_| ApiError::unauthorized())
}

/// Resolve the organizer session; 401 ADMIN_UNAUTHORIZED on any miss.
pub fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<String, ApiError> {
    let token = admin_cookie_token(headers).ok_or_else(ApiError::admin_unauthorized)?;
    state
        .store
        .resolve_admin_session(&token)
        .map_err(|_| ApiError::admin_unauthorized())?;
    Ok(token)
}

// ---------------------------------------------------------------------------
// CSRF: same-origin guard for every mutating /api request
// ---------------------------------------------------------------------------

/// Does `origin` (scheme://authority) match the Host header origin, the
/// configured PUBLIC_URL origin or the LAN origin? Case-insensitive scheme +
/// authority comparison, no path, no credential checking.
pub fn origin_allowed(origin: &str, host_header: Option<&str>, state: &AppState) -> bool {
    let origin = origin.trim();
    if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
        return false;
    }
    let mut allowed: Vec<String> = Vec::new();
    if let Some(host) = host_header {
        let host = host.trim();
        if !host.is_empty() {
            allowed.push(format!("http://{host}"));
            allowed.push(format!("https://{host}"));
        }
    }
    if let Some(public) = &state.config.public_url {
        allowed.push(public.clone());
    }
    allowed.push(state.config.lan_origin().unwrap_or_default());
    allowed.push(state.config.qr_base_url());
    allowed
        .into_iter()
        .filter(|candidate| !candidate.is_empty())
        .any(|candidate| candidate.eq_ignore_ascii_case(origin))
}

/// Extract `scheme://authority` from an Origin or Referer header value; None
/// when the value carries no scheme (malformed). The authority ends at the first
/// path, query or fragment separator, so a pathless Referer such as
/// `http://host/?x=1#f` or `http://host?x=1#f` never keeps its `?query` or
/// `#fragment` (B4).
fn origin_of_header(value: &str) -> Option<String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("null") {
        return Some("null".to_string());
    }
    let scheme_end = value.find("://")?;
    let rest = &value[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(value[..scheme_end + 3 + authority_end].to_string())
}

/// Middleware (T8 / B4, FAIL-CLOSED): every POST / PATCH / PUT / DELETE under
/// /api must send `Content-Type: application/json` AND prove its origin.
///
/// A state-changing request is refused with 403 ORIGIN_MISMATCH before any body
/// is read when:
/// - BOTH `Origin` and `Referer` are missing (a browser always sends `Origin`
///   on non-GET requests, so only non-browser clients can hit this);
/// - `Origin` is present but malformed (no `://`, e.g. `evil.example`);
/// - the parsed origin is not this deployment (Host, PUBLIC_URL or LAN origin).
/// A valid `Referer` is accepted only when `Origin` is absent; its query string
/// and fragment are stripped before the comparison.
pub async fn csrf_middleware(
    State(state): State<std::sync::Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let is_mutating = matches!(
        req.method(),
        &axum::http::Method::POST
            | &axum::http::Method::PATCH
            | &axum::http::Method::PUT
            | &axum::http::Method::DELETE
    );
    if is_mutating && req.uri().path().starts_with("/api/") {
        let headers = req.headers().clone();
        let content_type_ok = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false);
        if !content_type_ok {
            return ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_MEDIA_TYPE",
                "Mutations must send application/json.",
            )
            .into_response();
        }
        // Origin wins over Referer; a present-but-malformed Origin is refused even
        // when a valid Referer accompanies it (fail closed, never fall through).
        let origin_header = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        let referer_header = headers.get(header::REFERER).and_then(|v| v.to_str().ok());
        let origin: String = match origin_header {
            Some(raw) => match origin_of_header(raw) {
                Some(origin) => origin,
                None => return ApiError::origin_mismatch().into_response(),
            },
            None => match referer_header {
                Some(raw) => match origin_of_header(raw) {
                    Some(origin) => origin,
                    None => return ApiError::origin_mismatch().into_response(),
                },
                // Neither Origin nor Referer: no proof of origin -> refuse.
                None => return ApiError::origin_mismatch().into_response(),
            },
        };
        if !origin_allowed(
            &origin,
            headers.get(header::HOST).and_then(|v| v.to_str().ok()),
            &state,
        ) {
            return ApiError::origin_mismatch().into_response();
        }
    }
    next.run(req).await
}

// ---------------------------------------------------------------------------
// Security headers on every response
// ---------------------------------------------------------------------------

/// Strict CSP (spec 06 section 3.3 / B16). No unsafe-inline or unsafe-eval for
/// scripts; the only tolerated exception is `style-src 'self' 'unsafe-inline'`
/// for React inline styles, asserted by T7.
pub const CSP_HEADER: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
pub const CSP_HEADER_DEMO: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'self'";

/// Strict headers on every response, plus `Cache-Control: no-store` on every
/// /api/* and /r/* response (static assets manage their own caching).
pub async fn security_headers_middleware(
    State(state): State<std::sync::Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    let csp = if state.config.demo_mode {
        CSP_HEADER_DEMO
    } else {
        CSP_HEADER
    };
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(csp),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static(if state.config.demo_mode {
            "SAMEORIGIN"
        } else {
            "DENY"
        }),
    );
    let sensitive = path.starts_with("/api/") || path.starts_with("/r/");
    if sensitive {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

// ---------------------------------------------------------------------------
// Identity-free rate limits (in-memory, never persisted, never IP-keyed)
// ---------------------------------------------------------------------------

/// Token bucket keyed by an opaque string (tournament id or a fixed global
/// slot). Values live only in process memory and vanish on restart.
pub struct TokenBucket {
    capacity: f64,
    refill_per_second: f64,
    buckets: Mutex<HashMap<String, Bucket>>,
}

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    last_refill: Instant,
}

impl TokenBucket {
    pub fn new(capacity: u32, refill_per_second: f64) -> Self {
        TokenBucket {
            capacity: f64::from(capacity),
            refill_per_second,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Try to take one token; Err carries the Retry-After duration.
    pub fn try_take(&self, key: &str) -> Result<(), Duration> {
        let mut buckets = self.buckets.lock().expect("token bucket mutex poisoned");
        let now = Instant::now();
        let bucket = buckets.entry(key.to_string()).or_insert(Bucket {
            tokens: self.capacity,
            last_refill: now,
        });
        let elapsed = now
            .saturating_duration_since(bucket.last_refill)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.refill_per_second).min(self.capacity);
        bucket.last_refill = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            let needed = (1.0 - bucket.tokens) / self.refill_per_second;
            Err(Duration::from_secs_f64(needed.max(0.05)))
        }
    }
}

/// Identity-free global login backoff: 5 consecutive failures lock login
/// attempts out for `base`, doubling per extra failure up to `max`; the first
/// success resets everything. No addresses, no usernames - just a counter.
pub struct LoginBackoff {
    failures: Mutex<u32>,
    locked_until: Mutex<Option<Instant>>,
    base: Duration,
    max: Duration,
}

impl LoginBackoff {
    pub fn new(base_ms: u64, max_ms: u64) -> Self {
        LoginBackoff {
            failures: Mutex::new(0),
            locked_until: Mutex::new(None),
            base: Duration::from_millis(base_ms.max(1)),
            max: Duration::from_millis(max_ms.max(base_ms.max(1))),
        }
    }

    /// Ok while the organizer may attempt a login; Err is the Retry-After.
    pub fn check(&self) -> Result<(), Duration> {
        let locked = self.locked_until.lock().expect("backoff mutex poisoned");
        if let Some(until) = *locked {
            let now = Instant::now();
            if now < until {
                return Err(until.saturating_duration_since(now));
            }
        }
        Ok(())
    }

    pub fn record_failure(&self) {
        let mut failures = self.failures.lock().expect("backoff mutex poisoned");
        *failures += 1;
        if *failures >= 5 {
            let exponent = (*failures - 5) as u32;
            let delay = self
                .base
                .saturating_mul(2u32.saturating_pow(exponent))
                .min(self.max);
            *self.locked_until.lock().expect("backoff mutex poisoned") =
                Some(Instant::now() + delay);
        }
    }

    pub fn reset(&self) {
        *self.failures.lock().expect("backoff mutex poisoned") = 0;
        *self.locked_until.lock().expect("backoff mutex poisoned") = None;
    }
}

/// Validation error of hb-core surfaced through the store's DomainValidation
/// variant - re-exported here so route code stays terse.
pub fn validation_message(err: &ValidationError) -> String {
    err.to_string()
}
