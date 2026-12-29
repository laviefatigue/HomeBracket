//! hb-core — the pure domain crate for HomeBracket Wave 1.
//!
//! Contract (spec-homebracket.md, "Relayed Contracts - Rust crates"): this crate is compiled
//! with forbid(unsafe_code) and has **no I/O, no clock, no RNG, no SQL and no tokio**. Same
//! inputs always yield byte-identical plans and standings, so engines are testable without a
//! database, HTTP or clock (Test seam 1, "Pure engine").
//!
//! Module map (task t1-rust-core write set):
//! - domain — canonical wire enums (UPPER_SNAKE_CASE), id newtypes, engine record types and the
//!   closed C3 match state machine.
//! - standings — exact-fraction match points / OMW% / OOMW%, the locked tiebreaker chain and
//!   elimination placement standings.
//! - pairing — the pluggable PairingEngine trait, SwissTopCutEngine,
//!   SingleEliminationEngine and the balanced serpentine bracket helpers.
//! - validation — display-name normalization, name keys and tournament config bounds.
//! - dto — wire DTOs (snake_case fields, nullable fields always emitted, never any secret).

#![forbid(unsafe_code)]

pub mod domain;
pub mod dto;
pub mod pairing;
pub mod standings;
pub mod validation;

pub use domain::{
    Entrant, EngineContext, Format, MatchEvent, MatchId, MatchRecord, MatchStatus, Outcome,
    ParticipantId, ParticipantStatus, ResolvedBy, RoundId, RoundRecord, RoundStage, RoundStatus,
    SeatPlan, StateError, TournamentId, TournamentStatus,
};
pub use dto::{
    AdminSessionResponse, AdminSettings, AdminSnapshot, AdminSnapshotEnvelope, ApiErrorBody,
    ApiErrorResponse, AuditEventView, CancelSubmitResponse, CompletedEvent, CONTRACT_VERSION,
    HealthResponse, HealthStatus, JoinResponse, Limits, MatchSeatView, MatchView,
    ParticipantSessionView, ParticipantView, PingEvent, PresetView, PublicActiveEvent,
    PublicActiveResponse, RecoveryRedeemResponse, RecoveryView, ReportResponse, RevisionEvent,
    RoundRef, RoundView, ServerConfigResponse, SnapshotEnvelope, SSE_EVENT_NAMES, SseEvent,
    StandingRow, SubmissionView, TournamentSnapshot, TournamentSummary, TournamentView,
    TvPinnedEvent,
};
pub use pairing::{
    Advancement, ConfirmedOutcome, EngineError, FormatConfig, MatchPlan, NextMatchPlan,
    PairingEngine, PlannedBye, ResolvedFormat, ResultEffect, RoundPlan, SingleEliminationEngine,
    SwissTopCutEngine, build_elimination_tree, default_swiss_rounds, effective_top_cut,
    next_power_of_two, seed_order,
};
pub use standings::{Fraction, Standing, elimination_placement_standings, swiss_standings};
pub use validation::{
    ValidatedName, ValidationError, normalize_key, validate_display_name, validate_preset_name,
    validate_reason, validate_series_tag, validate_swiss_rounds, validate_tables_count,
    validate_top_cut_size, validate_tournament_name, validate_uuid_v7,
};
