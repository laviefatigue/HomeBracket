//! hb-store — SQLite WAL persistence for HomeBracket (task t2-rust-store).
//!
//! Contract (spec-homebracket.md, "Relayed Contracts - Rust crates"): the dependency
//! edge is hb-store -> hb-core only; every write runs in a single BEGIN IMMEDIATE
//! transaction on one serialized connection, every credential exists only as a
//! SHA-256 hash at rest, and every DTO that leaves this crate comes from
//! hb-core::dto (so no snapshot, export or audit view can ever carry a secret).
//!
//! Module map:
//! - db        — PRAGMA hardening, checksum-verified embedded migrations, the
//!               Mutex<Connection> + injectable clock seam.
//! - security  — CSPRNG tokens/ids, SHA-256 hashing, Argon2id admin passcode,
//!               participant/admin session lifecycle.
//! - ops       — tournament lifecycle, participant/session lifecycle, dual-confirm,
//!               live organizer ops, presets, TV pin, snapshot and exports.
//! - regulars  — organizer-local regulars tally/merge/forget/retention (no browser
//!               tracking, no PII).
//!
//! Every SQLite enum CHECK in migrations/0001_init.sql mirrors the hb-core wire
//! enums letter for letter; StoreError::code() carries the canonical API error
//! code for hb-server to map onto HTTP status + ApiErrorBody.

#![forbid(unsafe_code)]

pub mod db;
pub mod ops;
pub mod regulars;
pub mod security;

pub use db::Store;
pub use ops::{
    CancelSubmitOutcome, CreatePresetParams, CreateTournamentParams, CredentialCounts,
    ForgetParticipantOutcome, RetentionSweepReport, TOURNAMENT_RETENTION_DAYS_RANGE,
    format_str, match_status_str, participant_status_str, resolved_by_str, round_status_str,
    stage_str, state_str,
};
pub use regulars::CounterCheckinOutcome;

use hb_core::validation::ValidationError;

/// Refusals of the store layer. hb-server maps [StoreError::code] onto the
/// canonical HTTP error codes; details never carry tokens, hashes or
/// cross-tournament hints.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("migration {version} checksum mismatch: the schema file was tampered with, refusing to run")]
    MigrationTamper {
        version: i64,
        expected: String,
        actual: String,
    },
    #[error("pragma {name} could not be set to {expected}, got {actual}")]
    PragmaFailed {
        name: &'static str,
        expected: &'static str,
        actual: String,
    },
    #[error("pairing engine refused: {0}")]
    Engine(#[from] hb_core::pairing::EngineError),
    #[error("{field}: {message}")]
    Validation {
        field: &'static str,
        message: String,
    },
    #[error("{0}")]
    DomainValidation(#[from] ValidationError),
    #[error("{what} not found")]
    NotFound {
        what: &'static str,
    },
    #[error("that display name is already in use")]
    NameTaken,
    #[error("invalid or expired session")]
    SessionInvalid,
    #[error("admin authentication failed")]
    Unauthorized,
    #[error("admin passcode is not configured or is invalid format")]
    InvalidPasscode,
    #[error("argon2 hashing failed: {0}")]
    Hashing(String),
    #[error("join is closed for this tournament")]
    JoinClosed,
    #[error("the tournament is full")]
    TournamentFull,
    #[error("invalid state for this operation: {0}")]
    InvalidState(&'static str),
    #[error("the match is not reportable in its current state")]
    MatchNotReportable,
    #[error("this participant already submitted a result for the match")]
    DuplicateSubmission,
    #[error("the caller is not seated in this match")]
    NotSeated,
    #[error("the tournament moved on: revision is now {revision}")]
    StaleRevision { revision: u64 },
    #[error("the winner is not seated in this match")]
    WinnerNotSeated,
    #[error("the match is not swappable in its current state")]
    MatchNotSwappable,
    #[error("the round has no BYE match to assign")]
    RoundHasNoBye,
    #[error("the active round still has unresolved matches")]
    RoundNotComplete,
    #[error("the recovery code is invalid, expired or already used")]
    RecoveryUnavailable,
    #[error("insufficient active participants: need at least {minimum}, have {actual}")]
    InsufficientParticipants {
        minimum: u32,
        actual: usize,
    },
    #[error("re-entry is not allowed in this stage")]
    ReentryNotAllowed,
    #[error("corrupt stored data: {0}")]
    CorruptData(String),
    #[error("io error: {0}")]
    Io(String),
}

impl StoreError {
    /// Canonical API error code for hb-server (spec 02 section 5).
    pub fn code(&self) -> &'static str {
        match self {
            StoreError::Sql(_) => "INTERNAL",
            StoreError::MigrationTamper { .. } => "MIGRATION_TAMPER",
            StoreError::PragmaFailed { .. } => "INTERNAL",
            StoreError::Engine(_) => "INVALID_STATE",
            StoreError::Validation { .. } => "VALIDATION_FAILED",
            StoreError::DomainValidation(_) => "VALIDATION_FAILED",
            StoreError::NotFound { .. } => "NOT_FOUND",
            StoreError::NameTaken => "NAME_TAKEN",
            StoreError::SessionInvalid => "UNAUTHORIZED",
            StoreError::Unauthorized => "UNAUTHORIZED",
            StoreError::InvalidPasscode => "VALIDATION_FAILED",
            StoreError::Hashing(_) => "INTERNAL",
            StoreError::JoinClosed => "JOIN_CLOSED",
            StoreError::TournamentFull => "TOURNAMENT_FULL",
            StoreError::InvalidState(_) => "INVALID_STATE",
            StoreError::MatchNotReportable => "MATCH_NOT_REPORTABLE",
            StoreError::DuplicateSubmission => "DUPLICATE_SUBMISSION",
            StoreError::NotSeated => "NOT_SEATED",
            StoreError::StaleRevision { .. } => "STALE_REVISION",
            StoreError::WinnerNotSeated => "VALIDATION_FAILED",
            StoreError::MatchNotSwappable => "MATCH_NOT_SWAPPABLE",
            StoreError::RoundHasNoBye => "ROUND_HAS_NO_BYE",
            StoreError::RoundNotComplete => "ROUND_NOT_COMPLETE",
            StoreError::RecoveryUnavailable => "RECOVERY_UNAVAILABLE",
            StoreError::InsufficientParticipants { .. } => "INSUFFICIENT_PARTICIPANTS",
            StoreError::ReentryNotAllowed => "REENTRY_NOT_ALLOWED",
            StoreError::CorruptData(_) | StoreError::Io(_) => "INTERNAL",
        }
    }

    /// True when the underlying SQLite error is a busy/locked database, so the
    /// transport can surface the canonical 503 STORE_BUSY without linking
    /// rusqlite itself (spec 05: busy_timeout surfaces STORE_BUSY after
    /// bounded retries).
    pub fn is_store_busy(&self) -> bool {
        matches!(
            self,
            StoreError::Sql(rusqlite::Error::SqliteFailure(ffi, _))
                if ffi.code == rusqlite::ffi::ErrorCode::DatabaseBusy
        )
    }
}
