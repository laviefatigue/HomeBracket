//! The HTTP + SSE transport: every route web/src/api.ts calls, wired onto
//! hb-store ops. This module holds zero SQL and zero domain rules - it maps
//! requests onto store calls, wraps results in the canonical wire shapes of
//! hb-core::dto / web/src/contracts.ts, publishes SSE strictly after commit,
//! and serves the static web shell with SPA fallback (C10: /r/:code does no
//! database read at all).

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hb_core::domain::{
    Format, MatchId, MatchStatus, Outcome, ParticipantId, RoundStatus, TournamentStatus,
};
use hb_core::dto::{
    AdminSessionResponse, AdminSettings, AdminSnapshot, AdminSnapshotEnvelope,
    CancelSubmitResponse, HealthResponse, HealthStatus, JoinResponse, Limits, MatchView,
    ParticipantSessionView, RecoveryRedeemResponse, RecoveryView, ReportResponse, RoundRef,
    ServerConfigResponse, SnapshotEnvelope, TournamentSnapshot, TournamentSummary,
};
use hb_store::Store;
use hb_store::ops::{
    CreatePresetParams, CreateTournamentParams, UpdatePresetParams, UpdateTournamentParams,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{
    ApiError, JsonBody, admin_cookie_token, clear_cookie_value, participant_cookie_name,
    participant_cookie_token, require_admin, require_participant, session_cookie_value,
};
use crate::config::{BODY_LIMIT_BYTES, RECOVERY_TTL_SECONDS, SESSION_TTL_SECONDS};
use crate::sse::{HubMessage, SseSlot};
use crate::{AppState, GLOBAL_JOIN_SLOT, qr};

// ---------------------------------------------------------------------------
// Request bodies (deny_unknown_fields everywhere, spec 02 section 5)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyBody {}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemoPhoneSessionRequest {
    pub participant_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportRequest {
    pub outcome: Outcome,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRedeemRequest {
    pub code: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminLoginRequest {
    pub passcode: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasscodeChangeRequest {
    pub new_passcode: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTournamentRequest {
    pub name: String,
    pub series_tag: Option<String>,
    pub format: Option<Format>,
    pub round_count: Option<u32>,
    pub top_cut_size: Option<u32>,
    /// B13 (C8): stored, cloned and shown in Manager; constrains no pairing.
    /// B13 (C8): stored, cloned and shown in Manager; constrains no pairing.
    pub tables_count: Option<u32>,
    pub max_participants: Option<u32>,
    pub preset_id: Option<String>,
    pub open_registration: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateTournamentRequest {
    pub name: Option<String>,
    /// string | null | absent on the wire: null clears, absent keeps.
    pub series_tag: Option<Value>,
    pub round_count: Option<u32>,
    pub top_cut_size: Option<u32>,
    pub max_participants: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameRequest {
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConcludeRequest {
    pub force: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartTournamentRequest {
    pub seed: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteEventRequest {
    pub confirm_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveRequest {
    pub winner_id: String,
    pub reason: String,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByeSwapRequest {
    pub participant_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwapSeatRef {
    pub match_id: String,
    pub slot: u8,
}

impl SwapSeatRef {
    fn validated(&self) -> Result<(String, u8), ApiError> {
        if self.slot > 1 {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "slot must be 0 or 1",
            ));
        }
        Ok((self.match_id.clone(), self.slot))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwapRoundSeatsRequest {
    pub seat_a: SwapSeatRef,
    pub seat_b: SwapSeatRef,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CounterCheckinRequest {
    pub display_name: String,
    pub record_attendance: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TallyRequest {
    pub participant_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualAttendanceRequest {
    pub display_alias: String,
    pub tournament_id: String,
    pub participant_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeRegularsRequest {
    pub source_id: String,
    pub target_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatchRequest {
    pub regulars_retention_days: Option<u32>,
    pub tournament_retention_days: Option<u32>,
    pub controller_display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePresetRequest {
    pub name: String,
    pub format: Format,
    pub swiss_rounds: Option<u32>,
    pub top_cut_size: Option<u32>,
    pub tables_count: Option<u32>,
    pub series_tag: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePresetRequest {
    pub name: Option<String>,
    pub format: Option<Format>,
    /// 0 clears the field on the wire.
    pub swiss_rounds: Option<u32>,
    pub top_cut_size: Option<u32>,
    pub tables_count: Option<u32>,
    pub series_tag: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPresetRequest {
    pub name: Option<String>,
    pub series_tag: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvPinRequest {
    pub tournament_id: String,
}

/// Cookie-scoped viewer context captured once per request / SSE connection.
/// The raw token lives only in memory: the SSE stream re-verifies it on every
/// revision tick (B8) and never logs or serializes it.
#[derive(Clone, Debug)]
pub struct SessionContext {
    pub participant: ParticipantId,
    pub expires_at: i64,
    pub(crate) token: String,
}

// ---------------------------------------------------------------------------
// Response plumbing
// ---------------------------------------------------------------------------

fn internal() -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL_ERROR",
        "Something went wrong on our side.",
    )
}

fn match_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "MATCH_NOT_FOUND", "Match not found.")
}

fn regular_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "REGULAR_NOT_FOUND",
        "Regular not found.",
    )
}

fn rate_limited(wait: Duration) -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "RATE_LIMITED",
        "Too many attempts; slow down and try again shortly.",
    )
    .with_retry_after(wait)
}

fn sse_capacity() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SSE_CAPACITY",
        "Too many live connections; retry shortly.",
    )
    .with_retry_after(Duration::from_secs(5))
}

fn ok_json<T: Serialize>(value: &T) -> Response {
    (StatusCode::OK, Json(value)).into_response()
}

fn serialize<T: Serialize>(value: &T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|_| internal())
}

fn store(state: &AppState) -> &Store {
    &state.store
}

fn set_cookie(response: Response, cookie: &str) -> Response {
    let mut response = response;
    if let Ok(value) = HeaderValue::from_str(cookie) {
        response.headers_mut().append(SET_COOKIE, value);
    }
    response
}

fn request_is_https(headers: &HeaderMap, state: &AppState) -> bool {
    if state.config.trust_forwarded_proto {
        if let Some(proto) = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
        {
            return proto.trim().eq_ignore_ascii_case("https");
        }
    }
    false
}

fn cookie_secure(state: &AppState, headers: &HeaderMap) -> bool {
    state.config.cookie_secure(request_is_https(headers, state))
}

fn base_origin(state: &AppState) -> String {
    state.config.qr_base_url()
}

/// Publish a revision bump (plus tournament.completed on conclusion) strictly
/// after the store transaction committed. before = state before the mutation.
fn publish_mutation(
    state: &AppState,
    tournament_id: &str,
    before: Option<TournamentStatus>,
    summary: &TournamentSummary,
) {
    state.sse.publish(HubMessage::Revision {
        tournament_id: tournament_id.to_string(),
        revision: summary.revision,
    });
    if summary.state == TournamentStatus::Completed && before != Some(TournamentStatus::Completed) {
        state.sse.publish(HubMessage::Completed {
            tournament_id: tournament_id.to_string(),
            revision: summary.revision,
            completed_at: summary
                .completed_at
                .unwrap_or_else(|| store(state).now_ms()),
        });
    }
}

/// Publish one committed revision per affected tournament (B6: Forget touches
/// every roster an alias was linked to).
fn publish_revisions(state: &AppState, tournament_ids: &[String]) {
    for tournament_id in tournament_ids {
        if let Ok(summary) = store(state).get_tournament(tournament_id) {
            state.sse.publish(HubMessage::Revision {
                tournament_id: tournament_id.clone(),
                revision: summary.revision,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Wire-shape builders shared with sse.rs
// ---------------------------------------------------------------------------

/// ParticipantSessionView { participant, session_expires_at, current_round,
/// current_match, bye } derived from the authoritative snapshot.
fn session_view(
    snapshot: &TournamentSnapshot,
    participant_id: &str,
    expires_at: i64,
) -> Result<ParticipantSessionView, ApiError> {
    let participant = snapshot
        .participants
        .iter()
        .find(|p| p.id == participant_id)
        .ok_or_else(internal)?;
    let active = snapshot
        .rounds
        .iter()
        .find(|r| r.status == RoundStatus::Active);
    let current_match = active.and_then(|r| {
        r.matches
            .iter()
            .find(|m| m.seats.iter().any(|s| s.participant_id == participant_id))
    });
    let bye = current_match
        .map(|m| m.status == MatchStatus::Bye)
        .unwrap_or(false);
    Ok(ParticipantSessionView {
        participant: participant.clone(),
        session_expires_at: expires_at,
        current_round: active.map(|r| RoundRef {
            id: r.id.clone(),
            number: r.number,
            stage: r.stage,
        }),
        current_match: current_match.cloned(),
        bye,
    })
}

/// SnapshotEnvelope { tournament_id, revision, snapshot, me } - the HTTP snapshot
/// body and the SSE `snapshot` data on a tournament stream.
pub(crate) fn build_tournament_envelope(
    state: &AppState,
    tournament_id: &str,
    me: Option<&SessionContext>,
) -> Result<SnapshotEnvelope, ApiError> {
    let summary = store(state).get_tournament(tournament_id)?;
    let snapshot = store(state).get_snapshot(tournament_id, me.map(|ctx| &ctx.participant))?;
    let me_view = match me {
        Some(ctx) => Some(session_view(
            &snapshot,
            ctx.participant.as_str(),
            ctx.expires_at,
        )?),
        None => None,
    };
    Ok(SnapshotEnvelope {
        tournament_id: Some(tournament_id.to_string()),
        revision: summary.revision,
        snapshot: Some(snapshot),
        me: me_view,
    })
}

/// TV envelope: the pinned tournament, or a null snapshot when nothing is
/// pinned (the TV surface shows its idle screen).
pub(crate) fn build_tv_envelope(state: &AppState) -> Result<SnapshotEnvelope, ApiError> {
    Ok(match store(state).get_tv_pinned()? {
        Some(summary) => {
            let snapshot = store(state).get_snapshot(&summary.id, None)?;
            SnapshotEnvelope {
                tournament_id: Some(summary.id),
                revision: summary.revision,
                snapshot: Some(snapshot),
                me: None,
            }
        }
        None => SnapshotEnvelope {
            tournament_id: None,
            revision: 0,
            snapshot: None,
            me: None,
        },
    })
}

/// Admin stream/list snapshot: { tournaments: [...] }.
pub(crate) fn build_admin_list_json(state: &AppState) -> Result<AdminSnapshot, ApiError> {
    Ok(AdminSnapshot {
        tournaments: store(state).list_tournaments(None, None)?,
    })
}

/// AdminSnapshotEnvelope for GET /api/admin/tournaments/:id.
fn admin_envelope(
    state: &AppState,
    tournament_id: &str,
) -> Result<AdminSnapshotEnvelope, ApiError> {
    let summary = store(state).get_tournament(tournament_id)?;
    let snapshot = store(state).get_snapshot(tournament_id, None)?;
    let metrics = store(state).admin_metrics(tournament_id)?;
    Ok(AdminSnapshotEnvelope {
        tournament_id: tournament_id.to_string(),
        revision: summary.revision,
        snapshot,
        submissions_by_match: metrics.submissions_by_match.into_iter().collect(),
        active_participant_sessions: metrics.active_participant_sessions,
        active_recovery_tokens: metrics.active_recovery_tokens,
    })
}

/// RecoveryView { id, url, svg, expires_at } - the QR is generated locally.
fn recovery_view(state: &AppState, code: &str) -> Result<RecoveryView, ApiError> {
    let url = format!("{}/r/{}", base_origin(state), code);
    let svg = qr::svg_for_url(&url).map_err(|_| internal())?;
    Ok(RecoveryView {
        id: code.to_string(),
        url,
        svg,
        expires_at: store(state).now_ms() + RECOVERY_TTL_SECONDS * 1000,
    })
}

fn find_match_in<'a>(snapshot: &'a TournamentSnapshot, match_id: &str) -> Option<&'a MatchView> {
    snapshot
        .rounds
        .iter()
        .flat_map(|r| r.matches.iter())
        .find(|m| m.id == match_id)
}

fn fresh_match_view(
    state: &AppState,
    tournament_id: &str,
    match_id: &str,
) -> Result<MatchView, ApiError> {
    let snapshot = store(state).get_snapshot(tournament_id, None)?;
    find_match_in(&snapshot, match_id)
        .cloned()
        .ok_or_else(match_not_found)
}

// ---------------------------------------------------------------------------
// Public endpoints
// ---------------------------------------------------------------------------

async fn health() -> Response {
    ok_json(&HealthResponse {
        status: HealthStatus::Ok,
        version: env!("CARGO_PKG_VERSION").into(),
        schema_version: 1,
    })
}

async fn app_config(State(state): State<Arc<AppState>>) -> Response {
    let controller = store(&state)
        .get_setting("controller_display_name")
        .ok()
        .flatten()
        .filter(|value| !value.is_empty());
    let base = base_origin(&state);
    let mut response = ok_json(&ServerConfigResponse {
        api_version: hb_core::dto::CONTRACT_VERSION,
        public_url: base.clone(),
        lan_url: state.config.lan_origin(),
        join_url: format!("{base}/join"),
        tv_url: format!("{base}/tv"),
        admin_url: format!("{base}/admin"),
        controller_display_name: controller,
        limits: Limits {
            max_participants_default: 64,
            max_participants_hard: 256,
            max_display_name_graphemes: hb_core::validation::DISPLAY_NAME_MAX_GRAPHEMES as u32,
            max_tournament_name_graphemes: hb_core::validation::TOURNAMENT_NAME_MAX_CHARS as u32,
            max_series_tag_graphemes: hb_core::validation::SERIES_TAG_MAX_CHARS as u32,
            max_preset_name_graphemes: hb_core::validation::PRESET_NAME_MAX_CHARS as u32,
            session_ttl_seconds: SESSION_TTL_SECONDS,
            recovery_ttl_seconds: RECOVERY_TTL_SECONDS,
            sse_global_max: state.config.sse_global_max as u32,
            sse_per_tournament_max: state.config.sse_per_tournament_max as u32,
            sse_per_session_max: state.config.sse_per_session_max as u32,
        },
        formats: vec![Format::SwissTopCut, Format::SingleElimination],
        export_version: "1.0".into(),
    });
    if state.config.demo_mode {
        response
            .headers_mut()
            .insert("x-homebracket-demo", HeaderValue::from_static("1"));
    }
    response
}

async fn joinable(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let events = store(&state).get_public_active()?;
    Ok(ok_json(&events))
}

/// What the browser's `hb_p_<tid>` cookie means right now (B8).
enum CookieState {
    /// No cookie presented: an anonymous viewer, nothing to clear.
    Absent,
    /// A live session for this tournament.
    Live(SessionContext),
    /// A cookie that is invalid, revoked, expired, or whose tournament is COMPLETED.
    Dead,
}

fn cookie_state(state: &AppState, tournament_id: &str, headers: &HeaderMap) -> CookieState {
    let Some(token) = participant_cookie_token(headers, tournament_id) else {
        return CookieState::Absent;
    };
    match store(state).resolve_participant_session_detailed(tournament_id, &token) {
        Ok((participant, expires_at)) => CookieState::Live(SessionContext {
            participant,
            expires_at,
            token,
        }),
        Err(_) => CookieState::Dead,
    }
}

/// Resolve the viewer's session context if a live cookie is present; a dead
/// cookie means an anonymous viewer (never a 401 on public GETs).
fn session_context(
    state: &AppState,
    tournament_id: &str,
    headers: &HeaderMap,
) -> Option<SessionContext> {
    match cookie_state(state, tournament_id, headers) {
        CookieState::Live(ctx) => Some(ctx),
        _ => None,
    }
}

/// B8: a dead `hb_p_<tid>` cookie is cleared with `Set-Cookie: hb_p_<tid>=;
/// HttpOnly; SameSite=Lax; Path=/; Max-Age=0` (+ Secure over HTTPS), so the browser
/// drops it instead of re-sending a credential that can never work again.
fn clear_dead_participant_cookie(
    response: Response,
    state: &AppState,
    tournament_id: &str,
    headers: &HeaderMap,
) -> Response {
    set_cookie(
        response,
        &clear_cookie_value(
            &participant_cookie_name(tournament_id),
            cookie_secure(state, headers),
        ),
    )
}

async fn tournament_snapshot(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let cookie = cookie_state(&state, &tournament_id, &headers);
    let envelope = build_tournament_envelope(
        &state,
        &tournament_id,
        match &cookie {
            CookieState::Live(ctx) => Some(ctx),
            _ => None,
        },
    )?;
    let response = ok_json(&envelope);
    Ok(match cookie {
        CookieState::Dead => {
            clear_dead_participant_cookie(response, &state, &tournament_id, &headers)
        }
        _ => response,
    })
}

async fn tournament_session(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    match cookie_state(&state, &tournament_id, &headers) {
        CookieState::Live(ctx) => {
            let snapshot = store(&state).get_snapshot(&tournament_id, Some(&ctx.participant))?;
            let view = session_view(&snapshot, ctx.participant.as_str(), ctx.expires_at)?;
            Ok(ok_json(&view))
        }
        CookieState::Absent => Err(ApiError::unauthorized()),
        CookieState::Dead => {
            let response = ApiError::unauthorized().into_response();
            Ok(clear_dead_participant_cookie(
                response,
                &state,
                &tournament_id,
                &headers,
            ))
        }
    }
}

async fn tournament_join(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<JoinRequest>,
) -> Result<Response, ApiError> {
    let secure = cookie_secure(&state, &headers);
    let cookie_name = participant_cookie_name(&tournament_id);
    // Already joined with a live cookie: rotate the session (no revision).
    if let CookieState::Live(ctx) = cookie_state(&state, &tournament_id, &headers) {
        let mint = store(&state).rotate_participant_session(&tournament_id, &ctx.participant)?;
        let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
        let joined = snapshot
            .participants
            .iter()
            .find(|p| p.id == ctx.participant.as_str())
            .cloned()
            .ok_or_else(ApiError::unauthorized)?;
        let payload = JoinResponse {
            participant: joined,
            tournament_id: tournament_id.clone(),
            session_expires_at: mint.expires_at,
            already_joined: true,
        };
        return Ok(set_cookie(
            ok_json(&payload),
            &session_cookie_value(&cookie_name, &mint.token, secure),
        ));
    }
    // Fresh join behind BOTH identity-free limiters (spec 06 section 4.1): the
    // per-tournament burst and the global 60/min slot (B16). Neither is keyed by
    // address or browser.
    state
        .limits
        .join
        .try_take(&tournament_id)
        .map_err(rate_limited)?;
    state
        .limits
        .join_global
        .try_take(GLOBAL_JOIN_SLOT)
        .map_err(rate_limited)?;
    let outcome = store(&state).join_tournament(&tournament_id, &body.display_name)?;
    let expires_at = store(&state).now_ms() + SESSION_TTL_SECONDS * 1000;
    let payload = JoinResponse {
        participant: outcome.participant,
        tournament_id: tournament_id.clone(),
        session_expires_at: expires_at,
        already_joined: false,
    };
    let summary = store(&state).get_tournament(&tournament_id)?;
    publish_mutation(
        &state,
        &tournament_id,
        Some(TournamentStatus::Lobby),
        &summary,
    );
    Ok(set_cookie(
        (StatusCode::CREATED, Json(&payload)).into_response(),
        &session_cookie_value(&cookie_name, &outcome.session_token, secure),
    ))
}

async fn tournament_leave(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let secure = cookie_secure(&state, &headers);
    let cookie = clear_cookie_value(&participant_cookie_name(&tournament_id), secure);
    let mut left = false;
    if let CookieState::Live(ctx) = cookie_state(&state, &tournament_id, &headers) {
        // B12: only the session + unredeemed tokens are severed; the roster row,
        // the revision and the audit log are untouched, and no SSE is published.
        store(&state).leave_tournament(&tournament_id, &ctx.participant)?;
        left = true;
    }
    Ok(set_cookie(ok_json(&json!({ "left": left })), &cookie))
}

async fn tournament_expire(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let secure = cookie_secure(&state, &headers);
    let cookie = clear_cookie_value(&participant_cookie_name(&tournament_id), secure);
    if let CookieState::Live(ctx) = cookie_state(&state, &tournament_id, &headers) {
        store(&state).revoke_participant_sessions(&tournament_id, &ctx.participant)?;
    }
    Ok(set_cookie(ok_json(&json!({ "expired": true })), &cookie))
}

/// POST /api/t/:id/matches/:mid/report - body { outcome, expected_revision? }.
/// The participant id never comes from the body: WIN reports the caller, LOSS
/// reports the opponent seated in this two-seat match. Zero spoofable fields.
/// `expected_revision` is enforced INSIDE the store transaction (B14), so a
/// stale client gets 409 STALE_REVISION and nothing is written.
async fn match_report(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, match_id)): Path<(String, String)>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<ReportRequest>,
) -> Result<Response, ApiError> {
    let (caller, _) = require_participant(&state, &tournament_id, &headers)?;
    let before_state = store(&state).get_tournament(&tournament_id)?.state;
    let snapshot = store(&state).get_snapshot(&tournament_id, Some(&caller))?;
    let winner = match body.outcome {
        Outcome::Win => caller.clone(),
        Outcome::Loss => {
            let seated = find_match_in(&snapshot, &match_id).ok_or_else(match_not_found)?;
            if !seated
                .seats
                .iter()
                .any(|s| s.participant_id == caller.as_str())
            {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "NOT_SEATED",
                    "You are not seated in this match.",
                ));
            }
            let other = seated
                .seats
                .iter()
                .find(|s| s.participant_id != caller.as_str())
                .map(|s| s.participant_id.clone())
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::CONFLICT,
                        "MATCH_NOT_REPORTABLE",
                        "A BYE match takes no report.",
                    )
                })?;
            ParticipantId::new(other)
        }
    };
    // WIN callers are seat-checked by the store (cross-match reports -> 403).
    store(&state).submit_match_result(
        &tournament_id,
        &match_id,
        &caller,
        &winner,
        body.expected_revision,
    )?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    // The response match view is caller-scoped so my_submission is present.
    let snapshot = store(&state).get_snapshot(&tournament_id, Some(&caller))?;
    let view = find_match_in(&snapshot, &match_id)
        .cloned()
        .ok_or_else(match_not_found)?;
    let submission = view.my_submission.clone().ok_or_else(internal)?;
    publish_mutation(&state, &tournament_id, Some(before_state), &summary);
    Ok(ok_json(&ReportResponse {
        match_view: view,
        submission,
        revision: summary.revision,
    }))
}

/// POST /api/t/:id/matches/:mid/cancel-submit (C3). The store checks the
/// caller's seat BEFORE the match status (B5) and reports whether a vote was
/// actually deleted; a revision is published ONLY then - an idempotent no-op
/// (the caller holds no pending vote) must not produce a spurious SSE frame.
async fn match_cancel_submit(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, match_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (caller, _) = require_participant(&state, &tournament_id, &headers)?;
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    let outcome = store(&state).cancel_match_submission(&tournament_id, &match_id, &caller)?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    let snapshot = store(&state).get_snapshot(&tournament_id, Some(&caller))?;
    let view = find_match_in(&snapshot, &match_id)
        .cloned()
        .ok_or_else(match_not_found)?;
    if outcome.deleted {
        publish_mutation(&state, &tournament_id, Some(summary_before.state), &summary);
    }
    Ok(ok_json(&CancelSubmitResponse {
        match_view: view,
        revision: summary.revision,
    }))
}

async fn recovery_redeem(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<RecoveryRedeemRequest>,
) -> Result<Response, ApiError> {
    // Identity-free global limiter (spec 06: burst 10/min).
    state
        .limits
        .redeem
        .try_take("global")
        .map_err(rate_limited)?;
    let secure = cookie_secure(&state, &headers);
    let (tournament_id, participant, session_token) = store(&state)
        .redeem_recovery_token(&body.code)
        .map_err(|err| match err {
            // C9 / B10: byte-identical external body for every refusal cause.
            hb_store::StoreError::RecoveryUnavailable => ApiError::recovery_unavailable(),
            other => ApiError::from(other),
        })?;
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    let display_name = snapshot
        .participants
        .iter()
        .find(|p| p.id == participant.as_str())
        .map(|p| p.display_name.clone())
        .ok_or_else(ApiError::recovery_unavailable)?;
    let payload = RecoveryRedeemResponse {
        tournament_id: tournament_id.clone(),
        participant_id: participant.as_str().to_string(),
        display_name,
        session_expires_at: store(&state).now_ms() + SESSION_TTL_SECONDS * 1000,
    };
    let cookie = session_cookie_value(
        &participant_cookie_name(&tournament_id),
        &session_token,
        secure,
    );
    Ok(set_cookie(ok_json(&payload), &cookie))
}

// ---------------------------------------------------------------------------
// QR endpoints (server-side SVG, zero external requests)
// ---------------------------------------------------------------------------

fn qr_response(payload: &str) -> Response {
    match qr::svg_for_url(payload) {
        Ok(svg) => (
            [
                (CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
                (CACHE_CONTROL, "no-store"),
            ],
            svg,
        )
            .into_response(),
        Err(_) => internal().into_response(),
    }
}

fn qr_base(state: &AppState, lan: bool) -> String {
    if lan {
        state.config.lan_or_base()
    } else {
        base_origin(state)
    }
}

async fn join_qr(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let base = qr_base(
        &state,
        query.get("base").map(|v| v == "lan").unwrap_or(false),
    );
    qr_response(&format!("{base}/join"))
}

async fn tournament_join_qr(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    store(&state).get_tournament(&tournament_id)?;
    let base = qr_base(
        &state,
        query.get("base").map(|v| v == "lan").unwrap_or(false),
    );
    Ok(qr_response(&format!("{base}/t/{tournament_id}/join")))
}

async fn tv_qr(State(state): State<Arc<AppState>>) -> Response {
    qr_response(&format!("{}/tv", base_origin(&state)))
}

// ---------------------------------------------------------------------------
// SSE endpoints
// ---------------------------------------------------------------------------

fn sse_response<S>(stream: Sse<S>) -> Response
where
    S: futures_util::Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    let mut response = stream.into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

async fn tournament_events(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    store(&state).get_tournament(&tournament_id)?;
    let me = session_context(&state, &tournament_id, &headers);
    let session_key = participant_cookie_token(&headers, &tournament_id);
    let slot: SseSlot = state
        .sse
        .acquire(Some(&tournament_id), session_key.as_deref())
        .map_err(|_| sse_capacity())?;
    Ok(sse_response(crate::sse::tournament_sse(
        Arc::clone(&state),
        tournament_id,
        me,
        slot,
    )))
}

async fn tv_snapshot(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    Ok(ok_json(&build_tv_envelope(&state)?))
}

async fn tv_events(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let slot: SseSlot = state.sse.acquire(None, None).map_err(|_| sse_capacity())?;
    Ok(sse_response(crate::sse::tv_sse(state, slot)))
}

// ---------------------------------------------------------------------------
// Admin: session
// ---------------------------------------------------------------------------

async fn admin_session_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let expires_at = store(&state).now_ms() + SESSION_TTL_SECONDS * 1000;
    Ok(ok_json(
        &json!({ "authenticated": true, "expires_at": expires_at }),
    ))
}

async fn admin_session_post(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<AdminLoginRequest>,
) -> Result<Response, ApiError> {
    // Identity-free global lockout first (T12): no address, no username.
    if let Err(wait) = state.login_backoff.check() {
        return Err(rate_limited(wait));
    }
    let secure = cookie_secure(&state, &headers);
    // B9: when the caller already holds an hb_admin cookie, that old session row
    // is revoked in the SAME transaction as the fresh mint (rotation, never
    // accumulation).
    let previous = admin_cookie_token(&headers);
    match store(&state).create_admin_session_rotating(&body.passcode, previous.as_deref()) {
        Ok(token) => {
            state.login_backoff.reset();
            let payload = AdminSessionResponse {
                authenticated: true,
                expires_at: store(&state).now_ms() + SESSION_TTL_SECONDS * 1000,
            };
            let cookie = session_cookie_value(crate::auth::ADMIN_COOKIE, &token, secure);
            Ok(set_cookie(ok_json(&payload), &cookie))
        }
        Err(hb_store::StoreError::Unauthorized | hb_store::StoreError::SessionInvalid) => {
            state.login_backoff.record_failure();
            Err(ApiError::admin_unauthorized())
        }
        Err(err) => Err(ApiError::from(err)),
    }
}

async fn admin_session_leave(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let secure = cookie_secure(&state, &headers);
    if let Some(token) = admin_cookie_token(&headers) {
        let _ = store(&state).revoke_admin_session(&token);
    }
    let cookie = clear_cookie_value(crate::auth::ADMIN_COOKIE, secure);
    Ok(set_cookie(
        ok_json(&json!({ "authenticated": false })),
        &cookie,
    ))
}

async fn admin_passcode_change(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<PasscodeChangeRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    // B9: an identical passcode leaves the stored hash AND every session untouched;
    // a different one is rehashed and EVERY admin session is hard-deleted in the
    // same transaction, so no organizer cookie survives a passcode change.
    let changed = store(&state).set_admin_passcode_as(&body.new_passcode, "ORGANIZER")?;
    let secure = cookie_secure(&state, &headers);
    let cookie = clear_cookie_value(crate::auth::ADMIN_COOKIE, secure);
    Ok(set_cookie(ok_json(&json!({ "changed": changed })), &cookie))
}

// ---------------------------------------------------------------------------
// Admin: tournaments
// ---------------------------------------------------------------------------

fn parse_state_filter(raw: Option<&String>) -> Result<Option<TournamentStatus>, ApiError> {
    match raw.map(String::as_str) {
        None | Some("") => Ok(None),
        Some("LOBBY") => Ok(Some(TournamentStatus::Lobby)),
        Some("IN_PROGRESS") => Ok(Some(TournamentStatus::InProgress)),
        Some("COMPLETED") => Ok(Some(TournamentStatus::Completed)),
        Some(other) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            format!("unknown state filter {other:?}"),
        )),
    }
}

fn parse_usize(raw: Option<&String>, field: &str) -> Result<Option<usize>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => value.parse().map(Some).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                format!("{field} must be a number"),
            )
        }),
    }
}

async fn admin_tournaments_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let status = parse_state_filter(query.get("state"))?;
    let series_tag = query
        .get("series_tag")
        .filter(|v| !v.is_empty())
        .map(String::as_str);
    let mut tournaments = store(&state).list_tournaments(series_tag, status)?;
    if let Some(offset) = parse_usize(query.get("offset"), "offset")? {
        tournaments = tournaments.into_iter().skip(offset).collect();
    }
    if let Some(limit) = parse_usize(query.get("limit"), "limit")? {
        tournaments.truncate(limit);
    }
    Ok(ok_json(&json!({ "tournaments": serialize(&tournaments)? })))
}

async fn admin_tournaments_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<CreateTournamentRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary = store(&state).create_tournament(CreateTournamentParams {
        name: body.name,
        series_tag: body.series_tag,
        format: body.format,
        round_count: body.round_count,
        top_cut_size: body.top_cut_size,
        // B13 (C8): tables_count is a tournament attribute, stored, cloned and
        // shown in Manager; it constrains no pairing.
        tables_count: body.tables_count,
        max_participants: body.max_participants,
        preset_id: body.preset_id,
        pin_to_tv: false,
    })?;
    if body.open_registration == Some(false) {
        let _ = store(&state).update_tournament(
            &summary.id,
            UpdateTournamentParams {
                registration_open: Some(false),
                ..UpdateTournamentParams::default()
            },
        )?;
    }
    let summary = store(&state).get_tournament(&summary.id)?;
    state.sse.publish(HubMessage::Revision {
        tournament_id: summary.id.clone(),
        revision: summary.revision,
    });
    Ok(ok_json(&json!({ "tournament": serialize(&summary)? })))
}

async fn admin_tournament_get(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    Ok(ok_json(&admin_envelope(&state, &tournament_id)?))
}

async fn admin_tournament_patch(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<UpdateTournamentRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let series_tag = match body.series_tag {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(raw)) => Some(Some(raw)),
        Some(_) => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "series_tag must be a string or null",
            ));
        }
    };
    let summary = store(&state).update_tournament(
        &tournament_id,
        UpdateTournamentParams {
            name: body.name,
            series_tag,
            round_count: body.round_count,
            top_cut_size: body.top_cut_size,
            max_participants: body.max_participants,
            registration_open: None,
        },
    )?;
    publish_mutation(
        &state,
        &tournament_id,
        Some(TournamentStatus::Lobby),
        &summary,
    );
    Ok(ok_json(&json!({ "tournament": serialize(&summary)? })))
}

async fn admin_tournament_delete(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<DeleteEventRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let was_pinned = store(&state)
        .get_tv_pinned()
        .ok()
        .flatten()
        .map(|pinned| pinned.id == tournament_id)
        .unwrap_or(false);
    store(&state).delete_tournament(&tournament_id, &body.confirm_name)?;
    if was_pinned {
        state.sse.publish(HubMessage::TvPinned {
            tournament_id: None,
            revision: 0,
            pinned_at: None,
        });
    }
    Ok(ok_json(&json!({ "deleted": true })))
}

/// POST /api/admin/tournaments/:id/clone - "Run Again" (AC-N7, B13). A fresh
/// LOBBY event with the source's settings: format, round_count, top_cut_size,
/// tables_count, max_participants, series_tag and preset link are copied; the
/// roster starts EMPTY and zero credentials carry over (sessions and recovery
/// tokens are never copied). One RUN_AGAIN audit row on the new event.
async fn admin_tournament_clone(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary = store(&state).clone_tournament(&tournament_id)?;
    state.sse.publish(HubMessage::Revision {
        tournament_id: summary.id.clone(),
        revision: summary.revision,
    });
    Ok(ok_json(&json!({ "tournament": serialize(&summary)? })))
}

async fn admin_tournament_start(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<StartTournamentRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary = store(&state).start_tournament(&tournament_id, body.seed)?;
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    publish_mutation(
        &state,
        &tournament_id,
        Some(TournamentStatus::Lobby),
        &summary,
    );
    Ok(ok_json(&json!({
        "revision": summary.revision,
        "state": summary.state,
        "snapshot": serialize(&snapshot)?,
    })))
}

async fn admin_tournament_conclude(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<ConcludeRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    let before_state = summary_before.state;
    let unresolved = || -> Result<usize, ApiError> {
        let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
        Ok(snapshot
            .rounds
            .iter()
            .flat_map(|r| r.matches.iter())
            .filter(|m| {
                matches!(
                    m.status,
                    MatchStatus::Open | MatchStatus::PendingConfirm | MatchStatus::Disputed
                )
            })
            .count())
    };
    let summary = if before_state == TournamentStatus::Completed {
        // Idempotent re-conclude: 200, no write.
        summary_before
    } else if body.force.unwrap_or(false) {
        store(&state).conclude_tournament_forced(&tournament_id)?
    } else if unresolved()? > 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "UNFINISHED_MATCHES",
            "The event still has unresolved matches; force to void them.",
        ));
    } else {
        store(&state).conclude_tournament(&tournament_id)?
    };
    publish_mutation(&state, &tournament_id, Some(before_state), &summary);
    Ok(ok_json(&json!({
        "state": summary.state,
        "revision": summary.revision,
        "completed_at": summary.completed_at,
        "credential_purged_at": summary.credential_purged_at,
    })))
}

async fn admin_tournament_audit(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let mut events = store(&state).list_audit_events(&tournament_id)?;
    events.sort_by_key(|event| std::cmp::Reverse(event.id));
    if let Some(before) = parse_u64(query.get("before_id"), "before_id")? {
        events.retain(|event| event.id < before as i64);
    }
    let limit = parse_usize(query.get("limit"), "limit")?
        .unwrap_or(100)
        .min(1000);
    let mut next_before_id: Option<i64> = None;
    if events.len() > limit {
        next_before_id = Some(events[limit].id);
        events.truncate(limit);
    }
    Ok(ok_json(&json!({
        "events": serialize(&events)?,
        "next_before_id": next_before_id,
    })))
}

fn parse_u64(raw: Option<&String>, field: &str) -> Result<Option<u64>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => value.parse().map(Some).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                format!("{field} must be a number"),
            )
        }),
    }
}

fn attach_disposition(response: &mut Response, filename: &str) {
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        response.headers_mut().insert("content-disposition", value);
    }
}

async fn admin_tournament_export(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let format = query.get("format").map(String::as_str).unwrap_or("json");
    match format {
        "json" => {
            let export = store(&state).export_tournament_json(&tournament_id)?;
            let mut response = (
                [
                    (CONTENT_TYPE, "application/json; charset=utf-8"),
                    (CACHE_CONTROL, "no-store"),
                ],
                export.to_string(),
            )
                .into_response();
            attach_disposition(
                &mut response,
                &format!("homebracket-export-{tournament_id}.json"),
            );
            Ok(response)
        }
        "csv" => {
            let export = store(&state).export_tournament_csv(&tournament_id)?;
            let mut response = (
                [
                    (CONTENT_TYPE, "text/csv; charset=utf-8"),
                    (CACHE_CONTROL, "no-store"),
                ],
                export,
            )
                .into_response();
            attach_disposition(
                &mut response,
                &format!("homebracket-standings-{tournament_id}.csv"),
            );
            Ok(response)
        }
        other => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            format!("unknown export format {other:?}"),
        )),
    }
}

// ---------------------------------------------------------------------------
// Admin: participants
// ---------------------------------------------------------------------------

async fn admin_participant_add(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<RenameRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    store(&state).late_join_participant(&tournament_id, &body.display_name)?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    let added = snapshot
        .participants
        .iter()
        .max_by_key(|p| p.seed)
        .cloned()
        .ok_or_else(internal)?;
    publish_mutation(&state, &tournament_id, Some(summary_before.state), &summary);
    Ok(ok_json(&json!({
        "participant": serialize(&added)?,
        "revision": summary.revision,
    })))
}

async fn admin_participant_rename(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<RenameRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    let participant = store(&state).rename_participant(
        &tournament_id,
        &ParticipantId::new(participant_id),
        &body.display_name,
    )?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    publish_mutation(&state, &tournament_id, Some(summary_before.state), &summary);
    Ok(ok_json(&json!({
        "participant": serialize(&participant)?,
        "revision": summary.revision,
    })))
}

async fn admin_participant_drop(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let pid = ParticipantId::new(participant_id);
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    // Detect the forfeited match: the participant's unresolved match in the
    // ACTIVE round before the drop, confirmed with another winner afterwards.
    let forfeited = {
        let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
        snapshot
            .rounds
            .iter()
            .find(|r| r.status == RoundStatus::Active)
            .and_then(|r| {
                r.matches.iter().find(|m| {
                    m.seats.iter().any(|s| s.participant_id == pid.as_str())
                        && matches!(
                            m.status,
                            MatchStatus::Open | MatchStatus::PendingConfirm | MatchStatus::Disputed
                        )
                })
            })
            .map(|m| m.id.clone())
    };
    let participant = store(&state).drop_participant(&tournament_id, &pid)?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    let forfeited_match_id = forfeited.and_then(|mid| {
        let snapshot = store(&state).get_snapshot(&tournament_id, None).ok()?;
        let view = find_match_in(&snapshot, &mid)?;
        (view.status == MatchStatus::Confirmed && view.winner_id.as_deref() != Some(pid.as_str()))
            .then_some(mid)
    });
    publish_mutation(&state, &tournament_id, Some(summary_before.state), &summary);
    Ok(ok_json(&json!({
        "participant": serialize(&participant)?,
        "revision": summary.revision,
        "forfeited_match_id": forfeited_match_id,
    })))
}

async fn admin_participant_reenter(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    let participant =
        store(&state).reenter_participant(&tournament_id, &ParticipantId::new(participant_id))?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    publish_mutation(&state, &tournament_id, Some(summary_before.state), &summary);
    Ok(ok_json(&json!({
        "participant": serialize(&participant)?,
        "revision": summary.revision,
    })))
}

async fn admin_participant_recovery(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let code =
        store(&state).mint_recovery_token(&tournament_id, &ParticipantId::new(participant_id))?;
    Ok(ok_json(
        &json!({ "recovery": recovery_view(&state, &code)? }),
    ))
}

async fn admin_participant_sessions_revoke(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let revoked = store(&state)
        .revoke_participant_sessions(&tournament_id, &ParticipantId::new(participant_id))?;
    Ok(ok_json(&json!({ "revoked_sessions": revoked })))
}

async fn admin_participant_forget(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    // B6: linked regular aliases are anonymized with the participant and the WAL
    // is truncated inside the store; every roster that changed gets a revision.
    let outcome =
        store(&state).forget_participant(&tournament_id, &ParticipantId::new(participant_id))?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    publish_revisions(&state, &outcome.tournament_ids);
    Ok(ok_json(&json!({
        "participant": serialize(&outcome.participant)?,
        "anon_label": outcome.label,
        "revision": summary.revision,
    })))
}

async fn admin_participant_export(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, participant_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let export = store(&state).export_tournament_json(&tournament_id)?;
    let participant = export
        .get("participants")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .find(|p| p.get("id").and_then(Value::as_str) == Some(participant_id.as_str()))
        })
        .cloned()
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "PARTICIPANT_NOT_FOUND",
                "participant not found",
            )
        })?;
    let body = json!({
        "export_version": export.get("export_version").cloned().unwrap_or(Value::Null),
        "generated_at": export.get("generated_at").cloned().unwrap_or(Value::Null),
        "security_credentials_excluded": true,
        "tournament": export.get("tournament").cloned().unwrap_or(Value::Null),
        "participant": participant,
    });
    let mut response = (
        [
            (CONTENT_TYPE, "application/json; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        body.to_string(),
    )
        .into_response();
    attach_disposition(
        &mut response,
        &format!("homebracket-participant-{participant_id}.json"),
    );
    Ok(response)
}

// ---------------------------------------------------------------------------
// Admin: matches and rounds
// ---------------------------------------------------------------------------

async fn admin_match_resolve(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, match_id)): Path<(String, String)>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<ResolveRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let before_state = store(&state).get_tournament(&tournament_id)?.state;
    // B14: the revision check lives INSIDE the store transaction (409 STALE_REVISION).
    store(&state).override_match_result(
        &tournament_id,
        &match_id,
        &ParticipantId::new(body.winner_id),
        &body.reason,
        body.expected_revision,
    )?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    let view = fresh_match_view(&state, &tournament_id, &match_id)?;
    publish_mutation(&state, &tournament_id, Some(before_state), &summary);
    Ok(ok_json(&json!({
        "match": serialize(&view)?,
        "revision": summary.revision,
    })))
}

async fn admin_match_swap_seats(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, match_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let mid = MatchId::new(match_id.clone());
    store(&state).swap_seats(&tournament_id, (&mid, 0), (&mid, 1))?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    let view = fresh_match_view(&state, &tournament_id, &match_id)?;
    publish_mutation(&state, &tournament_id, None, &summary);
    Ok(ok_json(&json!({
        "match": serialize(&view)?,
        "revision": summary.revision,
    })))
}

async fn admin_round_swap_seats(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, round_id)): Path<(String, String)>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<SwapRoundSeatsRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let (match_a, slot_a) = body.seat_a.validated()?;
    let (match_b, slot_b) = body.seat_b.validated()?;
    // Scope check: both matches must belong to the requested round.
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    let round = snapshot
        .rounds
        .iter()
        .find(|r| r.id == round_id)
        .ok_or_else(|| {
            ApiError::new(StatusCode::NOT_FOUND, "ROUND_NOT_FOUND", "Round not found.")
        })?;
    let in_round = |mid: &str| round.matches.iter().any(|m| m.id == mid);
    if !in_round(&match_a) || !in_round(&match_b) {
        return Err(match_not_found());
    }
    let a = MatchId::new(match_a);
    let b = MatchId::new(match_b);
    store(&state).swap_seats(&tournament_id, (&a, slot_a), (&b, slot_b))?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    publish_mutation(&state, &tournament_id, None, &summary);
    Ok(ok_json(&json!({ "revision": summary.revision })))
}

async fn admin_round_bye(
    State(state): State<Arc<AppState>>,
    Path((tournament_id, round_id)): Path<(String, String)>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<ByeSwapRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let target = ParticipantId::new(body.participant_id);
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    let active = snapshot
        .rounds
        .iter()
        .find(|r| r.status == RoundStatus::Active)
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "INVALID_STATE", "No active round."))?;
    if active.id != round_id {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "ROUND_NOT_FOUND",
            "Round not found (only the active round can swap its BYE).",
        ));
    }
    let old_holder = active
        .matches
        .iter()
        .find(|m| m.status == MatchStatus::Bye)
        .and_then(|m| m.seats.first())
        .map(|s| s.participant_id.clone());
    store(&state).assign_bye(&tournament_id, &target)?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    let round = snapshot
        .rounds
        .iter()
        .find(|r| r.id == round_id)
        .cloned()
        .ok_or_else(internal)?;
    let swapped_with = old_holder.filter(|holder| *holder != target.as_str());
    publish_mutation(&state, &tournament_id, None, &summary);
    Ok(ok_json(&json!({
        "round": serialize(&round)?,
        "revision": summary.revision,
        "swapped_with": swapped_with,
    })))
}

// ---------------------------------------------------------------------------
// Admin: counter check-in + regulars
// ---------------------------------------------------------------------------

async fn admin_counter_checkin(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<CounterCheckinRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let summary_before = store(&state).get_tournament(&tournament_id)?;
    // B7: roster row + (optional) regulars bookkeeping + single-use pass in ONE
    // transaction. record_attendance=false touches neither regular_aliases nor
    // regular_attendances; any refusal rolls back with zero orphan rows.
    let record = body.record_attendance.unwrap_or(true);
    let outcome =
        store(&state).counter_checkin_by_name(&tournament_id, &body.display_name, record)?;
    let summary = store(&state).get_tournament(&tournament_id)?;
    publish_mutation(&state, &tournament_id, Some(summary_before.state), &summary);
    Ok(ok_json(&json!({
        "participant": serialize(&outcome.participant)?,
        "recovery": serialize(&recovery_view(&state, &outcome.pass_code)?)?,
        "attendance_recorded": record,
        "revision": summary.revision,
    })))
}

async fn admin_regulars_tally(
    State(state): State<Arc<AppState>>,
    Path(tournament_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<TallyRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let snapshot = store(&state).get_snapshot(&tournament_id, None)?;
    let mut recorded = 0u32;
    let mut aliases: Vec<hb_core::dto::RegularAliasView> = Vec::new();
    let mut seen_alias_ids: HashSet<String> = HashSet::new();
    let mut seen_participant_ids: HashSet<String> = HashSet::new();
    for participant_id in &body.participant_ids {
        if !seen_participant_ids.insert(participant_id.clone()) {
            continue;
        }
        let name = snapshot
            .participants
            .iter()
            .find(|p| &p.id == participant_id)
            .map(|p| p.display_name.clone())
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::NOT_FOUND,
                    "PARTICIPANT_NOT_FOUND",
                    format!("participant {participant_id} not found"),
                )
            })?;
        // B6: the attendance row is linked to the tallied participant.
        let alias = store(&state).record_attendance(&name, &tournament_id, Some(participant_id))?;
        recorded += 1;
        if seen_alias_ids.insert(alias.id.clone()) {
            aliases.push(alias);
        }
    }
    Ok(ok_json(&json!({
        "recorded": recorded,
        "aliases": serialize(&aliases)?,
    })))
}

async fn admin_regulars_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    // B15 (PG12): opening the Regulars tab runs the retention sweeps, so an
    // alias past its inactivity window shows its Anonymous label right away.
    store(&state).run_retention_sweeps()?;
    let include_merged = query
        .get("include_merged")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let aliases = store(&state).list_regulars()?;
    let aliases: Vec<_> = if include_merged {
        aliases
    } else {
        aliases
            .into_iter()
            .filter(|alias| alias.merged_into_id.is_none())
            .collect()
    };
    Ok(ok_json(&json!({ "aliases": serialize(&aliases)? })))
}

async fn admin_regulars_attendance(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<ManualAttendanceRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    // B6: participant_id is linked when given; when omitted the store matches
    // the ACTIVE participant of this event by name_key.
    let alias = store(&state).record_attendance(
        &body.display_alias,
        &body.tournament_id,
        body.participant_id.as_deref(),
    )?;
    Ok(ok_json(
        &json!({ "alias": serialize(&alias)?, "recorded": true }),
    ))
}

async fn admin_regulars_merge(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<MergeRegularsRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let before = store(&state)
        .list_regulars()?
        .into_iter()
        .find(|alias| alias.id == body.target_id)
        .ok_or_else(regular_not_found)?;
    let target = store(&state).merge_regulars(&body.source_id, &body.target_id)?;
    let moved = target
        .attendance_count
        .saturating_sub(before.attendance_count);
    Ok(ok_json(&json!({
        "target": serialize(&target)?,
        "source_id": body.source_id,
        "moved": moved,
    })))
}

async fn admin_regular_forget(
    State(state): State<Arc<AppState>>,
    Path(alias_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let outcome = store(&state).forget_regular_with_count(&alias_id)?;
    // B6: every roster the alias touched re-fetches - one revision per event.
    publish_revisions(&state, &outcome.tournament_ids);
    let alias = store(&state)
        .list_regulars()?
        .into_iter()
        .find(|alias| alias.id == alias_id)
        .ok_or_else(regular_not_found)?;
    Ok(ok_json(&json!({
        "alias": serialize(&alias)?,
        "anon_label": outcome.label,
        "participants_anonymized": outcome.participants_anonymized,
        "tournaments_affected": outcome.tournament_ids.len(),
    })))
}

async fn admin_regulars_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let aliases = store(&state).list_regulars()?;
    let format = query.get("format").map(String::as_str).unwrap_or("json");
    match format {
        "json" => {
            let body = json!({
                "export_version": "1.0",
                "security_credentials_excluded": true,
                "aliases": serialize(&aliases)?,
            });
            Ok((
                [
                    (CONTENT_TYPE, "application/json; charset=utf-8"),
                    (CACHE_CONTROL, "no-store"),
                ],
                body.to_string(),
            )
                .into_response())
        }
        "csv" => {
            let mut csv = String::from(
                "id,display_alias,attendance_count,first_seen_at,last_seen_at,merged_into_id,anonymized_at\r\n",
            );
            for alias in &aliases {
                let cells = [
                    alias.id.clone(),
                    alias.display_alias.clone(),
                    alias.attendance_count.to_string(),
                    alias.first_seen_at.to_string(),
                    alias.last_seen_at.to_string(),
                    alias.merged_into_id.clone().unwrap_or_default(),
                    alias
                        .anonymized_at
                        .map(|t| t.to_string())
                        .unwrap_or_default(),
                ];
                let line: Vec<String> = cells.iter().map(|cell| csv_cell(cell)).collect();
                csv.push_str(&line.join(","));
                csv.push_str("\r\n");
            }
            Ok((
                [
                    (CONTENT_TYPE, "text/csv; charset=utf-8"),
                    (CACHE_CONTROL, "no-store"),
                ],
                csv,
            )
                .into_response())
        }
        other => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            format!("unknown export format {other:?}"),
        )),
    }
}

async fn admin_regular_export(
    State(state): State<Arc<AppState>>,
    Path(alias_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let alias = store(&state)
        .list_regulars()?
        .into_iter()
        .find(|alias| alias.id == alias_id)
        .ok_or_else(regular_not_found)?;
    let body = json!({
        "export_version": "1.0",
        "security_credentials_excluded": true,
        "alias": serialize(&alias)?,
    });
    Ok((
        [
            (CONTENT_TYPE, "application/json; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        body.to_string(),
    )
        .into_response())
}

/// CSV formula-injection guard + RFC 4180 quoting (mirror of the store guard).
fn csv_cell(cell: &str) -> String {
    let mut guarded = String::new();
    if cell.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        guarded.push('\'');
    }
    guarded.push_str(cell);
    if guarded.contains(',')
        || guarded.contains('"')
        || guarded.contains('\n')
        || guarded.contains('\r')
    {
        let mut quoted = String::from("\"");
        for ch in guarded.chars() {
            if ch == '"' {
                quoted.push('"');
            }
            quoted.push(ch);
        }
        quoted.push('"');
        quoted
    } else {
        guarded
    }
}

// ---------------------------------------------------------------------------
// Admin: presets, TV pin, settings, SSE
// ---------------------------------------------------------------------------

async fn admin_presets_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let presets = store(&state).list_presets()?;
    Ok(ok_json(&json!({ "presets": serialize(&presets)? })))
}

async fn admin_presets_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<CreatePresetRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let preset = store(&state).create_preset(CreatePresetParams {
        name: body.name,
        format: body.format,
        swiss_rounds: body.swiss_rounds,
        top_cut_size: body.top_cut_size,
        tables_count: body.tables_count,
        series_tag: body.series_tag,
    })?;
    Ok(ok_json(&json!({ "preset": serialize(&preset)? })))
}

async fn admin_preset_update(
    State(state): State<Arc<AppState>>,
    Path(preset_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<UpdatePresetRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let preset = store(&state).update_preset(
        &preset_id,
        UpdatePresetParams {
            name: body.name,
            series_tag: body.series_tag.map(Some),
            format: body.format,
            swiss_rounds: body
                .swiss_rounds
                .map(|v| if v == 0 { None } else { Some(v) }),
            top_cut_size: body
                .top_cut_size
                .map(|v| if v == 0 { None } else { Some(v) }),
            tables_count: body
                .tables_count
                .map(|v| if v == 0 { None } else { Some(v) }),
        },
    )?;
    Ok(ok_json(&json!({ "preset": serialize(&preset)? })))
}

async fn admin_preset_delete(
    State(state): State<Arc<AppState>>,
    Path(preset_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    store(&state).delete_preset(&preset_id)?;
    Ok(ok_json(&json!({ "deleted": true })))
}

async fn admin_preset_run(
    State(state): State<Arc<AppState>>,
    Path(preset_id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<RunPresetRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let preset = store(&state)
        .list_presets()?
        .into_iter()
        .find(|preset| preset.id == preset_id)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "PRESET_NOT_FOUND",
                "preset not found",
            )
        })?;
    let summary = store(&state).create_tournament(CreateTournamentParams {
        name: body.name.unwrap_or(preset.name),
        series_tag: body.series_tag.or(preset.series_tag),
        format: None,
        round_count: None,
        top_cut_size: None,
        tables_count: None,
        max_participants: None,
        preset_id: Some(preset_id.clone()),
        pin_to_tv: false,
    })?;
    state.sse.publish(HubMessage::Revision {
        tournament_id: summary.id.clone(),
        revision: summary.revision,
    });
    Ok(ok_json(&json!({ "tournament": serialize(&summary)? })))
}

async fn admin_tv_pin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<TvPinRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    store(&state).pin_tv(&body.tournament_id)?;
    let summary = store(&state).get_tournament(&body.tournament_id)?;
    let pinned_at = store(&state).now_ms();
    state.sse.publish(HubMessage::TvPinned {
        tournament_id: Some(body.tournament_id.clone()),
        revision: summary.revision,
        pinned_at: Some(pinned_at),
    });
    Ok(ok_json(&json!({
        "tournament_id": body.tournament_id,
        "pinned_at": pinned_at,
        "revision": summary.revision,
    })))
}

async fn admin_tv_unpin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    store(&state).unpin_tv()?;
    state.sse.publish(HubMessage::TvPinned {
        tournament_id: None,
        revision: 0,
        pinned_at: None,
    });
    Ok(ok_json(&json!({ "tournament_id": Value::Null })))
}

fn settings_view(state: &AppState) -> Result<AdminSettings, ApiError> {
    Ok(AdminSettings {
        regulars_retention_days: store(state).get_retention_days()?,
        tournament_retention_days: store(state).get_tournament_retention_days()?,
        controller_display_name: store(state)
            .get_setting("controller_display_name")?
            .filter(|v| !v.is_empty()),
        anon_counter: store(state)
            .get_setting("anon_counter")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        tv_pinned_tournament_id: store(state).get_tv_pinned()?.map(|summary| summary.id),
    })
}

async fn admin_settings_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    Ok(ok_json(&settings_view(&state)?))
}

async fn admin_settings_patch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<SettingsPatchRequest>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    if let Some(days) = body.regulars_retention_days {
        store(&state).set_retention_days(days)?;
    }
    if let Some(days) = body.tournament_retention_days {
        // B15: completed-event retention is 30..=3650 days (default 365).
        store(&state).set_tournament_retention_days(days)?;
    }
    if let Some(name) = body.controller_display_name {
        let trimmed = name.trim();
        if trimmed.chars().count() > 64 {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "VALIDATION_FAILED",
                "controller_display_name must be at most 64 characters",
            ));
        }
        store(&state).set_setting("controller_display_name", trimmed)?;
    }
    Ok(ok_json(&settings_view(&state)?))
}

async fn admin_events(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers)?;
    let session_key = admin_cookie_token(&headers);
    let slot: SseSlot = state
        .sse
        .acquire(None, session_key.as_deref())
        .map_err(|_| sse_capacity())?;
    Ok(sse_response(crate::sse::admin_sse(state, slot)))
}

// ---------------------------------------------------------------------------
// Static files + SPA fallback
// ---------------------------------------------------------------------------

const BUILTIN_SHELL: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<title>HomeBracket</title></head><body><p>HomeBracket API is running. Build the web shell \
(npm --prefix web run build) or point --web-dist at a built directory.</p></body></html>";

fn mime_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => "application/octet-stream",
    }
}

enum ServeOutcome {
    File(Response),
    NotFound,
    Fallback,
}

/// Safe static serving: traversal (.., backslash, NUL, encoded dots) is
/// rejected outright, directories are never listed, hashed /assets/* are
/// immutable, everything else that misses falls back to the SPA shell.
fn try_serve_file(root: &std::path::Path, path: &str) -> ServeOutcome {
    if path.contains('\\') || path.contains('\0') || path.contains('%') {
        return ServeOutcome::NotFound;
    }
    if path.split('/').any(|segment| segment == "..") {
        return ServeOutcome::NotFound;
    }
    let relative = path.trim_start_matches('/');
    if relative.is_empty() {
        return ServeOutcome::Fallback;
    }
    let candidate = root.join(relative);
    let Ok(metadata) = std::fs::metadata(&candidate) else {
        return if path.starts_with("/assets/") {
            ServeOutcome::NotFound
        } else {
            ServeOutcome::Fallback
        };
    };
    if metadata.is_dir() {
        return ServeOutcome::NotFound; // zero directory listing
    }
    // Defense in depth: the canonical path must stay inside the web root.
    let (Ok(canon_root), Ok(canon_file)) = (
        std::fs::canonicalize(root),
        std::fs::canonicalize(&candidate),
    ) else {
        return ServeOutcome::NotFound;
    };
    if !canon_file.starts_with(&canon_root) {
        return ServeOutcome::NotFound;
    }
    let Ok(body) = std::fs::read(&canon_file) else {
        return ServeOutcome::NotFound;
    };
    let cache_control = if path.starts_with("/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    let mut response = (
        [
            (CONTENT_TYPE, mime_type(path)),
            (CACHE_CONTROL, cache_control),
        ],
        body,
    )
        .into_response();
    response.headers_mut().insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    ServeOutcome::File(response)
}

/// Serve from the compile-time embedded web/dist (B17). Same safety rules as
/// the disk root: traversal, backslash, NUL and percent-escapes are refused,
/// directories are never listed, hashed /assets/* miss as 404, everything else
/// falls back to the SPA shell.
fn try_serve_embedded(path: &str) -> ServeOutcome {
    if path.contains('\\') || path.contains('\0') || path.contains('%') {
        return ServeOutcome::NotFound;
    }
    if path.split('/').any(|segment| segment == "..") {
        return ServeOutcome::NotFound;
    }
    let relative = path.trim_start_matches('/');
    if relative.is_empty() {
        return ServeOutcome::Fallback;
    }
    match crate::embedded::get(relative) {
        Some(body) => {
            let cache_control = if path.starts_with("/assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-store"
            };
            let mut response = (
                [
                    (CONTENT_TYPE, mime_type(path)),
                    (CACHE_CONTROL, cache_control),
                ],
                body,
            )
                .into_response();
            response.headers_mut().insert(
                "cross-origin-resource-policy",
                HeaderValue::from_static("same-origin"),
            );
            ServeOutcome::File(response)
        }
        None if path.starts_with("/assets/") => ServeOutcome::NotFound,
        None => ServeOutcome::Fallback,
    }
}

/// Fallback for every non-/api route: files when they exist, the SPA shell
/// otherwise. Sources in order (B17): the configured disk root (--web-dist /
/// HB_WEB_DIST), then the compile-time embedded web/dist, then the shell.
/// Unknown /api/* paths get the JSON 404, never HTML (spec 02).
async fn spa_fallback(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path == "/api" || path.starts_with("/api/") {
        return ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "No such API endpoint.")
            .into_response();
    }
    let method_ok = req.method() == Method::GET || req.method() == Method::HEAD;
    if !method_ok {
        return ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
            "Only GET is supported here.",
        )
        .into_response();
    }
    if let Some(root) = &state.config.web_dist {
        match try_serve_file(root, &path) {
            ServeOutcome::File(response) => return response,
            ServeOutcome::NotFound => {
                return ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "No such file.")
                    .into_response();
            }
            ServeOutcome::Fallback => {}
        }
    }
    if crate::embedded::is_available() {
        match try_serve_embedded(&path) {
            ServeOutcome::File(response) => return response,
            ServeOutcome::NotFound => {
                return ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "No such file.")
                    .into_response();
            }
            ServeOutcome::Fallback => {}
        }
    }
    // The SPA shell: disk index.html, else the embedded one, else the builtin page.
    let embedded_shell =
        (!crate::embedded::INDEX_HTML.is_empty()).then(|| crate::embedded::INDEX_HTML.to_vec());
    let disk_shell = state
        .config
        .web_dist
        .as_ref()
        .and_then(|root| std::fs::read(root.join("index.html")).ok());
    let shell = disk_shell
        .or(embedded_shell)
        .unwrap_or_else(|| BUILTIN_SHELL.as_bytes().to_vec());
    let mut response = (
        [
            (CONTENT_TYPE, "text/html; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        shell,
    )
        .into_response();
    response.headers_mut().insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

// ---------------------------------------------------------------------------
// Demo-only endpoint handlers
// ---------------------------------------------------------------------------
async fn demo_unlock(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(_): JsonBody<EmptyBody>,
) -> Result<Response, ApiError> {
    let pass = state
        .config
        .admin_passcode
        .as_deref()
        .unwrap_or(crate::demo::DEMO_PASSCODE);
    let token = store(&state).create_admin_session(pass)?;
    let body = AdminSessionResponse {
        authenticated: true,
        expires_at: store(&state).now_ms() + SESSION_TTL_SECONDS * 1000,
    };
    Ok(set_cookie(
        ok_json(&body),
        &session_cookie_value(
            crate::auth::ADMIN_COOKIE,
            &token,
            cookie_secure(&state, &headers),
        ),
    ))
}
async fn demo_reset(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    JsonBody(_): JsonBody<EmptyBody>,
) -> Result<Response, ApiError> {
    // Serialize resets so concurrent requests cannot interleave or swap out
    // each other's freshly seeded connection.
    let _reset_guard = state.demo_reset_lock.lock().await;
    let passcode = state
        .config
        .admin_passcode
        .as_deref()
        .unwrap_or(crate::demo::DEMO_PASSCODE);
    // Seed the 4 fixtures AND mint the fresh admin session on a replacement
    // in-memory connection, then swap it in only if everything succeeded.
    let (seed, token) = crate::demo::reset_demo_store_atomic(&state.store, passcode)
        .map_err(ApiError::from)?;
    let live = store(&state).get_tournament(&seed.live_id)?;
    state.sse.publish(HubMessage::TvPinned {
        tournament_id: Some(seed.live_id.clone()),
        revision: live.revision,
        pinned_at: Some(store(&state).now_ms()),
    });
    for tid in [
        &seed.lobby_id,
        &seed.live_id,
        &seed.past_id,
        &seed.knockout_id,
    ] {
        let t = store(&state).get_tournament(tid)?;
        state.sse.publish(HubMessage::Revision {
            tournament_id: tid.clone(),
            revision: t.revision,
        });
    }
    let body = json!({
        "ok": true,
        "lobby_id": seed.lobby_id,
        "live_id": seed.live_id,
        "past_id": seed.past_id,
        "knockout_id": seed.knockout_id,
    });
    Ok(set_cookie(
        ok_json(&body),
        &session_cookie_value(
            crate::auth::ADMIN_COOKIE,
            &token,
            cookie_secure(&state, &headers),
        ),
    ))
}
async fn demo_walk_in(
    State(state): State<Arc<AppState>>,
    Path(tid): Path<String>,
    JsonBody(_): JsonBody<EmptyBody>,
) -> Result<Response, ApiError> {
    let (p, revision) = crate::demo::simulate_walk_in(store(&state), &tid)?;
    state.sse.publish(HubMessage::Revision {
        tournament_id: tid,
        revision,
    });
    Ok(ok_json(
        &json!({"participant":serialize(&p)?,"revision":revision}),
    ))
}
async fn demo_simulate_reports(
    State(state): State<Arc<AppState>>,
    Path(tid): Path<String>,
    JsonBody(_): JsonBody<EmptyBody>,
) -> Result<Response, ApiError> {
    let o = crate::demo::simulate_player_reports(store(&state), &tid)?;
    state.sse.publish(HubMessage::Revision {
        tournament_id: tid.clone(),
        revision: o.revision,
    });
    if let Some(completed_at) = o.completed_at {
        state.sse.publish(HubMessage::Completed {
            tournament_id: tid,
            revision: o.revision,
            completed_at,
        });
    }
    Ok(ok_json(
        &json!({"summary":o.summary,"actions":o.actions,"revision":o.revision}),
    ))
}
async fn demo_phone_session(
    State(state): State<Arc<AppState>>,
    Path(tid): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<DemoPhoneSessionRequest>,
) -> Result<Response, ApiError> {
    let name = participant_cookie_name(&tid);
    let response = ok_json(&json!({"ok":true,"participant_id":body.participant_id}));
    if let Some(pid) = body.participant_id {
        let mint = store(&state).rotate_participant_session(&tid, &ParticipantId::new(pid))?;
        Ok(set_cookie(
            response,
            &session_cookie_value(&name, &mint.token, cookie_secure(&state, &headers)),
        ))
    } else {
        Ok(set_cookie(
            response,
            &clear_cookie_value(&name, cookie_secure(&state, &headers)),
        ))
    }
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

/// The full application router. Mutating /api routes sit behind the CSRF
/// guard; every response passes the strict security-headers middleware; JSON
/// bodies are capped at 16 KB.
pub fn build_router(state: Arc<AppState>) -> Router {
    let mut api = Router::new()
        // public
        .route("/api/health", get(health))
        .route("/api/config", get(app_config))
        .route("/api/joinable", get(joinable))
        .route("/api/t/{tid}/snapshot", get(tournament_snapshot))
        .route("/api/t/{tid}/session", get(tournament_session))
        .route("/api/t/{tid}/join", post(tournament_join))
        .route("/api/t/{tid}/session/leave", post(tournament_leave))
        .route("/api/t/{tid}/leave", post(tournament_leave))
        .route("/api/t/{tid}/session/expire", post(tournament_expire))
        .route("/api/t/{tid}/matches/{mid}/report", post(match_report))
        .route(
            "/api/t/{tid}/matches/{mid}/cancel-submit",
            post(match_cancel_submit),
        )
        .route("/api/t/{tid}/events", get(tournament_events))
        .route("/api/t/{tid}/join-qr.svg", get(tournament_join_qr))
        .route("/api/tv/snapshot", get(tv_snapshot))
        .route("/api/tv/events", get(tv_events))
        .route("/api/join-qr.svg", get(join_qr))
        .route("/api/tv-qr.svg", get(tv_qr))
        .route("/api/recovery/redeem", post(recovery_redeem))
        // admin session (aliases kept for the brief's route names)
        .route(
            "/api/admin/session",
            get(admin_session_get).post(admin_session_post),
        )
        .route("/api/admin/login", post(admin_session_post))
        .route("/api/admin/session/leave", post(admin_session_leave))
        .route("/api/admin/logout", post(admin_session_leave))
        .route("/api/admin/passcode", post(admin_passcode_change))
        // admin tournaments
        .route(
            "/api/admin/tournaments",
            get(admin_tournaments_list).post(admin_tournaments_create),
        )
        .route(
            "/api/admin/tournaments/{tid}",
            get(admin_tournament_get)
                .patch(admin_tournament_patch)
                .delete(admin_tournament_delete),
        )
        .route(
            "/api/admin/tournaments/{tid}/clone",
            post(admin_tournament_clone),
        )
        .route(
            "/api/admin/tournaments/{tid}/start",
            post(admin_tournament_start),
        )
        .route(
            "/api/admin/tournaments/{tid}/conclude",
            post(admin_tournament_conclude),
        )
        .route(
            "/api/admin/tournaments/{tid}/audit",
            get(admin_tournament_audit),
        )
        .route(
            "/api/admin/tournaments/{tid}/export",
            get(admin_tournament_export),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants",
            post(admin_participant_add),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}",
            axum::routing::patch(admin_participant_rename),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}/drop",
            post(admin_participant_drop),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}/reenter",
            post(admin_participant_reenter),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}/recovery",
            post(admin_participant_recovery),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}/sessions/revoke",
            post(admin_participant_sessions_revoke),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}/forget",
            post(admin_participant_forget),
        )
        .route(
            "/api/admin/tournaments/{tid}/participants/{pid}/export",
            get(admin_participant_export),
        )
        .route(
            "/api/admin/tournaments/{tid}/matches/{mid}/resolve",
            post(admin_match_resolve),
        )
        .route(
            "/api/admin/tournaments/{tid}/matches/{mid}/swap-seats",
            post(admin_match_swap_seats),
        )
        .route(
            "/api/admin/tournaments/{tid}/rounds/{rid}/swap-seats",
            post(admin_round_swap_seats),
        )
        .route(
            "/api/admin/tournaments/{tid}/rounds/{rid}/bye",
            post(admin_round_bye),
        )
        .route(
            "/api/admin/tournaments/{tid}/counter-checkin",
            post(admin_counter_checkin),
        )
        .route(
            "/api/admin/tournaments/{tid}/regulars/tally",
            post(admin_regulars_tally),
        )
        .route("/api/admin/regulars", get(admin_regulars_list))
        .route(
            "/api/admin/regulars/attendance",
            post(admin_regulars_attendance),
        )
        .route("/api/admin/regulars/merge", post(admin_regulars_merge))
        .route("/api/admin/regulars/export", get(admin_regulars_export))
        .route(
            "/api/admin/regulars/{aid}/forget",
            post(admin_regular_forget),
        )
        .route(
            "/api/admin/regulars/{aid}/export",
            get(admin_regular_export),
        )
        .route(
            "/api/admin/presets",
            get(admin_presets_list).post(admin_presets_create),
        )
        .route(
            "/api/admin/presets/{pid}",
            axum::routing::patch(admin_preset_update).delete(admin_preset_delete),
        )
        .route("/api/admin/presets/{pid}/run", post(admin_preset_run))
        .route(
            "/api/admin/tv-pin",
            post(admin_tv_pin).delete(admin_tv_unpin),
        )
        .route(
            "/api/admin/settings",
            get(admin_settings_get).patch(admin_settings_patch),
        )
        .route("/api/admin/events", get(admin_events));
    if state.config.demo_mode {
        api = api
            .route("/api/demo/unlock", post(demo_unlock))
            .route("/api/demo/reset", post(demo_reset))
            .route("/api/demo/t/{tid}/walk-in", post(demo_walk_in))
            .route(
                "/api/demo/t/{tid}/simulate-reports",
                post(demo_simulate_reports),
            )
            .route("/api/demo/t/{tid}/phone-session", post(demo_phone_session));
    }
    let api = api.route_layer(middleware::from_fn_with_state(
        Arc::clone(&state),
        crate::auth::csrf_middleware,
    ));

    Router::new()
        .merge(api)
        .fallback(spa_fallback)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            crate::auth::security_headers_middleware,
        ))
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        .with_state(state)
}
