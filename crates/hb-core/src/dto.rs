//! Wire DTOs. hb-core::dto is authoritative; web/src/contracts.ts is its exact hand-maintained
//! mirror (05-data-model.md section 7, amended by rulings C1/C3/C8). Field names are snake_case,
//! enum values UPPER_SNAKE_CASE, nullable fields are always emitted as null, timestamps are
//! epoch milliseconds. No response type here ever carries a credential: no token_hash, no
//! admin_passcode_hash, no recovery hash, no name_key / alias_key / settings_json
//! (sealed by dto_serialization_never_carries_secret_hashes).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{
    Format, MatchStatus, Outcome, ParticipantStatus, ResolvedBy, RoundStage, RoundStatus,
    TournamentStatus,
};
use crate::standings::Standing;

/// Served by /api/config as api_version and asserted by the web client on boot.
pub const CONTRACT_VERSION: u32 = 1;

/// Public tournament view (public snapshot; the admin-only seed, preset_id and
/// participant_count live in TournamentSummary).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TournamentView {
    pub id: String,
    pub name: String,
    pub series_tag: Option<String>,
    pub format: Format,
    pub state: TournamentStatus,
    pub registration_open: bool,
    pub round_count: u32,
    pub top_cut_size: Option<u32>,
    pub current_round: u32,
    pub max_participants: u32,
    pub revision: u64,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub credential_purged_at: Option<i64>,
}

/// Admin tournament summary (includes the admin-only seed, preset link, participant count and
/// the C8 tables_count plus the reserved archived_at column).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TournamentSummary {
    pub id: String,
    pub name: String,
    pub series_tag: Option<String>,
    pub format: Format,
    pub state: TournamentStatus,
    pub registration_open: bool,
    pub round_count: u32,
    pub top_cut_size: Option<u32>,
    pub current_round: u32,
    pub participant_count: u32,
    pub tables_count: Option<u32>,
    pub archived_at: Option<i64>,
    pub revision: u64,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub credential_purged_at: Option<i64>,
    pub preset_id: Option<String>,
    pub seed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ParticipantView {
    pub id: String,
    pub display_name: String,
    pub seed: u32,
    pub status: ParticipantStatus,
    pub entry_round: u32,
    pub joined_at: i64,
    pub dropped_at: Option<i64>,
}

/// One seat of a match: slot 0 or 1; a BYE match has exactly the winner seat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MatchSeatView {
    pub slot: u8,
    pub participant_id: String,
}

/// An immutable result submission (never shown for other participants on public snapshots).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SubmissionView {
    pub participant_id: String,
    pub outcome: Outcome,
    pub submitted_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MatchView {
    pub id: String,
    pub round_id: String,
    pub round_number: u32,
    pub match_index: u32,
    pub table_number: Option<u32>,
    pub status: MatchStatus,
    pub seats: Vec<MatchSeatView>,
    pub next_match_id: Option<String>,
    pub next_slot: Option<u8>,
    pub winner_id: Option<String>,
    /// C3 renamed the retired result_source; DUAL_CONFIRM | ADMIN_OVERRIDE | BYE.
    pub resolved_by: Option<ResolvedBy>,
    pub completed_at: Option<i64>,
    /// 0, 1 or 2 (BYE matches carry 0).
    pub submission_count: u32,
    /// Only for the cookie's own participant; otherwise null.
    pub my_submission: Option<SubmissionView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RoundView {
    pub id: String,
    pub number: u32,
    pub stage: RoundStage,
    pub status: RoundStatus,
    pub forced_rematch: bool,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub matches: Vec<MatchView>,
}

/// Standings row; match_points = wins + byes (C1). omw_pct / oomw_pct are percentages rounded
/// half-up to two decimals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StandingRow {
    pub rank: u32,
    pub participant_id: String,
    pub display_name: String,
    pub seed: u32,
    pub status: ParticipantStatus,
    pub match_points: u32,
    pub wins: u32,
    pub losses: u32,
    pub byes: u32,
    pub omw_pct: f64,
    pub oomw_pct: f64,
}

impl StandingRow {
    /// Derive the wire row from an exact-fraction Standing plus the display name.
    pub fn from_standing(standing: &Standing, display_name: &str) -> StandingRow {
        StandingRow {
            rank: standing.rank,
            participant_id: standing.participant_id.to_string(),
            display_name: display_name.to_string(),
            seed: standing.seed,
            status: standing.status,
            match_points: standing.match_points,
            wins: standing.wins,
            losses: standing.losses,
            byes: standing.byes,
            omw_pct: standing.omw.to_pct(),
            oomw_pct: standing.oomw.to_pct(),
        }
    }
}

/// The authoritative snapshot payload (HTTP snapshot and SSE snapshot event data).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TournamentSnapshot {
    pub tournament: TournamentView,
    pub participants: Vec<ParticipantView>,
    pub rounds: Vec<RoundView>,
    pub standings: Vec<StandingRow>,
    pub server_time: i64,
}

/// C8 preset shape: exactly name, format, swiss_rounds, top_cut_size, tables_count and
/// series_tag plus timestamps; retention and scoring live elsewhere and never here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PresetView {
    pub id: String,
    pub name: String,
    pub format: Format,
    pub swiss_rounds: Option<u32>,
    pub top_cut_size: Option<u32>,
    pub tables_count: Option<u32>,
    pub series_tag: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Organizer-local regulars alias tally; alias_key is internal and never serialized.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RegularAliasView {
    pub id: String,
    pub display_alias: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub attendance_count: u32,
    pub merged_into_id: Option<String>,
    pub anonymized_at: Option<i64>,
}

/// Append-only audit trail row; detail carries ids and counters only (no secrets, no aliases).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AuditEventView {
    pub id: i64,
    pub tournament_id: Option<String>,
    pub occurred_at: i64,
    pub actor_type: String,
    pub action: String,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub reason: Option<String>,
    pub detail: Value,
}

/// One joinable event row of the public /api/joinable listing (LOBBY + open registration).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PublicActiveEvent {
    pub id: String,
    pub name: String,
    pub series_tag: Option<String>,
    pub state: TournamentStatus,
    pub registration_open: bool,
    pub participant_count: u32,
}

/// GET /api/joinable response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PublicActiveResponse {
    pub events: Vec<PublicActiveEvent>,
}

/// Canonical error body: { "error": { code, message, details? } }; details never carry
/// tokens, hashes, codes or cross-tournament hints.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ApiErrorBody {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ApiErrorResponse {
    pub error: ApiErrorBody,
}

/// The five canonical SSE event names (spec 02 section 5.8), in wire order.
pub const SSE_EVENT_NAMES: &[&str] = &["snapshot", "revision", "tv_pinned", "tournament.completed", "ping"];

/// Round reference inside ParticipantSessionView (contracts.ts RoundRef).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RoundRef {
    pub id: String,
    pub number: u32,
    pub stage: RoundStage,
}

/// GET /api/t/:id/session body and the `me` block of a SnapshotEnvelope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ParticipantSessionView {
    pub participant: ParticipantView,
    pub session_expires_at: i64,
    pub current_round: Option<RoundRef>,
    pub current_match: Option<MatchView>,
    pub bye: bool,
}

/// GET /api/t/:id/snapshot body and the SSE `snapshot` data on a tournament stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SnapshotEnvelope {
    pub tournament_id: Option<String>,
    pub revision: u64,
    pub snapshot: Option<TournamentSnapshot>,
    pub me: Option<ParticipantSessionView>,
}

/// GET /api/admin/tournaments/:id (organizer-only detail: every submission plus
/// live credential counters).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AdminSnapshotEnvelope {
    pub tournament_id: String,
    pub revision: u64,
    pub snapshot: TournamentSnapshot,
    pub submissions_by_match: BTreeMap<String, Vec<SubmissionView>>,
    pub active_participant_sessions: u64,
    pub active_recovery_tokens: u64,
}

/// A single-use 5-minute recovery pass QR (RecoveryView { id, url, svg, expires_at }).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecoveryView {
    pub id: String,
    pub url: String,
    pub svg: String,
    pub expires_at: i64,
}

/// POST /api/t/:id/join body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct JoinResponse {
    pub participant: ParticipantView,
    pub tournament_id: String,
    pub session_expires_at: i64,
    pub already_joined: bool,
}

/// POST /api/t/:id/matches/:mid/report body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ReportResponse {
    #[serde(rename = "match")]
    pub match_view: MatchView,
    pub submission: SubmissionView,
    pub revision: u64,
}

/// POST /api/t/:id/matches/:mid/cancel-submit body (C3 CancelSubmitResponse).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CancelSubmitResponse {
    #[serde(rename = "match")]
    pub match_view: MatchView,
    pub revision: u64,
}

/// POST /api/recovery/redeem success body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecoveryRedeemResponse {
    pub tournament_id: String,
    pub participant_id: String,
    pub display_name: String,
    pub session_expires_at: i64,
}

/// GET / POST /api/admin/session body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AdminSessionResponse {
    pub authenticated: bool,
    pub expires_at: i64,
}

/// GET /api/config `limits` block (the client mirrors these to validate input).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Limits {
    pub max_participants_default: u32,
    pub max_participants_hard: u32,
    pub max_display_name_graphemes: u32,
    pub max_tournament_name_graphemes: u32,
    pub max_series_tag_graphemes: u32,
    pub max_preset_name_graphemes: u32,
    pub session_ttl_seconds: i64,
    pub recovery_ttl_seconds: i64,
    pub sse_global_max: u32,
    pub sse_per_tournament_max: u32,
    pub sse_per_session_max: u32,
}

/// GET /api/config body (ServerConfigResponse; carries no secret).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ServerConfigResponse {
    pub api_version: u32,
    pub public_url: String,
    pub lan_url: Option<String>,
    pub join_url: String,
    pub tv_url: String,
    pub admin_url: String,
    pub controller_display_name: Option<String>,
    pub limits: Limits,
    pub formats: Vec<Format>,
    pub export_version: String,
}

/// GET /api/health body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthStatus {
    #[serde(rename = "OK")]
    Ok,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HealthResponse {
    pub status: HealthStatus,
    pub version: String,
    pub schema_version: u32,
}

/// GET / PATCH /api/admin/settings body (AdminSettings).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AdminSettings {
    pub regulars_retention_days: u32,
    pub tournament_retention_days: u32,
    pub controller_display_name: Option<String>,
    pub anon_counter: u32,
    pub tv_pinned_tournament_id: Option<String>,
}

/// Admin stream / list snapshot: { tournaments: [...] }.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AdminSnapshot {
    pub tournaments: Vec<TournamentSummary>,
}

// ---------------------------------------------------------------------------
// SSE payloads (contracts.ts "SSE payloads")
// ---------------------------------------------------------------------------

/// SSE `revision` data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RevisionEvent {
    pub tournament_id: String,
    pub revision: u64,
}

/// SSE `tv_pinned` data (TV and admin streams only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TvPinnedEvent {
    pub tournament_id: Option<String>,
    pub revision: u64,
    pub pinned_at: Option<i64>,
}

/// SSE `tournament.completed` data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CompletedEvent {
    pub tournament_id: String,
    pub revision: u64,
    pub completed_at: i64,
}

/// SSE `ping` data (every 15 s).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PingEvent {
    pub server_time: i64,
}

/// One SSE frame as it goes on the wire: { "event": <name>, "data": <payload> }.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum SseEvent {
    Snapshot(SnapshotEnvelope),
    Revision(RevisionEvent),
    TvPinned(TvPinnedEvent),
    #[serde(rename = "tournament.completed")]
    Completed(CompletedEvent),
    Ping(PingEvent),
}

impl SseEvent {
    /// The canonical event name of this frame.
    pub fn event_name(&self) -> &'static str {
        match self {
            SseEvent::Snapshot(_) => "snapshot",
            SseEvent::Revision(_) => "revision",
            SseEvent::TvPinned(_) => "tv_pinned",
            SseEvent::Completed(_) => "tournament.completed",
            SseEvent::Ping(_) => "ping",
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ParticipantId, RoundId, MatchId};

    /// The canonical never-serialize list (05 section 7.5). The bare key "code" is
    /// deliberately absent: the error body's code field is wire-canonical.
    const FORBIDDEN_KEYS: &[&str] = &[
        "token_hash",
        "admin_passcode_hash",
        "passcode_hash",
        "recovery_hash",
        "code_hash",
        "name_key",
        "alias_key",
        "settings_json",
        "session_token",
        "raw_token",
        "passcode",
    ];

    fn scan_forbidden(value: &serde_json::Value, hits: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    if FORBIDDEN_KEYS.contains(&k.as_str()) {
                        hits.push(k.clone());
                    }
                    scan_forbidden(v, hits);
                }
            }
            serde_json::Value::Array(items) => {
                for v in items {
                    scan_forbidden(v, hits);
                }
            }
            _ => {}
        }
    }

    fn assert_clean(serialized: &serde_json::Value, label: &str) {
        let mut hits = Vec::new();
        scan_forbidden(serialized, &mut hits);
        assert!(hits.is_empty(), "{label} leaked secret keys: {hits:?}");
    }

    #[test]
    fn dto_serialization_never_carries_secret_hashes() {
        // Every DTO in this module, populated with all optionals present, must serialize
        // without any secret hash or internal key.
        let tournament = TournamentView {
            id: "01900000-0000-7000-8000-000000000001".into(),
            name: "Friday Night Dice Throne".into(),
            series_tag: Some("Dice Throne".into()),
            format: Format::SwissTopCut,
            state: TournamentStatus::InProgress,
            registration_open: false,
            round_count: 3,
            top_cut_size: Some(4),
            current_round: 2,
            max_participants: 64,
            revision: 47,
            created_at: 1_798_500_000_000,
            started_at: Some(1_798_500_300_000),
            completed_at: None,
            credential_purged_at: None,
        };
        assert_clean(&serde_json::to_value(&tournament).unwrap(), "TournamentView");

        let summary = TournamentSummary {
            id: tournament.id.clone(),
            name: tournament.name.clone(),
            series_tag: tournament.series_tag.clone(),
            format: Format::SingleElimination,
            state: TournamentStatus::Lobby,
            registration_open: true,
            round_count: 0,
            top_cut_size: None,
            current_round: 0,
            participant_count: 8,
            tables_count: Some(6),
            archived_at: None,
            revision: 0,
            created_at: 1,
            started_at: None,
            completed_at: None,
            credential_purged_at: None,
            preset_id: Some("01900000-0000-7000-8000-000000000002".into()),
            seed: 123_456,
        };
        assert_clean(&serde_json::to_value(&summary).unwrap(), "TournamentSummary");

        let participant = ParticipantView {
            id: "01900000-0000-7000-8000-000000000003".into(),
            display_name: "PixelWizard".into(),
            seed: 1,
            status: ParticipantStatus::Active,
            entry_round: 1,
            joined_at: 1_798_500_060_000,
            dropped_at: None,
        };
        assert_clean(&serde_json::to_value(&participant).unwrap(), "ParticipantView");

        let submission = SubmissionView {
            participant_id: participant.id.clone(),
            outcome: Outcome::Win,
            submitted_at: 1_798_500_600_000,
        };
        let seat = MatchSeatView { slot: 0, participant_id: participant.id.clone() };
        let match_view = MatchView {
            id: "01900000-0000-7000-8000-000000000004".into(),
            round_id: "01900000-0000-7000-8000-000000000005".into(),
            round_number: 1,
            match_index: 0,
            table_number: Some(1),
            status: MatchStatus::PendingConfirm,
            seats: vec![
                seat,
                MatchSeatView { slot: 1, participant_id: "01900000-0000-7000-8000-000000000006".into() },
            ],
            next_match_id: None,
            next_slot: None,
            winner_id: None,
            resolved_by: Some(ResolvedBy::DualConfirm),
            completed_at: None,
            submission_count: 1,
            my_submission: Some(submission),
        };
        assert_clean(&serde_json::to_value(&match_view).unwrap(), "MatchView");

        let round = RoundView {
            id: "01900000-0000-7000-8000-000000000005".into(),
            number: 1,
            stage: RoundStage::Swiss,
            status: RoundStatus::Active,
            forced_rematch: false,
            created_at: 1_798_500_300_000,
            completed_at: None,
            matches: vec![match_view.clone()],
        };
        assert_clean(&serde_json::to_value(&round).unwrap(), "RoundView");

        let standing_row = StandingRow {
            rank: 1,
            participant_id: participant.id.clone(),
            display_name: "PixelWizard".into(),
            seed: 1,
            status: ParticipantStatus::Active,
            match_points: 3,
            wins: 3,
            losses: 0,
            byes: 0,
            omw_pct: 66.67,
            oomw_pct: 55.56,
        };
        assert_clean(&serde_json::to_value(&standing_row).unwrap(), "StandingRow");

        let snapshot = TournamentSnapshot {
            tournament: tournament.clone(),
            participants: vec![participant.clone()],
            rounds: vec![round],
            standings: vec![standing_row],
            server_time: 1_798_501_000_000,
        };
        assert_clean(&serde_json::to_value(&snapshot).unwrap(), "TournamentSnapshot");

        let preset = PresetView {
            id: "01900000-0000-7000-8000-000000000002".into(),
            name: "Weekly Swiss".into(),
            format: Format::SwissTopCut,
            swiss_rounds: Some(3),
            top_cut_size: Some(4),
            tables_count: Some(6),
            series_tag: Some("Dice Throne".into()),
            created_at: 1,
            updated_at: 2,
        };
        assert_clean(&serde_json::to_value(&preset).unwrap(), "PresetView");

        let alias = RegularAliasView {
            id: "01900000-0000-7000-8000-000000000007".into(),
            display_alias: "Dice Goblin".into(),
            first_seen_at: 1,
            last_seen_at: 2,
            attendance_count: 5,
            merged_into_id: None,
            anonymized_at: None,
        };
        assert_clean(&serde_json::to_value(&alias).unwrap(), "RegularAliasView");

        let audit = AuditEventView {
            id: 1,
            tournament_id: Some(tournament.id.clone()),
            occurred_at: 3,
            actor_type: "ORGANIZER".into(),
            action: "MATCH_OVERRIDE".into(),
            target_kind: Some("match".into()),
            target_id: Some("01900000-0000-7000-8000-000000000004".into()),
            reason: Some("table 3 mismatch".into()),
            detail: serde_json::json!({ "match_id": "01900000-0000-7000-8000-000000000004" }),
        };
        assert_clean(&serde_json::to_value(&audit).unwrap(), "AuditEventView");

        let public = PublicActiveResponse {
            events: vec![PublicActiveEvent {
                id: tournament.id.clone(),
                name: tournament.name.clone(),
                series_tag: tournament.series_tag.clone(),
                state: TournamentStatus::Lobby,
                registration_open: true,
                participant_count: 8,
            }],
        };
        assert_clean(&serde_json::to_value(&public).unwrap(), "PublicActiveResponse");

        let api_error = ApiErrorResponse {
            error: ApiErrorBody {
                code: "NAME_TAKEN".into(),
                message: "That display name is already in use.".into(),
                details: Some(serde_json::json!({ "revision": 47 })),
            },
        };
        assert_clean(&serde_json::to_value(&api_error).unwrap(), "ApiErrorResponse");

        // Sentinel guarantee: a snapshot built from rows holding sentinel hashes cannot leak
        // them because no DTO field exists to carry one.
        let leaked = serde_json::json!({ "token_hash": "deadbeef" });
        let mut hits = Vec::new();
        scan_forbidden(&leaked, &mut hits);
        assert_eq!(hits, vec!["token_hash".to_string()]); // the scan itself works
    }

    #[test]
    fn dto_wire_fields_and_enum_values_are_canonical() {
        let tournament = TournamentView {
            id: "01900000-0000-7000-8000-000000000001".into(),
            name: "Friday Night Dice Throne".into(),
            series_tag: None,
            format: Format::SwissTopCut,
            state: TournamentStatus::InProgress,
            registration_open: false,
            round_count: 3,
            top_cut_size: Some(4),
            current_round: 2,
            max_participants: 64,
            revision: 47,
            created_at: 1_798_500_000_000,
            started_at: None,
            completed_at: None,
            credential_purged_at: None,
        };
        let t = serde_json::to_value(&tournament).unwrap();
        assert_eq!(t["format"], "SWISS_TOP_CUT");
        assert_eq!(t["state"], "IN_PROGRESS");
        assert_eq!(t["series_tag"], serde_json::Value::Null); // nullable always emitted
        assert_eq!(t["top_cut_size"], 4);
        assert_eq!(t["started_at"], serde_json::Value::Null);
        assert_eq!(t["credential_purged_at"], serde_json::Value::Null);
        for key in ["series_tag", "round_count", "top_cut_size", "current_round",
            "max_participants", "started_at", "completed_at", "credential_purged_at"] {
            assert!(t.get(key).is_some(), "TournamentView must carry {key}");
        }

        let seat = MatchSeatView { slot: 1, participant_id: "p".into() };
        let match_view = MatchView {
            id: "m".into(),
            round_id: "r".into(),
            round_number: 2,
            match_index: 1,
            table_number: None,
            status: MatchStatus::PendingConfirm,
            seats: vec![seat],
            next_match_id: Some("n".into()),
            next_slot: Some(0),
            winner_id: None,
            resolved_by: Some(ResolvedBy::AdminOverride),
            completed_at: None,
            submission_count: 1,
            my_submission: Some(SubmissionView {
                participant_id: "p".into(),
                outcome: Outcome::Loss,
                submitted_at: 5,
            }),
        };
        let mv = serde_json::to_value(&match_view).unwrap();
        assert_eq!(mv["status"], "PENDING_CONFIRM");
        assert_eq!(mv["resolved_by"], "ADMIN_OVERRIDE");
        assert_eq!(mv["next_match_id"], "n");
        assert_eq!(mv["next_slot"], 0);
        assert_eq!(mv["seats"][0]["slot"], 1);
        assert_eq!(mv["seats"][0]["participant_id"], "p");
        assert_eq!(mv["my_submission"]["outcome"], "LOSS");
        assert_eq!(mv["table_number"], serde_json::Value::Null);

        let round = RoundView {
            id: "r".into(),
            number: 2,
            stage: RoundStage::TopCut,
            status: RoundStatus::Scheduled,
            forced_rematch: true,
            created_at: 1,
            completed_at: None,
            matches: vec![match_view],
        };
        let rv = serde_json::to_value(&round).unwrap();
        assert_eq!(rv["stage"], "TOP_CUT");
        assert_eq!(rv["status"], "SCHEDULED");
        assert_eq!(rv["forced_rematch"], true);

        let row = StandingRow::from_standing(
            &crate::standings::Standing {
                participant_id: ParticipantId::new("p".to_string()),
                seed: 1,
                status: ParticipantStatus::Active,
                rank: 1,
                match_points: 3,
                wins: 3,
                losses: 0,
                byes: 0,
                omw: crate::standings::Fraction::new(2, 3),
                oomw: crate::standings::Fraction::new(1, 2),
            },
            "PixelWizard",
        );
        let sv = serde_json::to_value(&row).unwrap();
        assert_eq!(sv["match_points"], 3); // wins + byes (C1)
        assert_eq!(sv["omw_pct"], 66.67);
        assert_eq!(sv["oomw_pct"], 50.0);

        // The error envelope shape is { error: { code, message, details? } }.
        let err = ApiErrorResponse {
            error: ApiErrorBody {
                code: "STALE_REVISION".into(),
                message: "Someone else moved first.".into(),
                details: Some(serde_json::json!({ "revision": 47 })),
            },
        };
        let ev = serde_json::to_value(&err).unwrap();
        assert_eq!(ev["error"]["code"], "STALE_REVISION");
        assert_eq!(ev["error"]["details"]["revision"], 47);

        // Round-trips keep the canonical values (Deserialize on every response DTO).
        let parsed: TournamentView = serde_json::from_value(t).unwrap();
        assert_eq!(parsed, tournament);
        let parsed_round: RoundView = serde_json::from_value(rv).unwrap();
        assert_eq!(parsed_round, round);

        // Ids keep their Display and the contract version stays pinned at 1.
        assert_eq!(MatchId::new("abc".to_string()).to_string(), "abc");
        assert_eq!(RoundId::new("abc".to_string()).as_str(), "abc");
        assert_eq!(CONTRACT_VERSION, 1);
    }

    /// Response envelopes and SSE frames serialize to the exact contracts.ts shape:
    /// `match` (a Rust keyword) keeps its wire name, nullable fields emit null, and an
    /// SSE frame is { event, data } with the five canonical names.
    #[test]
    fn response_dtos_and_sse_frames_serialize_canonically() {
        let participant = ParticipantView {
            id: "p".into(),
            display_name: "PixelWizard".into(),
            seed: 1,
            status: ParticipantStatus::Active,
            entry_round: 1,
            joined_at: 5,
            dropped_at: None,
        };
        let cancel = CancelSubmitResponse {
            match_view: MatchView {
                id: "m".into(),
                round_id: "r".into(),
                round_number: 1,
                match_index: 0,
                table_number: Some(1),
                status: MatchStatus::Open,
                seats: vec![],
                next_match_id: None,
                next_slot: None,
                winner_id: None,
                resolved_by: None,
                completed_at: None,
                submission_count: 0,
                my_submission: None,
            },
            revision: 7,
        };
        let value = serde_json::to_value(&cancel).unwrap();
        assert_eq!(value["match"]["status"], "OPEN");
        assert_eq!(value["revision"], 7);
        assert_eq!(value.as_object().unwrap().keys().collect::<Vec<_>>(), vec!["match", "revision"]);
        assert_clean(&value, "CancelSubmitResponse");

        let session = ParticipantSessionView {
            participant: participant.clone(),
            session_expires_at: 99,
            current_round: Some(RoundRef { id: "r".into(), number: 2, stage: RoundStage::TopCut }),
            current_match: None,
            bye: false,
        };
        let envelope = SnapshotEnvelope {
            tournament_id: Some("t".into()),
            revision: 3,
            snapshot: None,
            me: Some(session),
        };
        let ev = serde_json::to_value(&envelope).unwrap();
        assert_eq!(ev["snapshot"], serde_json::Value::Null); // nullable always emitted
        assert_eq!(ev["me"]["current_match"], serde_json::Value::Null);
        assert_eq!(ev["me"]["current_round"]["stage"], "TOP_CUT");
        assert_eq!(ev["me"]["bye"], false);
        assert_clean(&ev, "SnapshotEnvelope");

        let tv = TvPinnedEvent { tournament_id: None, revision: 0, pinned_at: None };
        assert_eq!(serde_json::to_value(&tv).unwrap(), serde_json::json!({
            "tournament_id": null, "revision": 0, "pinned_at": null,
        }));

        // SSE frames: { event, data } with exactly the canonical names.
        let frames = [
            (SseEvent::Ping(PingEvent { server_time: 1 }), "ping"),
            (SseEvent::Revision(RevisionEvent { tournament_id: "t".into(), revision: 2 }), "revision"),
            (SseEvent::TvPinned(tv.clone()), "tv_pinned"),
            (
                SseEvent::Completed(CompletedEvent { tournament_id: "t".into(), revision: 9, completed_at: 3 }),
                "tournament.completed",
            ),
            (SseEvent::Snapshot(envelope.clone()), "snapshot"),
        ];
        let mut names = Vec::new();
        for (frame, name) in &frames {
            let wire = serde_json::to_value(frame).unwrap();
            assert_eq!(wire["event"], *name, "SSE frame carries its canonical event name");
            assert!(wire.get("data").is_some(), "SSE frame carries a data block");
            names.push(frame.event_name());
            // Round-trips back into the same typed frame.
            assert_eq!(&serde_json::from_value::<SseEvent>(wire).unwrap(), frame);
        }
        names.sort_unstable();
        let mut canonical: Vec<&str> = SSE_EVENT_NAMES.to_vec();
        canonical.sort_unstable();
        assert_eq!(names, canonical, "every canonical SSE event name is produced exactly once");

        // Remaining response DTOs: no secret key, nullable fields present.
        let recovery = RecoveryView { id: "c".into(), url: "http://h/r/c".into(), svg: "<svg/>".into(), expires_at: 1 };
        assert_clean(&serde_json::to_value(&recovery).unwrap(), "RecoveryView");
        let join = JoinResponse { participant, tournament_id: "t".into(), session_expires_at: 1, already_joined: false };
        assert_clean(&serde_json::to_value(&join).unwrap(), "JoinResponse");
        let redeem = RecoveryRedeemResponse {
            tournament_id: "t".into(),
            participant_id: "p".into(),
            display_name: "PixelWizard".into(),
            session_expires_at: 1,
        };
        assert_clean(&serde_json::to_value(&redeem).unwrap(), "RecoveryRedeemResponse");
        let admin = AdminSessionResponse { authenticated: true, expires_at: 1 };
        assert_eq!(serde_json::to_value(&admin).unwrap()["authenticated"], true);
        let limits = Limits {
            max_participants_default: 64,
            max_participants_hard: 256,
            max_display_name_graphemes: 32,
            max_tournament_name_graphemes: 80,
            max_series_tag_graphemes: 32,
            max_preset_name_graphemes: 32,
            session_ttl_seconds: 43_200,
            recovery_ttl_seconds: 300,
            sse_global_max: 256,
            sse_per_tournament_max: 128,
            sse_per_session_max: 2,
        };
        assert_clean(&serde_json::to_value(&limits).unwrap(), "Limits");
        let config = ServerConfigResponse {
            api_version: CONTRACT_VERSION,
            public_url: "http://h".into(),
            lan_url: None,
            join_url: "http://h/join".into(),
            tv_url: "http://h/tv".into(),
            admin_url: "http://h/admin".into(),
            controller_display_name: None,
            limits,
            formats: vec![Format::SwissTopCut, Format::SingleElimination],
            export_version: "1.0".into(),
        };
        let cv = serde_json::to_value(&config).unwrap();
        assert_eq!(cv["formats"], serde_json::json!(["SWISS_TOP_CUT", "SINGLE_ELIMINATION"]));
        assert_eq!(cv["lan_url"], serde_json::Value::Null);
        assert_clean(&cv, "ServerConfigResponse");
        let health = HealthResponse { status: HealthStatus::Ok, version: "0.1.0".into(), schema_version: 1 };
        assert_eq!(serde_json::to_value(&health).unwrap()["status"], "OK");
        let settings = AdminSettings {
            regulars_retention_days: 90,
            tournament_retention_days: 365,
            controller_display_name: None,
            anon_counter: 0,
            tv_pinned_tournament_id: None,
        };
        assert_clean(&serde_json::to_value(&settings).unwrap(), "AdminSettings");
        let list = AdminSnapshot { tournaments: vec![] };
        assert_eq!(serde_json::to_value(&list).unwrap()["tournaments"], serde_json::json!([]));
        let mut submissions = BTreeMap::new();
        submissions.insert("m".to_string(), vec![]);
        let detail = AdminSnapshotEnvelope {
            tournament_id: "t".into(),
            revision: 1,
            snapshot: TournamentSnapshot {
                tournament: TournamentView {
                    id: "t".into(),
                    name: "Event".into(),
                    series_tag: None,
                    format: Format::SwissTopCut,
                    state: TournamentStatus::InProgress,
                    registration_open: false,
                    round_count: 3,
                    top_cut_size: None,
                    current_round: 1,
                    max_participants: 64,
                    revision: 1,
                    created_at: 1,
                    started_at: Some(1),
                    completed_at: None,
                    credential_purged_at: None,
                },
                participants: vec![],
                rounds: vec![],
                standings: vec![],
                server_time: 1,
            },
            submissions_by_match: submissions,
            active_participant_sessions: 0,
            active_recovery_tokens: 0,
        };
        let dv = serde_json::to_value(&detail).unwrap();
        assert_eq!(dv["submissions_by_match"]["m"], serde_json::json!([]));
        assert_clean(&dv, "AdminSnapshotEnvelope");
    }
}
